//! Providers (Part 2, docs/part2/provider-wire.md, owner-approved P2-M wire): the provider
//! instances the host knows, their probe results, and the `providers` list pushed to subscribers.
//!
//! Only drivers built into this host get entries: a row needs the driver's capabilities and probe,
//! which only its factory can give. Instances are kept in `<dataDir>/provider-instances.json`
//! (v1 settings `providerInstances`); every built-in driver has a default instance named after
//! its kind. Nothing is published until every enabled instance has been probed once, so a
//! subscriber never sees placeholder rows. A sign-in link an engine asked the person to open
//! (`EngineEvent::AuthRequired`, memory only) shows as `probe.auth.action` on its instance.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use goat2_contracts::{
    AcpRegistryUrlAuthAction, ProviderAuthPhase, ProviderAuthState, ProviderInstallPhase,
    ProviderInstallState, ProviderInstanceId, ProviderProbeResult, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderEntry, ServerProviderState,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

use crate::core::Host;
use crate::engine::{EngineError, EngineFactory, ProbeOptions, ProbeUsageUpdate, ProviderTarget};

/// The latest list, `None` until every enabled instance was probed once.
pub type ProviderList = Option<Vec<ServerProviderEntry>>;

const FILE: &str = "provider-instances.json";
/// Folder under the data dir that holds each non-default instance's private home.
const HOMES: &str = "provider-homes";
/// Upper bound on one driver's probe; a slower probe is reported as timed out.
pub(crate) const PROBE_DEADLINE: Duration = Duration::from_secs(44);
/// How long an agent or CLI read waits for the first provider list on a host no UI has
/// subscribed to yet (headless servers): most probes answer within seconds.
pub(crate) const FIRST_LIST_WAIT: Duration = Duration::from_secs(30);
/// How long before a refresh's deadline it stops waiting for probes (at most a tenth of the time
/// left), for the marking, publishing and the connection's flush that follow.
const ANSWER_MARGIN: Duration = Duration::from_millis(500);
/// The message of a row whose probe is still running.
const CHECKING: &str = "Checking status…";
/// The message of a row whose check was still running when refresh_providers had to answer.
pub(crate) const CHECK_TIMED_OUT: &str = "The status check timed out.";
/// How long refresh_providers waits for the probes before it answers with what it has: under
/// the web client's 15 s command bound.
pub const REFRESH_ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// Environment variable values per instance (`{instanceId: {name: value}}`, 0600): kept apart
/// from the instances file, never on the providers frame.
const SECRETS_FILE: &str = "provider-secrets.json";

/// Shortest provider secret (API key, password, sign-in value) a save accepts, in characters.
/// provider.list redacts stored values as substrings only from this length on: shorter
/// needles would corrupt ordinary text (a 3-letter PIN inside model names). Saves refuse
/// shorter secrets, and provider.list masks a value already stored shorter than this by exact
/// whole-field equality (core/mcp_ops.rs provider_list).
pub(crate) const MIN_SECRET_CHARS: usize = 6;

/// The refusal for a non-empty secret shorter than [MIN_SECRET_CHARS]. Names only, never values.
fn short_secret(name: &str, value: &str) -> Option<String> {
    let count = value.chars().count();
    (count > 0 && count < MIN_SECRET_CHARS).then(|| {
        format!("{name}: API keys shorter than {MIN_SECRET_CHARS} characters can't be saved")
    })
}

pub(crate) mod settings;
pub mod usage_ledger;

/// v1 `ProviderDriverKind` of registry agents: an instance names its agent with `acpAgentId`.
const ACP_REGISTRY: &str = "acpRegistry";

/// Where `acpRegistry` instances get their factory, one per agent id (built in `engine::acp`).
pub trait RegistryAgents: Send + Sync {
    fn factory(&self, agent_id: &str) -> Arc<dyn EngineFactory>;
    /// Whether `agent_id` is a well-formed registry agent id.
    fn valid_agent_id(&self, agent_id: &str) -> bool;
    /// The instance's sign-in waiting for the person's consent (v1 `auth.action`).
    fn url_auth_action(&self, instance_id: &str) -> Option<AcpRegistryUrlAuthAction>;
    /// The setup flags of instance `instance_id` of agent `agent_id` (v1 builds one driver per
    /// instance, so two instances of one agent never share them).
    fn setup(&self, agent_id: &str, instance_id: &str) -> goat2_contracts::ProviderSetup;
    /// Forget the instance's setup flags (a turned-off instance cannot sign in, v1
    /// driverSnapshots.ts:71-78).
    fn clear_setup(&self, agent_id: &str, instance_id: &str);
    /// The factory for one `acpRegistry` instance (registry agent, local preset, or custom local
    /// command). Defaults to looking up by `acp_agent_id`.
    fn factory_for_instance(&self, instance: &ProviderInstance) -> Option<Arc<dyn EngineFactory>> {
        let agent_id = instance.acp_agent_id.as_deref().filter(|a| !a.is_empty())?;
        Some(self.factory(agent_id))
    }
    /// Record or update an `acpRegistry` instance's settings (source, commandPath, commandArgs,
    /// authMethodId, distribution, readMiniMaxCodeQuota).
    fn sync_instance(&self, _instance: &ProviderInstance) {}
    /// Setup flags for one `acpRegistry` instance (works for both registry and local commands).
    fn setup_for_instance(&self, instance: &ProviderInstance) -> goat2_contracts::ProviderSetup {
        self.setup(
            instance.acp_agent_id.as_deref().unwrap_or_default(),
            &instance.instance_id,
        )
    }
    /// Forget setup flags for one `acpRegistry` instance.
    fn clear_setup_for_instance(&self, instance: &ProviderInstance) {
        self.clear_setup(
            instance.acp_agent_id.as_deref().unwrap_or_default(),
            &instance.instance_id,
        );
    }
    /// Forget cached per-instance registry settings, setup, and quota state on delete.
    fn remove_instance(&self, instance: &ProviderInstance) {
        self.clear_setup_for_instance(instance);
    }
}

/// v1 settings `providerInstances` entry.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInstance {
    pub instance_id: String,
    pub driver: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_agent_id: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// v1 per-instance settings (binaryPath, homePath, shadowHomePath, launchArgs, serverUrl),
    /// checked per driver. Non-secret values only; secret config keys live in `provider-secrets.json`
    /// and are listed by name in `secret_config`. Never logged or put on the providers frame.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub config: BTreeMap<String, String>,
    /// Names of secret config keys (e.g. OpenCode `serverPassword`, Antigravity `apiKey`) whose
    /// values live in `provider-secrets.json` (0600) under `__config__:<key>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_config: Vec<String>,
    /// Names of the instance's environment variables; their values live in the secrets file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub environment: Vec<String>,
    /// Which of those a provider sign-in set (an API key): signing out removes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sign_in_environment: Vec<String>,
}

/// Names only: config values can be paths with a person's user name.
impl std::fmt::Debug for ProviderInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderInstance")
            .field("instance_id", &self.instance_id)
            .field("driver", &self.driver)
            .field("acp_agent_id", &self.acp_agent_id)
            .field("enabled", &self.enabled)
            .field("display_name", &self.display_name)
            .field("config", &self.config.keys().collect::<Vec<_>>())
            .field("secret_config", &self.secret_config)
            .field("environment", &self.environment)
            .field("sign_in_environment", &self.sign_in_environment)
            .finish()
    }
}

/// Why a provider command was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderRefusal {
    NotFound(String),
    DriverUnavailable(String),
    /// The driver does not offer this (EngineError::Unsupported).
    NotAvailable(String),
    Invalid(String),
    Internal(String),
}

struct State {
    instances: Vec<ProviderInstance>,
    probes: HashMap<String, ProviderProbeResult>,
    workspaces: HashMap<String, Vec<WorkspaceInventory>>,
    workspace_generations: HashMap<(String, String), u64>,
    workspace_epochs: HashMap<String, u64>,
    workspace_sequence: u64,
    /// Latest sign-in state per instance (memory only: a flow does not survive a restart).
    auth: HashMap<String, ProviderAuthState>,
    /// Latest install state per driver kind.
    installs: HashMap<String, ProviderInstallState>,
    /// Latest rate limits per (instance, account), from engine events only (memory only, never
    /// stored or logged; the account id never leaves the host).
    /// Each with the order it arrived in: "newest" is the last one recorded, never a comparison
    /// of the drivers' time strings.
    /// And the session that reported it: when that session ends without a newer report, the
    /// snapshot is marked stale.
    usage: HashMap<
        (String, Option<String>),
        (u64, UsageProducer, goat2_contracts::ProviderUsageSnapshot),
    >,
    /// Bumped by every recorded usage snapshot.
    usage_seq: u64,
    /// Per instance, bumped whenever its rate limits are dropped (settings write, finished
    /// sign-in, sign-out): a session started before reports for the old account and is ignored.
    /// Conservative on purpose: any settings write counts, also one that keeps the account
    /// (launch arguments, say), so the row shows no limits until a session started after it
    /// reports.
    usage_epochs: HashMap<String, u64>,
    /// Per-instance generation, bumped by a settings change and by the start of each refresh: a
    /// probe result is applied only if its instance's generation did not move meanwhile.
    gens: HashMap<String, u64>,
    /// The generation that wrote each instance's row (a probe result or a settings row); a
    /// refresh's timed-out marker is no result and leaves it as it was.
    row_gens: HashMap<String, u64>,
    /// Set once every listed instance has a row (a probe result or a Checking row): before
    /// that nothing is published (no partial first list). Probes start on demand.
    ready: bool,
    /// Environment variable values per instance (the secrets file).
    secrets: BTreeMap<String, BTreeMap<String, String>>,
    /// Bumped by every applied settings write; a writer checks it did not move between its
    /// read and its apply (all writers hold `Providers::writer`, so it never does).
    settings_version: u64,
}

#[derive(Clone)]
struct WorkspaceInventory {
    snapshot: goat2_contracts::ServerProviderWorkspaceSnapshot,
    commands_inherited: bool,
    skills_inherited: bool,
}

pub struct Providers {
    data_dir: PathBuf,
    path: PathBuf,
    secrets_path: PathBuf,
    /// `<dataDir>/provider-homes`: one private folder per non-default instance.
    homes: PathBuf,
    factories: BTreeMap<String, Arc<dyn EngineFactory>>,
    /// Factories of `acpRegistry` instances, by agent id (none: the driver is not in this build).
    registry: OnceLock<Arc<dyn RegistryAgents>>,
    state: Mutex<State>,
    /// Serializes the settings writers (instances and secrets files). The only lock held across
    /// their saves (fsync): the state mutex is held only to read and to apply, so probes,
    /// publishing and refreshes never wait for the disk.
    writer: Mutex<()>,
    list: watch::Sender<ProviderList>,
    /// Set by the first subscription, which starts the initial probes.
    initial_probe: std::sync::atomic::AtomicBool,
}

impl Providers {
    /// `factories`: driver kind (v1 `ProviderDriverKind` slug) -> its factory.
    pub fn open(data_dir: &Path, factories: BTreeMap<String, Arc<dyn EngineFactory>>) -> Self {
        let path = data_dir.join(FILE);
        // An unreadable file is kept aside under a timestamped name, never overwritten.
        let set_aside = |why: &dyn std::fmt::Display| {
            let aside = path.with_extension(format!(
                "json.unreadable-{}",
                crate::util::now_rfc3339().replace(':', "-")
            ));
            tracing::error!(%why, aside = %aside.display(), "provider instances unreadable; using defaults");
            let _ = std::fs::rename(&path, &aside);
        };
        let mut instances: Vec<ProviderInstance> = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                set_aside(&err);
                Vec::new()
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => {
                set_aside(&err);
                Vec::new()
            }
        };
        for driver in factories.keys() {
            if !instances.iter().any(|i| &i.instance_id == driver) {
                instances.push(ProviderInstance {
                    instance_id: driver.clone(),
                    driver: driver.clone(),
                    enabled: true,
                    ..Default::default()
                });
            }
        }
        // Variable values. An unreadable file is kept aside (never overwritten, its content
        // never logged); the instances then start without values.
        let secrets_path = data_dir.join(SECRETS_FILE);
        let secrets: BTreeMap<String, BTreeMap<String, String>> = match std::fs::read(&secrets_path)
        {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                let aside = secrets_path.with_extension(format!(
                    "json.unreadable-{}",
                    crate::util::now_rfc3339().replace(':', "-")
                ));
                tracing::error!("provider environment values unreadable; kept aside");
                let _ = std::fs::rename(&secrets_path, &aside);
                BTreeMap::new()
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(_) => {
                // Unreadable (permissions, I/O): kept aside too, never overwritten.
                let aside = secrets_path.with_extension(format!(
                    "json.unreadable-{}",
                    crate::util::now_rfc3339().replace(':', "-")
                ));
                tracing::error!("provider environment values unreadable; kept aside");
                let _ = std::fs::rename(&secrets_path, &aside);
                BTreeMap::new()
            }
        };
        for instance in &instances {
            if instance.driver == crate::engine::acp::ANTIGRAVITY {
                let full_config = merged_config(instance, secrets.get(&instance.instance_id));
                crate::engine::acp::update_antigravity_auth(
                    data_dir,
                    &instance.instance_id,
                    &full_config,
                );
            }
        }
        Self {
            data_dir: data_dir.to_path_buf(),
            path,
            secrets_path,
            homes: data_dir.join(HOMES),
            factories,
            registry: OnceLock::new(),
            state: Mutex::new(State {
                instances,
                probes: HashMap::new(),
                workspaces: HashMap::new(),
                workspace_generations: HashMap::new(),
                workspace_epochs: HashMap::new(),
                workspace_sequence: 0,
                auth: HashMap::new(),
                installs: HashMap::new(),
                usage: HashMap::new(),
                usage_seq: 0,
                usage_epochs: HashMap::new(),
                gens: HashMap::new(),
                row_gens: HashMap::new(),
                ready: false,
                secrets,
                settings_version: 0,
            }),
            writer: Mutex::new(()),
            list: watch::channel(None).0,
            initial_probe: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<ProviderList> {
        self.list.subscribe()
    }

    /// Serve `acpRegistry` instances from `registry`. Set once, and before the first probe, as
    /// `server.rs` does through `Host::set_acp_registry`: an instance probed before it is set
    /// has no factory and is left out of the list.
    pub fn set_registry(&self, registry: Arc<dyn RegistryAgents>) {
        if self.registry.set(Arc::clone(&registry)).is_ok() {
            let instances: Vec<ProviderInstance> = self
                .state
                .lock()
                .expect("providers")
                .instances
                .iter()
                .filter(|i| i.driver == ACP_REGISTRY)
                .cloned()
                .collect();
            for instance in &instances {
                registry.sync_instance(instance);
            }
        }
    }

    /// Keep a sign-in's values as the instance's environment variables (v1 keeps an env_var
    /// method's key there): merged into the secrets file, names on the instance (also as set by
    /// a sign-in, for sign-out), both saved atomically, values first. Never logged; the list
    /// shows the names only.
    pub fn store_sign_in_environment(
        &self,
        host: &Host,
        instance_id: &str,
        values: BTreeMap<String, String>,
    ) -> Result<(), String> {
        // Checked before anything is written (see MIN_SECRET_CHARS).
        if let Some(refusal) = values
            .iter()
            .find_map(|(name, value)| short_secret(name, value))
        {
            return Err(refusal);
        }
        {
            let _writer = self.writer.lock().expect("provider settings writer");
            let (instances, secrets, version) = {
                let state = self.state.lock().expect("providers");
                let mut instances = state.instances.clone();
                let Some(instance) = instances.iter_mut().find(|i| i.instance_id == instance_id)
                else {
                    return Err(format!("No provider instance {instance_id}."));
                };
                for name in values.keys() {
                    if !instance.sign_in_environment.contains(name) {
                        instance.sign_in_environment.push(name.clone());
                    }
                }
                let patch: Vec<goat2_contracts::ProviderEnvironmentPatch> = values
                    .into_iter()
                    .map(|(name, value)| goat2_contracts::ProviderEnvironmentPatch {
                        name,
                        value: Some(value),
                        sensitive: Some(true),
                    })
                    .collect();
                let existing_secrets = state.secrets.get(instance_id).cloned().unwrap_or_default();
                let (mut config_secrets, env_secrets) =
                    partition_instance_secrets(&existing_secrets);
                let merged_env = settings::apply_environment(&env_secrets, &patch)?;
                instance.environment = merged_env.keys().cloned().collect();
                config_secrets.extend(merged_env);
                let mut secrets = state.secrets.clone();
                secrets.insert(instance_id.to_owned(), config_secrets);
                (instances, secrets, state.settings_version)
            };
            settings::save_private(&self.secrets_path, &secrets)
                .map_err(|_| "Could not save the sign-in values.".to_owned())?;
            save(&self.path, &instances)
                .map_err(|_| "Could not save the provider instance.".to_owned())?;
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
            // A probe started with the old environment (also during the save) lands as stale;
            // the sign-in flow probes the instance again after it succeeds.
            invalidate_probes(&mut state, instance_id);
        }
        self.publish(host);
        Ok(())
    }

    /// Sign-out: remove the variables a sign-in set from the instance (secrets file and names),
    /// saved as [Self::store_sign_in_environment] saves. Returns the names removed.
    pub fn forget_sign_in_environment(
        &self,
        host: &Host,
        instance_id: &str,
    ) -> Result<Vec<String>, String> {
        let removed = {
            let _writer = self.writer.lock().expect("provider settings writer");
            let (instances, secrets, version, removed) = {
                let state = self.state.lock().expect("providers");
                let mut instances = state.instances.clone();
                let Some(instance) = instances.iter_mut().find(|i| i.instance_id == instance_id)
                else {
                    return Err(format!("No provider instance {instance_id}."));
                };
                let removed = std::mem::take(&mut instance.sign_in_environment);
                if removed.is_empty() {
                    return Ok(removed);
                }
                let mut values = state.secrets.get(instance_id).cloned().unwrap_or_default();
                for name in &removed {
                    values.remove(name);
                }
                instance.environment.retain(|name| !removed.contains(name));
                let mut secrets = state.secrets.clone();
                if values.is_empty() {
                    secrets.remove(instance_id);
                } else {
                    secrets.insert(instance_id.to_owned(), values);
                }
                (instances, secrets, state.settings_version, removed)
            };
            settings::save_private(&self.secrets_path, &secrets)
                .map_err(|_| "Could not remove the sign-in values.".to_owned())?;
            save(&self.path, &instances)
                .map_err(|_| "Could not save the provider instance.".to_owned())?;
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
            // As for a sign-in: older probes land as stale; the sign-out probes again.
            invalidate_probes(&mut state, instance_id);
            removed
        };
        self.publish(host);
        Ok(removed)
    }

    /// The factory an instance runs on: its driver's, or for `acpRegistry` its agent's / local
    /// command's engine.
    fn factory_of(&self, instance: &ProviderInstance) -> Option<Arc<dyn EngineFactory>> {
        if instance.driver == ACP_REGISTRY {
            return self.registry.get()?.factory_for_instance(instance);
        }
        self.factories.get(&instance.driver).cloned()
    }

    /// The instance's setup flags: a registry agent's per instance, else its driver's.
    fn setup_of(
        &self,
        instance: &ProviderInstance,
        factory: &dyn EngineFactory,
    ) -> goat2_contracts::ProviderSetup {
        match (instance.driver == ACP_REGISTRY, self.registry.get()) {
            (true, Some(registry)) => registry.setup_for_instance(instance),
            _ => factory.setup(),
        }
    }

    /// True exactly once: the caller starts the initial probes.
    pub fn claim_initial_probe(&self) -> bool {
        !self
            .initial_probe
            .swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// Driver kinds this host can add, including the ACP registry when installed.
    pub(crate) fn addable_drivers(&self) -> Vec<String> {
        let mut drivers: Vec<_> = self.factories.keys().cloned().collect();
        if self.registry.get().is_some() {
            drivers.push(ACP_REGISTRY.to_owned());
        }
        drivers
    }

    /// The latest published list (`None` before the first probes finished).
    pub fn current(&self) -> ProviderList {
        self.list.borrow().clone()
    }

    /// Every non-empty stored secret value, for provider.list's redaction. Values must remain in
    /// memory and must never be logged or returned to clients. Values of at least
    /// [MIN_SECRET_CHARS] are redacted as substrings; shorter ones (stored before saves refused
    /// them) only by exact whole-field equality, since short needles corrupt normal text.
    pub(crate) fn redaction_values(&self) -> Vec<String> {
        let state = self.state.lock().expect("providers");
        state
            .secrets
            .values()
            .flat_map(|values| values.values())
            .filter(|value| !value.is_empty())
            .cloned()
            .collect()
    }

    /// The capabilities an instance's driver reports (G16: a provider move needs both sides to
    /// support switching through a handoff). None when the instance or its driver is unknown.
    pub fn capabilities_of(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::ProviderCapabilities> {
        let instance = self.instance(instance_id)?;
        Some(self.factory_of(&instance)?.capabilities())
    }

    /// A saved provider instance, if any.
    pub fn instance(&self, instance_id: &str) -> Option<ProviderInstance> {
        let state = self.state.lock().expect("providers");
        state
            .instances
            .iter()
            .find(|i| i.instance_id == instance_id)
            .cloned()
    }

    /// Configured provider instance IDs in saved order.
    pub fn instance_ids(&self) -> Vec<String> {
        let state = self.state.lock().expect("providers");
        state
            .instances
            .iter()
            .map(|i| i.instance_id.clone())
            .collect()
    }

    /// Gap G9c: an instance of another driver that lists `model` when no instance of
    /// `instance_id`'s driver does (a model id meant for another provider). Models belong to
    /// the driver: two accounts of one driver can list different catalogs, so another instance
    /// of the same driver never counts. None when the own instance's list is unknown (no
    /// successful probe with models: failed, signed out, still checking), when no list exists
    /// yet, or when no other provider's catalog lists the model (custom ids stay allowed, also
    /// when another provider carries them as custom entries). Lane E and review P2 on 6188928354.
    pub fn model_elsewhere(&self, instance_id: &str, model: &str) -> Option<String> {
        let list = self.current()?;
        let lists = |e: &ServerProviderEntry| e.probe.models.iter().any(|m| m.slug == model);
        // Another provider owns a model only through its catalog: custom entries are ids a
        // person typed in (review r3 P2).
        let catalogs = |e: &ServerProviderEntry| {
            e.probe
                .models
                .iter()
                .any(|m| m.slug == model && !m.is_custom)
        };
        // Registry agents share the acpRegistry driver but each runs its own agent
        // (factory_of picks it by acp_agent_id or local command): each agent is a provider of its own.
        let same = |a: &ServerProviderEntry, b: &ServerProviderEntry| {
            a.driver == b.driver
                && (a.driver != ACP_REGISTRY
                    || a.instance_id == b.instance_id
                    || (a.acp_agent_id.is_some() && a.acp_agent_id == b.acp_agent_id))
        };
        let own = list
            .iter()
            .find(|e| e.instance_id.to_string() == instance_id)?;
        // The own list is known only from a probe that succeeded: a failed one can still carry
        // fallback entries (Fx's "Default"), an empty one is checking or signed out (review r3 P2).
        let known = own.probe.status == ServerProviderState::Ready && !own.probe.models.is_empty();
        if !known || list.iter().any(|e| same(e, own) && lists(e)) {
            return None;
        }
        list.iter()
            .find(|e| !same(e, own) && catalogs(e))
            .map(|e| e.instance_id.to_string())
    }

    /// The factory a thread's engine starts with (the factory registry: provider instance ->
    /// its driver) and the instance it runs as, or why it cannot start (v1 refuses a provider
    /// that is off or unknown).
    pub fn factory_for_start(
        &self,
        instance_id: &str,
    ) -> Result<(Arc<dyn EngineFactory>, ProviderTarget, String), String> {
        let instance = {
            let state = self.state.lock().expect("providers");
            state
                .instances
                .iter()
                .find(|i| i.instance_id == instance_id && valid_instance_id(&i.instance_id))
                .cloned()
        };
        let Some(instance) = instance else {
            return Err(format!("provider {instance_id} is not set up in this host"));
        };
        if !instance.enabled {
            return Err(format!("provider {instance_id} is turned off in settings"));
        }
        let factory = self
            .factory_of(&instance)
            .ok_or_else(|| format!("this host has no {} driver", instance.driver))?;
        // Folder work outside the providers lock.
        Ok((factory, self.target_of(&instance)?, instance.driver))
    }

    /// Refuse an instance id no listed instance has (before any probe starts).
    pub fn check_listed(&self, instance_id: &str) -> Result<(), ProviderRefusal> {
        let state = self.state.lock().expect("providers");
        if state
            .instances
            .iter()
            .any(|i| i.instance_id == instance_id && self.listed(i))
        {
            Ok(())
        } else {
            Err(ProviderRefusal::NotFound(format!(
                "No provider instance {instance_id}."
            )))
        }
    }

    /// Probe one instance (or every listed one) again, publishing each result as it comes.
    /// Slow: callers that answer a command run it unlocked (it must never hold the command lock).
    /// A background refresh: the probes get the default [ProbeOptions] (no catalog reload).
    pub async fn refresh(&self, host: &Host, only: Option<&str>) -> Result<(), ProviderRefusal> {
        let targets = self.begin_refresh(only)?;
        self.probe_targets(host, targets, None, ProbeOptions::default())
            .await;
        Ok(())
    }

    /// Refresh one cwd without holding the command lock across the driver probe.
    pub async fn refresh_workspace_for_command(
        &self,
        host: &Host,
        instance_id: &str,
        cwd: String,
        deadline: tokio::time::Instant,
        busy_deadline: tokio::time::Instant,
    ) -> Result<(), ProviderRefusal> {
        let ready = {
            let Some(state) = self.state_until(deadline, busy_deadline).await? else {
                return Ok(());
            };
            state.ready
        };
        if !ready {
            self.refresh_for_command(host, None, ProbeOptions::default(), deadline, busy_deadline)
                .await?;
        }
        let (instance, epoch, generation) = {
            let Some(mut state) = self.state_until(deadline, busy_deadline).await? else {
                return Ok(());
            };
            let instance = state
                .instances
                .iter()
                .find(|i| i.instance_id == instance_id && self.listed(i))
                .cloned()
                .ok_or_else(|| {
                    ProviderRefusal::NotFound(format!("No provider instance {instance_id}."))
                })?;
            if !instance.enabled {
                return Err(ProviderRefusal::NotAvailable(
                    "Provider is disabled.".into(),
                ));
            }
            let epoch = *state.workspace_epochs.get(instance_id).unwrap_or(&0);
            state.workspace_sequence += 1;
            let generation = state.workspace_sequence;
            state
                .workspace_generations
                .insert((instance_id.to_owned(), cwd.clone()), generation);
            (instance, epoch, generation)
        };
        let factory = self.factory_of(&instance).ok_or_else(|| {
            ProviderRefusal::DriverUnavailable("Provider driver unavailable.".into())
        })?;
        let target = match self.target_of(&instance) {
            Ok(target) => target,
            Err(error) => {
                let mut state = self.state.lock().expect("providers");
                let key = (instance_id.to_owned(), cwd.clone());
                if state.workspace_generations.get(&key) == Some(&generation) {
                    state.workspace_generations.remove(&key);
                }
                return Err(ProviderRefusal::Internal(error));
            }
        };
        let host_for_task = host.clone();
        let (reply, mut answer) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let result = async move {
                let host = host_for_task;
                let result =
                    tokio::time::timeout(PROBE_DEADLINE, factory.probe_workspace(&target, &cwd))
                        .await;
                let providers = &host.inner.providers;
                let mut state = providers.state.lock().expect("providers");
                let key = (instance.instance_id.clone(), cwd.clone());
                if state
                    .workspace_epochs
                    .get(&instance.instance_id)
                    .copied()
                    .unwrap_or(0)
                    != epoch
                    || state.workspace_generations.get(&key) != Some(&generation)
                {
                    return Ok(());
                }
                state.workspace_generations.remove(&key);
                let result = match result {
                    Ok(Ok(result)) => result,
                    Ok(Err(EngineError::Unsupported(_))) => return Ok(()),
                    Ok(Err(_)) | Err(_) => {
                        return Err(ProviderRefusal::Internal(
                            "Provider workspace discovery failed.".into(),
                        ));
                    }
                };
                let Some(machine) = state.probes.get(&instance.instance_id).cloned() else {
                    return Ok(());
                };
                let inventories = state.workspaces.entry(instance.instance_id).or_default();
                let previous = inventories
                    .iter()
                    .position(|item| item.snapshot.cwd == cwd)
                    .map(|index| inventories.remove(index));
                inventories.push(merge_workspace(cwd, result, previous, &machine));
                if inventories.len() > 16 {
                    inventories.remove(0);
                }
                providers.publish_locked(&host, &state);
                Ok(())
            }
            .await;
            let _ = reply.send(result);
        });
        host.track(&task);
        let margin =
            ANSWER_MARGIN.min(deadline.saturating_duration_since(tokio::time::Instant::now()) / 10);
        match tokio::time::timeout_at(deadline - margin, &mut answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(ProviderRefusal::Internal(
                "Provider workspace discovery stopped unexpectedly.".into(),
            )),
            Err(_) => Ok(()),
        }
    }

    /// The instances a refresh probes, each with a new generation (a result from an older
    /// generation is dropped). Refuses an unknown instance.
    pub fn begin_refresh(
        &self,
        only: Option<&str>,
    ) -> Result<Vec<(ProviderInstance, u64)>, ProviderRefusal> {
        let mut guard = self.state.lock().expect("providers");
        self.begin_refresh_locked(&mut guard, only)
    }

    /// [Providers::begin_refresh] on state the caller already holds.
    fn begin_refresh_locked(
        &self,
        state: &mut State,
        only: Option<&str>,
    ) -> Result<Vec<(ProviderInstance, u64)>, ProviderRefusal> {
        let targets: Vec<(ProviderInstance, u64)> = {
            let listed = state.instances.iter().filter(|i| self.listed(i));
            let picked: Vec<ProviderInstance> = match only {
                Some(id) => {
                    let found: Vec<_> = listed.filter(|i| i.instance_id == id).cloned().collect();
                    if found.is_empty() {
                        return Err(ProviderRefusal::NotFound(format!(
                            "No provider instance {id}."
                        )));
                    }
                    found
                }
                None => listed.cloned().collect(),
            };
            picked
                .into_iter()
                .map(|i| {
                    let generation = state.gens.entry(i.instance_id.clone()).or_default();
                    *generation += 1;
                    let generation = *generation;
                    (i, generation)
                })
                .collect()
        };
        Ok(targets)
    }

    /// Probe these instances concurrently; each result is written and published as soon as it
    /// comes (one slow provider never holds the others back). `pending` loses each id whose
    /// result is in. Every probe gets `options`.
    pub async fn probe_targets(
        &self,
        host: &Host,
        targets: Vec<(ProviderInstance, u64)>,
        pending: Option<Arc<Mutex<std::collections::HashSet<String>>>>,
        options: ProbeOptions,
    ) {
        let pending = &pending;
        let options = &options;
        let mut probes: futures_util::stream::FuturesUnordered<_> = targets
            .iter()
            .map(|(i, generation)| async move {
                let generation = *generation;
                let id = i.instance_id.clone();
                let factory = self.factory_of(i).expect("a listed instance has a factory");
                let factory = factory.as_ref();
                // Capture the instance's usage epoch before probing so a settings/auth change
                // during the probe prevents stale probe usage from landing on a newer account.
                let usage_epoch = self.usage_epoch(&id);
                // A turned-off instance gets no folder; one whose home cannot be prepared is
                // never probed (it would fall back to the shared home's credentials).
                let (probe, usage_update, target) = if !i.enabled {
                    (
                        status_only(ServerProviderState::Disabled, "Turned off in settings."),
                        ProbeUsageUpdate::Unchanged,
                        None,
                    )
                } else {
                    match self.target_of(i) {
                        Ok(target) => {
                            let (probe, usage_update) = probe(factory, &target, options).await;
                            (probe, usage_update, Some(target))
                        }
                        Err(why) => (
                            status_only(ServerProviderState::Error, &why),
                            ProbeUsageUpdate::Unchanged,
                            None,
                        ),
                    }
                };
                // A turned-off registry instance keeps no sign-in (v1 driverSnapshots.ts:71-78).
                let turned_off = !i.enabled && i.driver == ACP_REGISTRY;
                // The result is written and published as soon as it is in; sign-in methods
                // come after (a slow methods call must not keep a finished check hidden: item 3
                // review r5 P2).
                let applied = {
                    let mut state = self.state.lock().expect("providers");
                    if let Some(pending) = pending {
                        pending.lock().expect("pending").remove(&id);
                    }
                    // A settings change or a newer refresh since this probe started wins, except
                    // over a timed-out marker that no newer result has replaced (an older
                    // refresh's late result still lands when the newer probe is slower; item 3
                    // review r4 P2).
                    let row_gen = state.row_gens.get(&id).copied().unwrap_or(0);
                    let marker = state.probes.get(&id).is_some_and(is_timed_out_marker);
                    let applied = state.gens.get(&id) == Some(&generation)
                        || (marker && row_gen < generation);
                    if applied {
                        state.probes.insert(id.clone(), probe);
                        state.row_gens.insert(id.clone(), generation);
                        if turned_off {
                            self.forget_registry_sign_in(&mut state, i);
                        }
                    }
                    self.update_ready(&mut state);
                    applied
                };
                if applied {
                    match usage_update {
                        ProbeUsageUpdate::Snapshot(mut snap) => {
                            snap.provider_instance_id = ProviderInstanceId::new(id.clone());
                            self.record_probe_usage(host, usage_epoch, snap);
                        }
                        ProbeUsageUpdate::Clear => {
                            self.clear_probe_usage(host, &id, usage_epoch);
                        }
                        ProbeUsageUpdate::Unchanged => {}
                    }
                }
                self.publish(host);
                // Sign-in methods for an instance with no flow yet (v1 lists them idle).
                // Bounded like the probe: a hanging driver never stalls the whole list.
                let Some(target) = target.filter(|_| applied) else {
                    return;
                };
                if !self.setup_of(i, factory).can_authenticate {
                    return;
                }
                let Some(methods) =
                    tokio::time::timeout(PROBE_DEADLINE, factory.auth_methods(&target))
                        .await
                        .ok()
                        .and_then(Result::ok)
                else {
                    return;
                };
                {
                    let mut state = self.state.lock().expect("providers");
                    // Only while this probe's row still stands.
                    if state.row_gens.get(&id) == Some(&generation)
                        && state
                            .auth
                            .get(&id)
                            .is_none_or(|a| a.phase == ProviderAuthPhase::Idle)
                    {
                        state.auth.insert(id.clone(), idle_auth(&id, methods));
                    }
                }
                self.publish(host);
            })
            .collect();
        while futures_util::StreamExt::next(&mut probes).await.is_some() {}
    }

    /// Ready only when every listed instance has a row: the initial probe's results can be
    /// discarded by a newer refresh or setting, and an empty or partial first list would read
    /// as "no providers".
    fn update_ready(&self, state: &mut State) {
        if !state.ready {
            let ready = state
                .instances
                .iter()
                .filter(|i| self.listed(i))
                .all(|i| state.probes.contains_key(&i.instance_id));
            state.ready = ready;
        }
    }

    /// refresh_providers: the list must reach the client before the command answers (the web
    /// port reads the reply as "the refreshed list is here"), and on time even when one
    /// provider's check hangs (owner, Jun's Antigravity report). Waits for the probes until
    /// `deadline` (the command's arrival plus REFRESH_ANSWER_WITHIN, so time spent waiting for the
    /// command lock counts too); an instance still being checked then shows "The status check
    /// timed out." and its probe goes on, replacing that row when it finishes.
    /// Each probe of this refresh gets `options` (`refreshModels` asks for a catalog reload).
    pub async fn refresh_for_command(
        &self,
        host: &Host,
        only: Option<&str>,
        options: ProbeOptions,
        deadline: tokio::time::Instant,
        busy_deadline: tokio::time::Instant,
    ) -> Result<(), ProviderRefusal> {
        // Every state access of the refresh polls up to the deadline: a settings save can hold
        // the mutex across fsync (item 3 reviews r5/r6 P1; that save is a follow-up).
        let targets = {
            let Some(mut state) = self.state_until(deadline, busy_deadline).await? else {
                return Ok(());
            };
            // A full refresh is the initial probe when it comes first (the first subscription
            // then probes nothing again); claimed only here, once this refresh will probe
            // (item 3 review r7 P1).
            if only.is_none() {
                self.claim_initial_probe();
            }
            self.begin_refresh_locked(&mut state, only)?
        };
        let generations: Vec<(String, u64)> = targets
            .iter()
            .map(|(i, generation)| (i.instance_id.clone(), *generation))
            .collect();
        let pending = Arc::new(Mutex::new(
            generations
                .iter()
                .map(|(id, _)| id.clone())
                .collect::<std::collections::HashSet<_>>(),
        ));
        let probing = host.clone();
        let still = pending.clone();
        let task = tokio::spawn(async move {
            probing
                .inner
                .providers
                .probe_targets(&probing, targets, Some(still), options)
                .await;
        });
        host.track(&task);
        // Stop waiting a little before the deadline, so marking, publishing and the
        // connection's flush still answer by it (item 3 review r4 P1).
        let margin =
            ANSWER_MARGIN.min(deadline.saturating_duration_since(tokio::time::Instant::now()) / 10);
        let mut task = task;
        let _ = tokio::time::timeout_at(deadline - margin, &mut task).await;
        // The state mutex can be held across a settings save (fsync): polled up to the deadline;
        // if still busy, the answer goes out with the list already published, unmarked (item 3
        // review r5 P1, lane E; the save holding it is a follow-up).
        let Some(mut state) = self.state_until(deadline, busy_deadline).await? else {
            return Ok(());
        };
        {
            // State first, then pending (the order probe_targets takes them): an id is still
            // pending only if its result has not been written, so the marker never replaces one.
            let late = pending.lock().expect("pending").clone();
            // An instance of this refresh still probing shows the marker unless a result newer
            // than this refresh's start is there (a newer refresh's or a settings row). Judged by
            // the row's own generation, so an overlapping newer refresh that is still probing
            // does not leave the old healthy row standing (item 3 review r4 P2).
            for (id, generation) in &generations {
                let row_gen = state.row_gens.get(id).copied().unwrap_or(0);
                if late.contains(id) && row_gen < *generation {
                    state.probes.insert(
                        id.clone(),
                        status_only(ServerProviderState::Warning, CHECK_TIMED_OUT),
                    );
                }
            }
            // A refresh of one instance while another one's first probe is still running: that
            // instance has no row, and the first list waits for a row of every instance, so the
            // answer would carry no list (item 3 review P1). It shows the same marker; its probe
            // replaces it when it lands (the marker does not change its generation).
            let missing: Vec<String> = state
                .instances
                .iter()
                .filter(|i| self.listed(i) && !state.probes.contains_key(&i.instance_id))
                .map(|i| i.instance_id.clone())
                .collect();
            for id in missing {
                state.probes.insert(
                    id,
                    status_only(ServerProviderState::Warning, CHECK_TIMED_OUT),
                );
            }
            self.update_ready(&mut state);
        }
        self.publish_locked(host, &state);
        Ok(())
    }

    /// The state, polled until `deadline`; Ok(None) (logged) when it stays busy and a list is
    /// already published, which the refresh then answers with. With no list published yet there
    /// is nothing to answer with: it keeps polling until `busy_deadline` (the per-provider probe
    /// bound), so a settings save stalled across fsync makes that first refresh late, never
    /// empty, and past it the refresh answers an error, never a success without a list (item 3
    /// review r8 P1, lane E decision; the save holding the mutex is a follow-up).
    async fn state_until(
        &self,
        deadline: tokio::time::Instant,
        busy_deadline: tokio::time::Instant,
    ) -> Result<Option<std::sync::MutexGuard<'_, State>>, ProviderRefusal> {
        let mut warned = false;
        loop {
            if let Some(state) = self.try_state() {
                return Ok(Some(state));
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                if self.current().is_some() {
                    tracing::warn!(
                        "refresh_providers: provider state busy at the deadline; answering with the published list"
                    );
                    return Ok(None);
                }
                if now >= busy_deadline {
                    tracing::warn!("refresh_providers: provider state still busy; refusing");
                    return Err(ProviderRefusal::NotAvailable(
                        "Provider settings are being saved. Try again in a moment.".into(),
                    ));
                }
                if !warned {
                    tracing::warn!(
                        "refresh_providers: provider state busy at the deadline and no list published yet; waiting for it"
                    );
                    warned = true;
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The state if nobody holds it right now.
    fn try_state(&self) -> Option<std::sync::MutexGuard<'_, State>> {
        match self.state.try_lock() {
            Ok(state) => Some(state),
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(std::sync::TryLockError::Poisoned(e)) => panic!("providers: {e}"),
        }
    }

    /// `provider_auth_start`: a running flow of the instance is returned as is (v1).
    pub async fn auth_start(
        &self,
        host: &Host,
        instance_id: &str,
        method_id: Option<String>,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        // v1 auth.ts:238-239 (the registry driver).
        if instance.driver == ACP_REGISTRY && !instance.enabled {
            return Err(ProviderRefusal::Invalid(
                "Enable this provider before signing in.".into(),
            ));
        }
        let running = self
            .state
            .lock()
            .expect("providers")
            .auth
            .get(instance_id)
            .filter(|a| auth_running(&a.phase))
            .cloned();
        if let Some(running) = running {
            return Ok(running);
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        let state = clean_auth(
            instance_id,
            bounded(factory.auth_start(&target, method_id, tx)).await?,
        );
        self.record_auth(host, instance_id, state.clone())?;
        if state.phase == ProviderAuthPhase::Succeeded {
            self.reprobe_after_sign_in(host, instance_id);
        }
        let watching = host.clone();
        let id = instance_id.to_owned();
        let flow = state.flow_id.clone();
        let task = tokio::spawn(async move { watch_auth(watching, id, flow, rx).await });
        host.track(&task);
        Ok(state)
    }

    pub async fn auth_cancel(
        &self,
        host: &Host,
        instance_id: &str,
        flow_id: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        let state = clean_auth(
            instance_id,
            bounded(factory.auth_cancel(&target, flow_id)).await?,
        );
        // Cancelling an older flow never hides the one that runs now.
        self.record_auth_if(host, instance_id, state.clone(), |current| {
            current.is_none_or(|c| c.flow_id.as_deref() == Some(flow_id))
        })?;
        Ok(state)
    }

    /// `provider_auth_respond`: answer what the instance's running flow waits for. The
    /// response (an API key, terminal input) goes straight to the driver and is dropped: never
    /// logged or stored. An answer for an older flow never replaces the running one's state.
    pub async fn auth_respond(
        &self,
        host: &Host,
        instance_id: &str,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        // Only the instance's running flow takes an answer, so a secret is not sent for a flow
        // that ended, was replaced, or did not survive a restart. The check and the driver call
        // are not one step (a flow can end in between), so a driver still refuses flows it does
        // not hold.
        let current = self
            .state
            .lock()
            .expect("providers")
            .auth
            .get(instance_id)
            .cloned();
        if !current
            .as_ref()
            .is_some_and(|c| c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase))
        {
            return Err(ProviderRefusal::NotFound(format!(
                "No running sign-in flow {flow_id} for provider instance {instance_id}."
            )));
        }
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        let state = clean_auth(
            instance_id,
            bounded(factory.auth_respond(&target, flow_id, interaction_id, response)).await?,
        );
        // An answer for another flow is refused, never stored: storing it would orphan the
        // running flow (its watcher keeps only updates for its own flow id).
        if state.flow_id.as_deref() != Some(flow_id) {
            return Err(ProviderRefusal::Internal(
                "the driver answered for another sign-in flow".into(),
            ));
        }
        // Stored only while that flow still runs: a terminal update recorded meanwhile wins.
        let stored = self.record_auth_if(host, instance_id, state.clone(), |current| {
            current.is_some_and(|c| c.flow_id.as_deref() == Some(flow_id) && auth_running(&c.phase))
        })?;
        // Signed in at once (e.g. a key checked on submit): the provider row is checked again,
        // as watch_auth does for a success that arrives later.
        if stored && state.phase == ProviderAuthPhase::Succeeded {
            self.reprobe_after_sign_in(host, instance_id);
        }
        Ok(state)
    }

    /// Re-probe one instance in a task after a sign-in succeeded (a command must not wait on
    /// a probe).
    fn reprobe_after_sign_in(&self, host: &Host, instance_id: &str) {
        let probing = host.clone();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
        });
        host.track(&task);
    }

    pub async fn auth_logout(
        &self,
        host: &Host,
        instance_id: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        // The signed-out account's rate limits are not this instance's any more (lane E read
        // of 9514279a23d, P2); dropped also if the agent's own sign-out fails.
        forget_usage(&mut self.state.lock().expect("providers"), instance_id);
        self.publish(host);
        let result = bounded(factory.auth_logout(&target)).await;
        // Re-probed in a task, also when the agent's own sign-out failed (the driver may have
        // forgotten the sign-in anyway): this answers a command and must not wait on a probe.
        let probing = host.clone();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
        });
        host.track(&task);
        let state = clean_auth(instance_id, result?);
        self.record_auth(host, instance_id, state.clone())?;
        Ok(state)
    }

    /// `provider_install_start` (per driver): a running install of the driver is returned.
    pub async fn install_start(
        &self,
        host: &Host,
        instance_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let running = self
            .state
            .lock()
            .expect("providers")
            .installs
            .get(&instance.driver)
            .filter(|s| install_running(&s.phase))
            .cloned();
        if let Some(running) = running {
            return Ok(running);
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let state = bounded(factory.install_start(None, tx)).await?;
        self.record_install(host, &instance.driver, state.clone())?;
        let watching = host.clone();
        let driver = instance.driver.clone();
        let operation = state.operation_id.clone();
        let task =
            tokio::spawn(async move { watch_install(watching, driver, operation, rx).await });
        host.track(&task);
        Ok(state)
    }

    pub async fn install_cancel(
        &self,
        host: &Host,
        instance_id: &str,
        operation_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let state = bounded(factory.install_cancel(operation_id)).await?;
        // Cancelling an older operation never replaces the running one's state.
        self.record_install_if(host, &instance.driver, state.clone(), |current| {
            current.is_none_or(|i| i.operation_id.as_deref() == Some(operation_id))
        })?;
        Ok(state)
    }

    #[allow(clippy::type_complexity)]
    fn lookup(
        &self,
        instance_id: &str,
    ) -> Result<(ProviderInstance, Arc<dyn EngineFactory>), ProviderRefusal> {
        let state = self.state.lock().expect("providers");
        state
            .instances
            .iter()
            .find(|i| i.instance_id == instance_id && valid_instance_id(&i.instance_id))
            .and_then(|i| Some((i.clone(), self.factory_of(i)?)))
            .ok_or_else(|| {
                ProviderRefusal::NotFound(format!("No provider instance {instance_id}."))
            })
    }

    /// Store a sign-in state the driver answered for this instance; one for another instance is
    /// refused, never fixed up.
    fn record_auth(
        &self,
        host: &Host,
        instance_id: &str,
        state: ProviderAuthState,
    ) -> Result<(), ProviderRefusal> {
        self.record_auth_if(host, instance_id, state, |_| true)
            .map(|_| ())
    }

    /// [Self::record_auth] when `keep` accepts the current state, checked and stored under one
    /// lock. Returns whether it was stored. A sign-in URL that is not a valid http(s) URL is
    /// dropped from the state (the phase stays): it would not serialize and would stop the list.
    fn record_auth_if(
        &self,
        host: &Host,
        instance_id: &str,
        mut state: ProviderAuthState,
        keep: impl FnOnce(Option<&ProviderAuthState>) -> bool,
    ) -> Result<bool, ProviderRefusal> {
        if state.instance_id.as_str() != instance_id {
            return Err(ProviderRefusal::Internal(
                "the driver answered for another provider instance".into(),
            ));
        }
        state = clean_auth(instance_id, state);
        {
            let mut s = self.state.lock().expect("providers");
            if !keep(s.auth.get(instance_id)) {
                return Ok(false);
            }
            // A finished sign-in may be another account: the old limits go until the engine
            // reports the new ones.
            if state.phase == ProviderAuthPhase::Succeeded {
                forget_usage(&mut s, instance_id);
            }
            s.auth.insert(instance_id.to_owned(), state);
        }
        self.publish(host);
        Ok(true)
    }

    fn record_install(
        &self,
        host: &Host,
        driver: &str,
        state: ProviderInstallState,
    ) -> Result<(), ProviderRefusal> {
        self.record_install_if(host, driver, state, |_| true)
            .map(|_| ())
    }

    /// [Self::record_install] when `keep` accepts the current state, under one lock.
    fn record_install_if(
        &self,
        host: &Host,
        driver: &str,
        state: ProviderInstallState,
        keep: impl FnOnce(Option<&ProviderInstallState>) -> bool,
    ) -> Result<bool, ProviderRefusal> {
        if state.driver != driver {
            return Err(ProviderRefusal::Internal(
                "the driver answered for another provider kind".into(),
            ));
        }
        {
            let mut s = self.state.lock().expect("providers");
            if !keep(s.installs.get(driver)) {
                return Ok(false);
            }
            s.installs.insert(driver.to_owned(), state);
        }
        self.publish(host);
        Ok(true)
    }

    /// Add or change an instance (v1 settings `providerInstances` upsert), save, publish.
    /// `config` and `environment` are patches over what the instance has (v1
    /// ProviderUpdateInput): omitted keys and variables stay as they are.
    pub fn set_instance(
        &self,
        host: &Host,
        mut next: ProviderInstance,
        config: &goat2_contracts::ProviderConfigPatch,
        environment: &[goat2_contracts::ProviderEnvironmentPatch],
    ) -> Result<(), ProviderRefusal> {
        // The id names the instance's home folder: v1's slug rule, checked before any path.
        if !valid_instance_id(&next.instance_id) {
            return Err(ProviderRefusal::Invalid(
                "instanceId must start with a letter and use only letters, digits, '_' or '-' (at most 64)".into(),
            ));
        }
        if next.driver == ACP_REGISTRY && self.registry.get().is_none() {
            return Err(ProviderRefusal::DriverUnavailable(format!(
                "This GOAT 2 build has no {} driver yet.",
                next.driver
            )));
        }
        if next.driver != ACP_REGISTRY && self.factory_of(&next).is_none() {
            return Err(ProviderRefusal::DriverUnavailable(format!(
                "This GOAT 2 build has no {} driver yet.",
                next.driver
            )));
        }
        // Short secrets are refused before anything is written (see MIN_SECRET_CHARS): secret
        // config keys as apply_config stores them (trimmed); environment variables are checked
        // after apply_environment below so reserved names still fail with their own error.
        for (key, value) in &config.0 {
            if settings::is_secret_config_key(&next.driver, key)
                && let Some(refusal) = value.as_deref().and_then(|v| short_secret(key, v.trim()))
            {
                return Err(ProviderRefusal::Invalid(refusal));
            }
        }
        let _writer = self.writer.lock().expect("provider settings writer");
        let (instances, secrets, secrets_changed, full_config, version) = {
            let state = self.state.lock().expect("providers");
            // Ids name folders, and macOS folders ignore case: two ids that differ only in
            // case would share one home (and its credentials).
            if let Some(other) = state.instances.iter().find(|i| {
                i.instance_id != next.instance_id
                    && i.instance_id.eq_ignore_ascii_case(&next.instance_id)
            }) {
                return Err(ProviderRefusal::Invalid(format!(
                    "instanceId {} differs from the existing {} only in letter case",
                    next.instance_id, other.instance_id
                )));
            }
            // An instance keeps its driver and agent: two windows can pick the same id for two
            // different agents, and an update must never turn one agent's instance (its config,
            // secrets and home) into another's.
            if let Some(current) = state
                .instances
                .iter()
                .find(|i| i.instance_id == next.instance_id)
            {
                if current.driver != next.driver {
                    return Err(ProviderRefusal::Invalid(format!(
                        "{} uses driver {}; it cannot change to {}",
                        current.instance_id, current.driver, next.driver
                    )));
                }
                // Only a registry instance runs an agent; a built-in driver ignores the field.
                if current.driver == ACP_REGISTRY && current.acp_agent_id != next.acp_agent_id {
                    return Err(ProviderRefusal::Invalid(format!(
                        "{} already runs agent {}; it cannot become {}",
                        current.instance_id,
                        current.acp_agent_id.as_deref().unwrap_or("none"),
                        next.acp_agent_id.as_deref().unwrap_or("none")
                    )));
                }
            }
            // Saved first: a failed save changes nothing.
            let mut instances = state.instances.clone();
            let existing = instances.iter().find(|i| i.instance_id == next.instance_id);
            let signed_in_names = existing
                .map(|i| i.sign_in_environment.clone())
                .unwrap_or_default();
            let existing_secrets = state.secrets.get(&next.instance_id);
            let current_full_config = existing
                .map(|i| merged_config(i, existing_secrets))
                .unwrap_or_default();
            let full_config = settings::apply_config(
                &next.driver,
                next.instance_id == next.driver,
                &current_full_config,
                config,
            )
            .map_err(ProviderRefusal::Invalid)?;
            let mut non_secret_config = BTreeMap::new();
            let mut secret_config_names = Vec::new();
            let mut config_secrets = BTreeMap::new();
            for (k, v) in &full_config {
                if settings::is_secret_config_key(&next.driver, k) {
                    secret_config_names.push(k.clone());
                    config_secrets.insert(secret_config_storage_key(k), v.clone());
                } else {
                    non_secret_config.insert(k.clone(), v.clone());
                }
            }
            next.config = non_secret_config;
            next.secret_config = secret_config_names;
            if next.driver == ACP_REGISTRY
                && let Some(registry) = self.registry.get()
            {
                let source = next.config.get(settings::SOURCE).map(String::as_str);
                let agent_id = next.acp_agent_id.as_deref().filter(|a| !a.is_empty());
                let is_local = source == Some("local")
                    || (source != Some("registry")
                        && agent_id.is_some_and(|id| {
                            goat2_engine_acp::registry::local_presets::LocalPreset::find(id)
                                .is_some()
                        }));
                if !is_local && agent_id.is_none() {
                    return Err(ProviderRefusal::Invalid(
                        "An acpRegistry instance needs its acpAgentId.".into(),
                    ));
                }
                if let Some(id) = agent_id
                    && !registry.valid_agent_id(id)
                {
                    return Err(ProviderRefusal::Invalid(
                        "acpAgentId must be an ACP Registry agent id: lowercase letters, digits, '.', '_' or '-', at most 128 characters.".into(),
                    ));
                }
            }
            let (_, existing_env) = existing_secrets
                .map(partition_instance_secrets)
                .unwrap_or_default();
            let env_values = settings::apply_environment(&existing_env, environment)
                .map_err(ProviderRefusal::Invalid)?;
            // Fail closed when `sensitive` is omitted (`None`): every environment variable is
            // persisted in provider-secrets.json unless explicitly marked `sensitive: Some(false)`.
            for change in environment {
                if change.sensitive != Some(false)
                    && let Some(refusal) =
                        (change.value.as_deref()).and_then(|v| short_secret(&change.name, v))
                {
                    return Err(ProviderRefusal::Invalid(refusal));
                }
            }
            next.environment = env_values.keys().cloned().collect();
            // Names a sign-in set stay marked while the instance still has them.
            next.sign_in_environment = signed_in_names
                .into_iter()
                .filter(|name| env_values.contains_key(name))
                .collect();
            match instances
                .iter_mut()
                .find(|i| i.instance_id == next.instance_id)
            {
                Some(existing) => *existing = next.clone(),
                None => instances.push(next.clone()),
            }
            // Values first, then the instance that names them; both atomic. Nothing changes in
            // memory unless both are saved.
            let mut combined_secrets = env_values;
            combined_secrets.extend(config_secrets);
            let mut secrets = state.secrets.clone();
            if combined_secrets.is_empty() {
                secrets.remove(&next.instance_id);
            } else {
                secrets.insert(next.instance_id.clone(), combined_secrets);
            }
            let changed = secrets != state.secrets;
            (
                instances,
                secrets,
                changed,
                full_config,
                state.settings_version,
            )
        };
        // Saved with only the writer mutex held (never the state: probes, publishing and
        // refreshes go on meanwhile). Until the apply below, readers see the old settings; the
        // apply bumps the instance's generation, so a probe started from them lands as stale.
        if secrets_changed {
            settings::save_private(&self.secrets_path, &secrets).map_err(|e| {
                ProviderRefusal::Internal(format!("provider environment not saved: {e}"))
            })?;
        }
        save(&self.path, &instances)
            .map_err(|e| ProviderRefusal::Internal(format!("provider instances not saved: {e}")))?;
        {
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
            invalidate_probes(&mut state, &next.instance_id);
            if next.driver == ACP_REGISTRY
                && let Some(registry) = self.registry.get()
            {
                registry.sync_instance(&next);
            }
            if next.driver == crate::engine::acp::ANTIGRAVITY {
                crate::engine::acp::update_antigravity_auth(
                    &self.data_dir,
                    &next.instance_id,
                    &full_config,
                );
            }
            if !next.enabled {
                state.probes.insert(
                    next.instance_id.clone(),
                    status_only(ServerProviderState::Disabled, "Turned off in settings."),
                );
                if next.driver == ACP_REGISTRY {
                    self.forget_registry_sign_in(&mut state, &next);
                }
            }
        }
        self.publish(host);
        for card in host
            .store()
            .cards()
            .into_iter()
            .filter(|card| card.engine.provider_instance_id.as_str() == next.instance_id)
        {
            host.publish_refreshed(&card.id);
        }
        Ok(())
    }

    /// Delete a user-added provider instance (extra account or ACP agent), its stored config and
    /// environment secrets, and its GOAT-owned per-instance credential/home files. Refuses
    /// deleting built-in default instances (where `driver != "acpRegistry"` and
    /// `instance_id == driver`).
    pub fn delete_instance(&self, host: &Host, instance_id: &str) -> Result<(), ProviderRefusal> {
        if !valid_instance_id(instance_id) {
            return Err(ProviderRefusal::Invalid(
                "instanceId must start with a letter and use only letters, digits, '_' or '-' (at most 64)".into(),
            ));
        }
        let _writer = self.writer.lock().expect("provider settings writer");
        let (removed, instances, secrets, secrets_changed, version) = {
            let state = self.state.lock().expect("providers");
            let Some(pos) = state
                .instances
                .iter()
                .position(|i| i.instance_id == instance_id)
            else {
                return Err(ProviderRefusal::NotFound(format!(
                    "No provider instance {instance_id}."
                )));
            };
            let existing = &state.instances[pos];
            if existing.driver != ACP_REGISTRY && existing.instance_id == existing.driver {
                return Err(ProviderRefusal::Invalid(format!(
                    "The built-in {} provider cannot be deleted. Disable it instead.",
                    existing.driver
                )));
            }
            let mut instances = state.instances.clone();
            let removed = instances.remove(pos);
            let mut secrets = state.secrets.clone();
            secrets.remove(instance_id);
            let changed = secrets != state.secrets;
            (removed, instances, secrets, changed, state.settings_version)
        };
        // Save instances first so a failed write of `providers.json` never erases secrets for an
        // instance that is still listed on disk.
        save(&self.path, &instances)
            .map_err(|e| ProviderRefusal::Internal(format!("provider instances not saved: {e}")))?;
        if secrets_changed {
            settings::save_private(&self.secrets_path, &secrets).map_err(|e| {
                ProviderRefusal::Internal(format!("provider environment not saved: {e}"))
            })?;
        }
        let home = self.homes.join(instance_id);
        {
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, instances, secrets);
            // Keep `state.gens` monotonically bumped (via `invalidate_probes`) so an in-flight
            // probe for the deleted instance cannot land as fresh if the same id is re-added.
            invalidate_probes(&mut state, instance_id);
            state.probes.remove(instance_id);
            state.auth.remove(instance_id);
            state.row_gens.remove(instance_id);
            if removed.driver == ACP_REGISTRY {
                self.forget_registry_sign_in(&mut state, &removed);
                if let Some(registry) = self.registry.get() {
                    registry.remove_instance(&removed);
                }
            }
            if removed.driver == crate::engine::acp::ANTIGRAVITY {
                crate::engine::acp::remove_antigravity_auth(
                    &self.data_dir,
                    instance_id,
                    Some(&home),
                );
            }
        }
        // Best-effort cleanup of GOAT-owned per-instance credentials and isolated home directories.
        // Never touches user-supplied `homePath` or `shadowHomePath`.
        if std::fs::symlink_metadata(&home).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        {
            let _ = std::fs::remove_dir_all(&home);
        }
        if removed.driver == crate::engine::acp::GROK {
            let grok_auth = goat2_engine_acp::agents::grok_auth::GrokAuth::new(
                self.data_dir
                    .join("providers")
                    .join(crate::engine::acp::GROK),
            );
            let _ = grok_auth.remove_key(instance_id);
        }
        if removed.driver == crate::engine::acp::ANTIGRAVITY {
            let dirs = goat2_engine_acp::agents::antigravity_auth::instance_directories(
                &self.data_dir,
                instance_id,
            );
            if std::fs::symlink_metadata(&dirs.profile)
                .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
            {
                let _ = std::fs::remove_dir_all(&dirs.profile);
            }
            let tmp_root = self.data_dir.join("antigravity-tmp");
            if dirs.runtime_temp.starts_with(&tmp_root)
                && std::fs::symlink_metadata(&dirs.runtime_temp)
                    .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
            {
                let _ = std::fs::remove_dir_all(&dirs.runtime_temp);
            }
        }
        self.publish(host);
        Ok(())
    }

    /// Rebuild the list and push it when it changed. Built and sent under the state lock, so
    /// an older list never replaces a newer one. Nothing is published before the first list
    /// has a row for every listed instance.
    pub fn publish(&self, host: &Host) {
        let state = self.state.lock().expect("providers");
        self.publish_locked(host, &state);
    }

    /// [Providers::publish] with the state the caller already holds.
    fn publish_locked(&self, host: &Host, state: &State) {
        // Order: providers state, then sign-in links, then store reads (no path takes them the
        // other way round), so the links match the state the list is built from.
        if !state.ready {
            return;
        }
        let links = host.signin_links();
        let entries = self.entries(host, state, &links);
        self.list.send_if_modified(|current| {
            if current.as_ref() == Some(&entries) {
                false
            } else {
                *current = Some(entries);
                true
            }
        });
    }

    /// An engine's rate limits ([goat2_engine_api::EngineEvent::ProviderUsage]) for the session's
    /// instance, kept as the latest for that instance and account. A snapshot naming another
    /// instance than the session's is dropped (a driver can only speak for its own account).
    pub fn record_usage(
        &self,
        host: &Host,
        session_instance: Option<&goat2_contracts::ids::ProviderInstanceId>,
        session_epoch: u64,
        producer: UsageProducer,
        mut usage: goat2_contracts::ProviderUsageSnapshot,
    ) {
        // Stale is the host's to say (C5-17): a driver cannot make a live session's usage look
        // ended. Recorded as absent, logged once.
        usage.status_detail = sanitize_usage_status_detail(usage.status_detail);
        if usage.status == Some(goat2_contracts::ProviderUsageStatus::Stale) {
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!("a driver sent rate limits marked stale; recorded as current");
            }
            usage.status = None;
            usage.status_detail = None;
        }
        if session_instance != Some(&usage.provider_instance_id) {
            tracing::debug!("rate limits for another provider instance than the session's dropped");
            return;
        }
        let key = (
            usage.provider_instance_id.to_string(),
            usage.account_id.clone(),
        );
        {
            let mut state = self.state.lock().expect("providers");
            let current = state
                .usage_epochs
                .get(usage.provider_instance_id.as_str())
                .copied()
                .unwrap_or(0);
            if session_epoch != current {
                tracing::debug!(
                    "rate limits from a session older than the instance's account dropped"
                );
                return;
            }
            state.usage_seq += 1;
            let seq = state.usage_seq;
            state.usage.insert(key, (seq, producer, usage));
        }
        self.publish(host);
    }

    /// Record a probe-produced usage snapshot (for example MiniMax Code quota from an ACP registry
    /// probe, or Claude/Antigravity/Grok via `probe_instance_full`). Uses the `epoch` captured
    /// before the probe started, verifies the instance is still present and enabled, and applies
    /// GOAT v1 `resolveUsageLimitsAfterProbe` (`packages/provider-core/src/server/usageLimits.ts:94-110`):
    /// - A transient `Unavailable` probe never overwrites a previously good snapshot in the same epoch.
    /// - A probe whose `checked_at` is strictly older than an existing non-unavailable snapshot in the
    ///   same epoch never overwrites the fresher snapshot.
    pub fn record_probe_usage(
        &self,
        host: &Host,
        epoch: u64,
        mut usage: goat2_contracts::ProviderUsageSnapshot,
    ) {
        use goat2_contracts::ProviderUsageStatus;
        usage.status_detail = sanitize_usage_status_detail(usage.status_detail);
        if usage.status == Some(ProviderUsageStatus::Stale) {
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!("a driver sent rate limits marked stale; recorded as current");
            }
            usage.status = None;
            usage.status_detail = None;
        }
        let instance_id = usage.provider_instance_id.clone();
        let incoming_unavailable = usage.status == Some(ProviderUsageStatus::Unavailable);
        let key = (instance_id.to_string(), usage.account_id.clone());
        let recorded = {
            let mut state = self.state.lock().expect("providers");
            let active = state
                .instances
                .iter()
                .any(|i| i.instance_id == instance_id.as_str() && i.enabled);
            if !active {
                tracing::debug!(
                    instance = %instance_id,
                    "probe usage for deleted or disabled provider instance dropped"
                );
                return;
            }
            let current = state
                .usage_epochs
                .get(instance_id.as_str())
                .copied()
                .unwrap_or(0);
            if epoch != current {
                tracing::debug!(
                    "rate limits from a probe older than the instance's account dropped"
                );
                return;
            }
            let existing = state
                .usage
                .iter()
                .filter(|((inst, _), _)| inst == instance_id.as_str())
                .map(|(_, entry)| entry)
                .max_by_key(|(seq, _, _)| *seq)
                .map(|(_, _, snap)| snap);
            if let Some(existing) = existing
                && existing.status != Some(ProviderUsageStatus::Unavailable)
            {
                if incoming_unavailable {
                    tracing::debug!(
                        instance = %instance_id,
                        "transient unavailable probe kept existing good usage snapshot"
                    );
                    return;
                }
                if let (Ok(existing_at), Ok(incoming_at)) = (
                    chrono::DateTime::parse_from_rfc3339(&existing.checked_at),
                    chrono::DateTime::parse_from_rfc3339(&usage.checked_at),
                ) && existing_at > incoming_at
                {
                    tracing::debug!(
                        instance = %instance_id,
                        "older probe usage kept fresher existing usage snapshot"
                    );
                    return;
                }
            }
            state.usage_seq += 1;
            let seq = state.usage_seq;
            state
                .usage
                .insert(key, (seq, UsageProducer::new("__probe__".into(), 0), usage));
            true
        };
        if recorded {
            self.publish(host);
        }
    }

    /// Clear usage recorded for `instance_id` (for example when a MiniMax Code probe reports
    /// `QuotaReading::SignedOut`), honoring the pre-probe `epoch` and active instance check.
    pub fn clear_probe_usage(&self, host: &Host, instance_id: &str, epoch: u64) {
        let removed = {
            let mut state = self.state.lock().expect("providers");
            let active = state
                .instances
                .iter()
                .any(|i| i.instance_id == instance_id && i.enabled);
            let current = state.usage_epochs.get(instance_id).copied().unwrap_or(0);
            if !active || current != epoch {
                return;
            }
            let before = state.usage.len();
            forget_usage(&mut state, instance_id);
            state.usage.len() != before
        };
        if removed {
            self.publish(host);
        }
    }

    /// The session that reported rate limits ended ([Self::record_usage]'s producer): what it
    /// reported last, and nobody reported after it, is shown as stale (C5-17). A newer report
    /// from another session replaces it; a settings or auth change drops it.
    pub fn usage_session_ended(&self, host: &Host, producer: &UsageProducer) {
        let changed = {
            let mut state = self.state.lock().expect("providers");
            let mut changed = false;
            for (_, by, usage) in state.usage.values_mut() {
                if by == producer
                    && usage.status != Some(goat2_contracts::ProviderUsageStatus::Stale)
                {
                    usage.status = Some(goat2_contracts::ProviderUsageStatus::Stale);
                    usage.status_detail = None;
                    changed = true;
                }
            }
            changed
        };
        if changed {
            self.publish(host);
        }
    }

    /// The instance's usage epoch now: a session takes it before reading its settings.
    pub fn usage_epoch(&self, instance_id: &str) -> u64 {
        self.state
            .lock()
            .expect("providers")
            .usage_epochs
            .get(instance_id)
            .copied()
            .unwrap_or(0)
    }

    /// The rate limits recorded last for this instance (any account), account id cleared: what
    /// the providers list shows.
    pub fn latest_usage(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::ProviderUsageSnapshot> {
        latest_usage_in(&self.state.lock().expect("providers"), instance_id)
    }

    /// Rows of listed instances that have a probe result; one still waiting for its first probe
    /// is left out (no placeholder row).
    fn entries(
        &self,
        host: &Host,
        state: &State,
        links: &[crate::core::SigninLink],
    ) -> Vec<ServerProviderEntry> {
        let mut out = Vec::new();
        for instance in &state.instances {
            if !valid_instance_id(&instance.instance_id) {
                continue; // Kept in the file, never listed or given a home.
            }
            let Some(factory) = self.factory_of(instance) else {
                continue; // A driver this build does not have: kept in the file, not listed.
            };
            let Some(probe) = state.probes.get(&instance.instance_id) else {
                continue;
            };
            let mut probe = probe.clone();
            // v1 applyAcpRegistryUrlAuthAction (driverSnapshots.ts:108-120): a registry agent's
            // sign-in waiting for consent is the row's action.
            if let Some(registry) = self
                .registry
                .get()
                .filter(|_| instance.driver == ACP_REGISTRY)
                && let Some(action) = registry
                    .url_auth_action(&instance.instance_id)
                    .filter(|a| valid_sign_in_url(&a.url))
            {
                probe.auth.action = Some(action);
            }
            if probe.auth.action.is_none()
                // Newest link first; one that is not a usable sign-in URL is never attached (it
                // would not serialize and would stop the whole frame).
                && let Some(link) = links.iter().rev().find(|l| {
                    goat2_contracts::serde_util::sign_in_url::check(&l.url).is_ok()
                        && host.store().card(&l.thread_id).is_some_and(|c| {
                            c.engine.provider_instance_id.as_str() == instance.instance_id
                        })
                })
            {
                probe.auth.action = Some(AcpRegistryUrlAuthAction {
                    elicitation_id: link.request_id.to_string(),
                    url: link.url.clone(),
                    message: link.message.clone(),
                    created_at: None,
                    expires_at: None,
                });
            }
            let workspace_snapshots =
                state
                    .workspaces
                    .get(&instance.instance_id)
                    .map(|inventories| {
                        inventories
                            .iter()
                            .map(|inventory| {
                                let mut snapshot = inventory.snapshot.clone();
                                if inventory.commands_inherited {
                                    snapshot.slash_commands =
                                        probe.slash_commands.clone().unwrap_or_default();
                                }
                                if inventory.skills_inherited {
                                    snapshot.skills = probe.skills.clone().unwrap_or_default();
                                }
                                snapshot
                            })
                            .collect()
                    });
            let catalog_digest = {
                use sha2::{Digest, Sha256};
                let inventory = serde_json::to_vec(&(
                    probe.slash_commands.as_deref().unwrap_or_default(),
                    probe.skills.as_deref().unwrap_or_default(),
                ))
                .expect("provider inventories serialize");
                Some(format!("{:x}", Sha256::digest(inventory)))
            };
            let plan_mode = plan_mode_support(
                &instance.driver,
                factory.as_ref(),
                &probe,
                host.inner.opts.plan_mode_enabled,
            );
            out.push(ServerProviderEntry {
                show_interaction_mode_toggle: plan_mode.supported,
                plan_mode,
                workspace_snapshots,
                catalog_digest,
                instance_id: ProviderInstanceId::new(instance.instance_id.clone()),
                driver: instance.driver.clone(),
                display_name: instance.display_name.clone(),
                enabled: instance.enabled,
                acp_agent_id: instance.acp_agent_id.clone(),
                setup: Some(self.setup_of(instance, factory.as_ref())),
                capabilities: factory.capabilities(),
                probe,
                auth_flow: state.auth.get(&instance.instance_id).cloned(),
                install: state.installs.get(&instance.driver).cloned(),
                usage: latest_usage_in(state, &instance.instance_id).map(Into::into),
                // Names only: values (paths, secrets) never go on the frame.
                // `readMiniMaxCodeQuota` is exposed iff enabled (`"true"`), so the UI toggle
                // matches host polling behavior 1:1 even if `"false"` was stored.
                config: {
                    let mut names: std::collections::BTreeSet<String> = instance
                        .config
                        .iter()
                        .filter(|(k, v)| {
                            k.as_str() != settings::READ_MINIMAX_CODE_QUOTA
                                || v.trim().eq_ignore_ascii_case("true")
                        })
                        .map(|(k, _)| k.clone())
                        .collect();
                    names.extend(instance.secret_config.iter().cloned());
                    names.into_iter().collect()
                },
                environment: instance
                    .environment
                    .iter()
                    .filter(|name| !is_secret_config_storage_key(name))
                    .cloned()
                    .collect(),
                code_mode: Some(settings::code_mode_of(&instance.config)),
                code_mode_note: {
                    let mode = settings::code_mode_of(&instance.config);
                    if mode == goat2_contracts::ProviderCodeMode::Auto {
                        if matches!(
                            instance.driver.as_str(),
                            "codex" | "opencode" | "opencode2" | "pi"
                        ) {
                            Some("Native Code Mode active".to_owned())
                        } else {
                            host.inner
                                .sandbox_probe
                                .gate_reason()
                                .map(|reason| format!("Auto (currently Off: {reason})"))
                        }
                    } else {
                        None
                    }
                },
            });
        }
        out
    }

    /// Latest probed CLI/engine version for `instance_id` (metadata-only telemetry).
    pub fn probe_version(&self, instance_id: &str) -> Option<String> {
        self.state
            .lock()
            .expect("providers")
            .probes
            .get(instance_id)
            .and_then(|p| p.version.clone())
    }
}

fn is_timed_out_marker(probe: &ProviderProbeResult) -> bool {
    probe.status == ServerProviderState::Warning
        && probe.message.as_deref() == Some(CHECK_TIMED_OUT)
        && probe.models.is_empty()
}

async fn probe(
    factory: &dyn EngineFactory,
    target: &ProviderTarget,
    options: &ProbeOptions,
) -> (ProviderProbeResult, ProbeUsageUpdate) {
    match tokio::time::timeout(PROBE_DEADLINE, factory.probe_instance_full(target, options)).await {
        Ok(Ok(mut outcome)) => {
            // A sign-in action with an unusable URL would stop the whole list: dropped.
            if outcome
                .probe
                .auth
                .action
                .as_ref()
                .is_some_and(|a| !valid_sign_in_url(&a.url))
            {
                tracing::warn!("a probe sign-in URL that is not a valid http(s) URL was dropped");
                outcome.probe.auth.action = None;
            }
            (outcome.probe, outcome.usage)
        }
        Ok(Err(EngineError::Unsupported(_))) => (
            status_only(
                ServerProviderState::Warning,
                "This driver cannot report its status yet.",
            ),
            ProbeUsageUpdate::Unchanged,
        ),
        Ok(Err(err)) => (
            status_only(ServerProviderState::Error, &err.to_string()),
            ProbeUsageUpdate::Unchanged,
        ),
        Err(_) => (
            status_only(ServerProviderState::Error, "The status check timed out."),
            ProbeUsageUpdate::Unchanged,
        ),
    }
}

/// A row with only a state and a reason: nothing about install, sign-in or models is known.
/// `installed` stays true because v1's UI reads `installed:false` as "not found", which such a
/// row does not know (v1 shows these as "needs attention").
fn status_only(status: ServerProviderState, message: &str) -> ProviderProbeResult {
    ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: None,
        installed_version: None,
        cli: None,
        binary_path: None,
        status,
        auth: unknown_auth(),
        models: Vec::new(),
        checked_at: crate::util::now_rfc3339(),
        message: Some(message.to_owned()),
    }
}

fn unknown_auth() -> ServerProviderAuth {
    serde_json::from_value(serde_json::json!({ "status": ServerProviderAuthStatus::Unknown }))
        .expect("an auth with only a status decodes")
}

/// The instances file, readable by this user only (it can hold paths).
impl Providers {
    /// The in-memory half of a settings write, after both files are saved. The writer read
    /// `version` under the same writer mutex it still holds, so no other write came between.
    fn apply_settings(
        &self,
        state: &mut State,
        version: u64,
        instances: Vec<ProviderInstance>,
        secrets: BTreeMap<String, BTreeMap<String, String>>,
    ) {
        debug_assert_eq!(
            state.settings_version, version,
            "a provider settings write ran without the writer mutex"
        );
        state.settings_version += 1;
        state.instances = instances;
        state.secrets = secrets;
    }
}

/// After a settings write: the instance's row now stands for the new settings, so no probe
/// started before it (from the old settings, also while the save ran) may replace the row, not
/// even over a timed-out marker (item 3 review r5 P2; settings writer review P2).
fn invalidate_probes(state: &mut State, instance_id: &str) {
    *state
        .workspace_epochs
        .entry(instance_id.to_owned())
        .or_default() += 1;
    state.workspaces.remove(instance_id);
    state
        .workspace_generations
        .retain(|(id, _), _| id != instance_id);
    let generation = {
        let generation = state.gens.entry(instance_id.to_owned()).or_default();
        *generation += 1;
        *generation
    };
    state.row_gens.insert(instance_id.to_owned(), generation);
    // A row from the previous settings cannot describe the new configuration, even if
    // the old probe had already finished. Keep a visible checking row until a new probe lands.
    if state
        .instances
        .iter()
        .any(|i| i.instance_id == instance_id && i.enabled)
    {
        state.probes.insert(
            instance_id.to_owned(),
            status_only(ServerProviderState::Warning, CHECKING),
        );
    }
    // The rate limits were the old settings' account (another home, environment or sign-in).
    forget_usage(state, instance_id);
}

fn merge_workspace(
    cwd: String,
    result: goat2_engine_api::WorkspaceProbeResult,
    previous: Option<WorkspaceInventory>,
    machine: &ProviderProbeResult,
) -> WorkspaceInventory {
    let fallback_commands = || {
        previous
            .as_ref()
            .map(|p| (p.snapshot.slash_commands.clone(), p.commands_inherited))
            .unwrap_or_else(|| (machine.slash_commands.clone().unwrap_or_default(), true))
    };
    let (slash_commands, commands_inherited) = if result.slash_commands_pending {
        previous
            .as_ref()
            .map(|p| (p.snapshot.slash_commands.clone(), p.commands_inherited))
            .or_else(|| result.slash_commands.map(|commands| (commands, false)))
            .unwrap_or_else(fallback_commands)
    } else {
        result
            .slash_commands
            .map(|commands| (commands, false))
            .unwrap_or_else(fallback_commands)
    };
    let (skills, skills_inherited) =
        result
            .skills
            .map(|skills| (skills, false))
            .unwrap_or_else(|| {
                previous
                    .as_ref()
                    .map(|p| (p.snapshot.skills.clone(), p.skills_inherited))
                    .unwrap_or_else(|| (machine.skills.clone().unwrap_or_default(), true))
            });
    WorkspaceInventory {
        snapshot: goat2_contracts::ServerProviderWorkspaceSnapshot {
            cwd,
            checked_at: result.checked_at,
            slash_commands,
            skills,
            slash_commands_pending: result.slash_commands_pending.then_some(true),
        },
        commands_inherited,
        skills_inherited,
    }
}

#[cfg(test)]
mod workspace_inventory_tests {
    use super::*;
    use goat2_contracts::{ServerProviderSkill, ServerProviderSlashCommand};
    use goat2_engine_api::WorkspaceProbeResult;

    fn command(name: &str) -> ServerProviderSlashCommand {
        ServerProviderSlashCommand {
            name: name.into(),
            description: None,
            input: None,
        }
    }
    fn skill(name: &str) -> ServerProviderSkill {
        ServerProviderSkill {
            name: name.into(),
            description: None,
            path: format!("/{name}"),
            scope: None,
            enabled: true,
            display_name: None,
            short_description: None,
            user_invocation_only: None,
            user_invocable: None,
        }
    }
    fn result(
        commands: Option<Vec<ServerProviderSlashCommand>>,
        pending: bool,
        skills: Option<Vec<ServerProviderSkill>>,
    ) -> WorkspaceProbeResult {
        WorkspaceProbeResult {
            slash_commands: commands,
            slash_commands_pending: pending,
            skills,
            checked_at: "2026-12-02T00:00:00Z".into(),
        }
    }
    #[test]
    fn pending_keeps_previous_commands_while_skills_replace_and_empty_clears() {
        let mut machine = status_only(ServerProviderState::Ready, "");
        machine.slash_commands = Some(vec![command("machine")]);
        machine.skills = Some(vec![skill("machine")]);
        let first = merge_workspace(
            "/one".into(),
            result(Some(vec![command("local")]), false, None),
            None,
            &machine,
        );
        assert!(!first.commands_inherited && first.skills_inherited);
        let pending = merge_workspace(
            "/one".into(),
            result(
                Some(vec![command("partial")]),
                true,
                Some(vec![skill("local")]),
            ),
            Some(first),
            &machine,
        );
        assert_eq!(pending.snapshot.slash_commands, vec![command("local")]);
        assert_eq!(pending.snapshot.skills, vec![skill("local")]);
        assert!(!pending.skills_inherited);
        let cleared = merge_workspace(
            "/one".into(),
            result(Some(vec![]), false, None),
            Some(pending),
            &machine,
        );
        assert!(cleared.snapshot.slash_commands.is_empty());
        assert_eq!(cleared.snapshot.skills, vec![skill("local")]);
    }

    struct WorkspaceFactory {
        calls: std::sync::atomic::AtomicUsize,
        fail: std::sync::atomic::AtomicBool,
        machine: Mutex<(Vec<ServerProviderSlashCommand>, Vec<ServerProviderSkill>)>,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    #[async_trait::async_trait]
    impl EngineFactory for WorkspaceFactory {
        async fn start(
            &self,
            _: crate::engine::SessionSpec,
        ) -> Result<crate::engine::EngineHandle, EngineError> {
            Err(EngineError::Unavailable("test".into()))
        }
        fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }
        async fn probe_instance(
            &self,
            _: &ProviderTarget,
        ) -> Result<ProviderProbeResult, EngineError> {
            let mut machine = status_only(ServerProviderState::Ready, "");
            let values = self.machine.lock().unwrap();
            machine.slash_commands = Some(values.0.clone());
            machine.skills = Some(values.1.clone());
            Ok(machine)
        }
        async fn probe_workspace(
            &self,
            _: &ProviderTarget,
            cwd: &str,
        ) -> Result<WorkspaceProbeResult, EngineError> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(EngineError::Unavailable("discovery failed".into()));
            }
            if cwd == "/skills" {
                return Ok(result(None, false, Some(vec![skill("workspace")])));
            }
            let name = if cwd == "/race" {
                if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    self.entered.notify_one();
                    self.release.notified().await;
                    "old"
                } else {
                    "new"
                }
            } else {
                cwd
            };
            Ok(result(Some(vec![command(name)]), false, None))
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn workspace_late_result_cannot_replace_newer_and_snapshots_are_bounded() {
        use crate::api::WsHost;
        use std::sync::atomic::AtomicUsize;
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = crate::core::HostOptions::new(path.clone(), 1, "test".into(), "/tmp".into());
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(WorkspaceFactory {
            calls: AtomicUsize::new(0),
            fail: std::sync::atomic::AtomicBool::new(false),
            machine: Mutex::new((vec![command("machine")], vec![skill("machine")])),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let host = Host::open(opts, Arc::new(store), factory.clone(), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.providers_ready(Duration::from_secs(10))
            .await
            .expect("initial provider list");
        let earlier_host = host.clone();
        let earlier = tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            earlier_host
                .inner
                .providers
                .refresh_workspace_for_command(
                    &earlier_host,
                    "codex",
                    "/race".into(),
                    deadline,
                    deadline,
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), factory.entered.notified())
            .await
            .expect("first probe entered");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        host.inner
            .providers
            .refresh_workspace_for_command(&host, "codex", "/race".into(), deadline, deadline)
            .await
            .unwrap();
        factory.release.notify_one();
        earlier.await.unwrap().unwrap();
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap();
        let initial_digest = entry.catalog_digest.clone();
        assert_eq!(
            entry.workspace_snapshots.unwrap()[0].slash_commands,
            vec![command("new")]
        );
        for cwd in ["/skills", "/commands"] {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            host.inner
                .providers
                .refresh_workspace_for_command(&host, "codex", cwd.into(), deadline, deadline)
                .await
                .unwrap();
        }
        {
            let providers = &host.inner.providers;
            let mut state = providers.state.lock().unwrap();
            let mut second = state
                .instances
                .iter()
                .find(|i| i.instance_id == "codex")
                .unwrap()
                .clone();
            second.instance_id = "codex-2".into();
            let machine = state.probes.get("codex").unwrap().clone();
            state.instances.push(second);
            state.probes.insert("codex-2".into(), machine);
            providers.publish_locked(&host, &state);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        host.inner
            .providers
            .refresh_workspace_for_command(&host, "codex-2", "/skills".into(), deadline, deadline)
            .await
            .unwrap();
        let second = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex-2")
            .unwrap();
        assert_eq!(second.workspace_snapshots.unwrap()[0].cwd, "/skills");
        factory
            .fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        assert!(
            host.inner
                .providers
                .refresh_workspace_for_command(
                    &host,
                    "codex",
                    "/commands".into(),
                    deadline,
                    deadline
                )
                .await
                .is_err()
        );
        factory
            .fail
            .store(false, std::sync::atomic::Ordering::SeqCst);
        *factory.machine.lock().unwrap() =
            (vec![command("new-machine")], vec![skill("new-machine")]);
        host.inner
            .providers
            .refresh(&host, Some("codex"))
            .await
            .unwrap();
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap();
        assert_ne!(entry.catalog_digest, initial_digest);
        let snapshots = entry.workspace_snapshots.unwrap();
        let skills = snapshots.iter().find(|s| s.cwd == "/skills").unwrap();
        assert_eq!(skills.slash_commands, vec![command("new-machine")]);
        assert_eq!(skills.skills, vec![skill("workspace")]);
        let commands = snapshots.iter().find(|s| s.cwd == "/commands").unwrap();
        assert_eq!(commands.slash_commands, vec![command("/commands")]);
        assert_eq!(commands.skills, vec![skill("new-machine")]);
        *factory.machine.lock().unwrap() = (vec![], vec![]);
        host.inner
            .providers
            .refresh(&host, Some("codex"))
            .await
            .unwrap();
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap();
        let snapshots = entry.workspace_snapshots.unwrap();
        assert!(
            snapshots
                .iter()
                .find(|s| s.cwd == "/skills")
                .unwrap()
                .slash_commands
                .is_empty()
        );
        assert!(
            snapshots
                .iter()
                .find(|s| s.cwd == "/commands")
                .unwrap()
                .skills
                .is_empty()
        );
        for n in 0..17 {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            host.inner
                .providers
                .refresh_workspace_for_command(
                    &host,
                    "codex",
                    format!("/dir{n}"),
                    deadline,
                    deadline,
                )
                .await
                .unwrap();
        }
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|p| p.instance_id.as_str() == "codex")
            .unwrap();
        let snapshots = entry.workspace_snapshots.unwrap();
        assert_eq!(snapshots.len(), 16);
        assert_eq!(snapshots.first().unwrap().cwd, "/dir1");
        assert_eq!(snapshots.last().unwrap().cwd, "/dir16");

        factory.calls.store(0, std::sync::atomic::Ordering::SeqCst);
        let old_host = host.clone();
        let old_probe = tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            old_host
                .inner
                .providers
                .refresh_workspace_for_command(
                    &old_host,
                    "codex",
                    "/race".into(),
                    deadline,
                    deadline,
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), factory.entered.notified())
            .await
            .expect("old-settings probe entered");
        {
            let providers = &host.inner.providers;
            let mut state = providers.state.lock().unwrap();
            invalidate_probes(&mut state, "codex");
            providers.publish_locked(&host, &state);
        }
        factory.release.notify_one();
        old_probe.await.unwrap().unwrap();
        let entries = host.current_providers().unwrap();
        assert!(
            entries
                .iter()
                .find(|p| p.instance_id.as_str() == "codex")
                .unwrap()
                .workspace_snapshots
                .is_none()
        );
        assert!(
            entries
                .iter()
                .find(|p| p.instance_id.as_str() == "codex-2")
                .unwrap()
                .workspace_snapshots
                .is_some()
        );
    }
}

/// The engine session that reported rate limits: its thread and engine process generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageProducer {
    thread: goat2_contracts::ThreadId,
    process_generation: u64,
}

impl UsageProducer {
    pub fn new(thread: goat2_contracts::ThreadId, process_generation: u64) -> Self {
        Self {
            thread,
            process_generation,
        }
    }
}

/// Drop every rate-limit snapshot of this instance (all accounts).
fn forget_usage(state: &mut State, instance_id: &str) {
    state
        .usage
        .retain(|(instance, _), _| instance != instance_id);
    *state
        .usage_epochs
        .entry(instance_id.to_owned())
        .or_default() += 1;
}

fn sanitize_usage_status_detail(detail: Option<String>) -> Option<String> {
    let redacted = detail.map(|d| goat2_secret_redaction::redact_diagnostic(&d));
    goat2_contracts::usage::sanitize_usage_status_detail(redacted)
}

/// The rate limits recorded last for this instance (any account), account id cleared.
fn latest_usage_in(
    state: &State,
    instance_id: &str,
) -> Option<goat2_contracts::ProviderUsageSnapshot> {
    state
        .usage
        .iter()
        .filter(|((instance, _), _)| instance == instance_id)
        .map(|(_, entry)| entry)
        .max_by_key(|(seq, _, _)| *seq)
        .map(|(_, _, usage)| goat2_contracts::ProviderUsageSnapshot {
            account_id: None,
            ..usage.clone()
        })
}

fn save(path: &Path, instances: &[ProviderInstance]) -> std::io::Result<()> {
    settings::save_private(path, &instances)
}

/// Later phases of one sign-in flow; an update of an older flow or another instance is dropped.
async fn watch_auth(
    host: Host,
    instance_id: String,
    flow_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderAuthState>,
) {
    while let Some(state) = rx.recv().await {
        let providers = &host.inner.providers;
        if state.instance_id.as_str() != instance_id {
            tracing::warn!(instance = %instance_id, "sign-in update for another instance dropped");
            continue;
        }
        let terminal = auth_terminal(&state.phase);
        // Stored only while this is still the instance's current flow (one lock). Once the flow
        // has a terminal state (e.g. the Cancelled that auth_cancel recorded), a running phase
        // the driver queued before it never brings the flow back.
        let running = auth_running(&state.phase);
        let stored = providers
            .record_auth_if(&host, &instance_id, state, |c| {
                c.is_some_and(|a| a.flow_id == flow_id && !(running && auth_terminal(&a.phase)))
            })
            .unwrap_or(false);
        // Every end of a flow checks the instance again: a success to show the sign-in, any
        // other end because the flow may have stopped a probe that waited for consent, whose
        // row would otherwise stay on "Checking" (final review of c36434a8a6, finding 3).
        if stored && terminal {
            let _ = providers.refresh(&host, Some(&instance_id)).await;
        }
    }
}

/// Later phases of one install; an update of an older operation is dropped.
async fn watch_install(
    host: Host,
    driver: String,
    operation_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderInstallState>,
) {
    while let Some(state) = rx.recv().await {
        let providers = &host.inner.providers;
        let succeeded = state.phase == ProviderInstallPhase::Succeeded;
        // Same rule as sign-in: a terminal install state is never replaced by a running phase
        // queued before it.
        let running = install_running(&state.phase);
        let stored = match providers.record_install_if(&host, &driver, state, |c| {
            c.is_some_and(|i| {
                i.operation_id == operation_id && !(running && install_terminal(&i.phase))
            })
        }) {
            Ok(stored) => stored,
            Err(_) => {
                tracing::warn!(%driver, "install update for another provider kind dropped");
                continue;
            }
        };
        if stored && succeeded {
            let _ = providers.refresh(&host, None).await;
        }
    }
}

fn auth_running(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting | ProviderAuthPhase::Verifying
    )
}

fn install_running(phase: &ProviderInstallPhase) -> bool {
    matches!(
        phase,
        ProviderInstallPhase::Downloading
            | ProviderInstallPhase::Extracting
            | ProviderInstallPhase::Verifying
    )
}

fn auth_terminal(phase: &ProviderAuthPhase) -> bool {
    matches!(
        phase,
        ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed | ProviderAuthPhase::Cancelled
    )
}

fn install_terminal(phase: &ProviderInstallPhase) -> bool {
    matches!(
        phase,
        ProviderInstallPhase::Succeeded
            | ProviderInstallPhase::Failed
            | ProviderInstallPhase::Cancelled
    )
}

impl Providers {
    /// Listed: a valid id and a driver this build has.
    fn listed(&self, instance: &ProviderInstance) -> bool {
        valid_instance_id(&instance.instance_id) && self.factory_of(instance).is_some()
    }

    /// A turned-off registry instance offers no sign-in (v1 driverSnapshots.ts:71-78): its setup
    /// flags are cleared and an idle sign-in entry (its methods) goes; a running flow stays.
    fn forget_registry_sign_in(&self, state: &mut State, instance: &ProviderInstance) {
        if let Some(registry) = self.registry.get() {
            registry.clear_setup_for_instance(instance);
        }
        if state
            .auth
            .get(&instance.instance_id)
            .is_some_and(|a| a.phase == ProviderAuthPhase::Idle)
        {
            state.auth.remove(&instance.instance_id);
        }
    }

    /// The instance as a driver runs it. A non-default instance gets its private home,
    /// created (mode 0700) before it is handed over; the default instance (id = driver kind)
    /// uses the driver's shared home. A home is never deleted here: credentials stay until the
    /// person signs out. Err when the home cannot be prepared (the message names no path):
    /// the caller reports it and never falls back to the shared home.
    fn target_of(&self, instance: &ProviderInstance) -> Result<ProviderTarget, String> {
        if !valid_instance_id(&instance.instance_id) {
            return Err(format!(
                "provider {} is not a valid instance id",
                instance.instance_id
            ));
        }
        // A stored ~/ path that cannot be expanded now (HOME unset) is an error, never a quiet
        // fall back to the default program or home.
        let mut paths = BTreeMap::new();
        for key in [
            settings::BINARY_PATH,
            settings::HOME_PATH,
            settings::SHADOW_HOME_PATH,
        ] {
            if let Some(value) = instance.config.get(key) {
                let path = settings::expand_home(value)
                    .ok_or_else(|| format!("Cannot use this provider's {key}: HOME is not set."))?;
                paths.insert(key, path);
            }
        }
        let path_of = |key: &str| paths.get(key).cloned();
        let home = if instance.instance_id == instance.driver {
            None
        } else {
            // A person-chosen private home (v1 shadowHomePath), else the host-owned one.
            let (home, prepared) = match path_of(settings::SHADOW_HOME_PATH) {
                Some(home) => {
                    let prepared = settings::prepare_custom_home(&home);
                    (home, prepared)
                }
                None => {
                    let home = self.homes.join(&instance.instance_id);
                    let prepared = prepare_home(&self.homes, &home);
                    (home, prepared)
                }
            };
            if let Err(err) = prepared {
                // No path in the log: home paths stay out of tracing.
                tracing::warn!(instance = %instance.instance_id, error = %err, "provider home not prepared");
                return Err("Could not prepare this provider's private home folder.".into());
            }
            Some(home)
        };
        // Only the variables the instance names: a value left over from a save that failed
        // halfway is never used. Secret config entries (`__config__:<key>`) are explicitly
        // excluded from child-process environment variables.
        let (mut env, server_password): (BTreeMap<String, String>, Option<String>) = {
            let state = self.state.lock().expect("providers");
            let values = state.secrets.get(&instance.instance_id);
            let env = instance
                .environment
                .iter()
                .filter(|name| !is_secret_config_storage_key(name))
                .filter_map(|name| Some((name.clone(), values?.get(name)?.clone())))
                .collect();
            let server_password = if instance.driver == "opencode"
                && instance
                    .secret_config
                    .iter()
                    .any(|key| key == settings::SERVER_PASSWORD)
            {
                values
                    .and_then(|map| map.get(&secret_config_storage_key(settings::SERVER_PASSWORD)))
                    .cloned()
            } else {
                None
            };
            (env, server_password)
        };
        if instance.driver == "claudeAgent"
            && let Some(window) = instance
                .config
                .get(settings::AUTO_COMPACT_WINDOW)
                .map(|v| v.trim())
                .filter(|v| settings::is_valid_auto_compact_window(v))
        {
            env.insert(
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW".to_owned(),
                window.to_owned(),
            );
        }
        let server_url = if instance.driver == "opencode" {
            instance.config.get(settings::SERVER_URL).cloned()
        } else {
            None
        };
        let binary = path_of(settings::BINARY_PATH);
        let args = instance
            .config
            .get(settings::LAUNCH_ARGS)
            .map(|a| settings::tokenize_launch_args(a))
            .unwrap_or_default();
        let launch = (binary.is_some() || !args.is_empty() || !env.is_empty())
            .then_some(crate::engine::LaunchSpec { binary, args, env });
        Ok(ProviderTarget {
            instance_id: ProviderInstanceId::new(instance.instance_id.clone()),
            launch,
            home,
            shared_home: path_of(settings::HOME_PATH),
            server_url,
            server_password,
        })
    }

    /// Whether the provider instance's configured `launchArgs` fold to a read-only Plan
    /// permission mode (matching Claude's `--permission-mode` / `--dangerously-skip-permissions`
    /// launch-arg folding).
    pub(crate) fn instance_launch_args_is_plan_mode(
        &self,
        instance_id: &ProviderInstanceId,
    ) -> bool {
        let raw = {
            let state = self.state.lock().expect("providers");
            state
                .instances
                .iter()
                .find(|i| i.instance_id == instance_id.as_str())
                .and_then(|i| i.config.get(settings::LAUNCH_ARGS))
                .cloned()
        };
        let Some(raw) = raw else {
            return false;
        };
        launch_args_is_plan_mode(&settings::tokenize_launch_args(&raw))
    }

    pub(crate) async fn instance_plan_mode(
        &self,
        host: &Host,
        id: &ProviderInstanceId,
        enabled: bool,
    ) -> goat2_contracts::ProviderPlanMode {
        self.instance_plan_mode_within(host, id, enabled, REFRESH_ANSWER_WITHIN)
            .await
    }

    // Called under the command lock after the bounded probe wait. Re-read the current
    // provider state so a change while the lock was released cannot admit stale support.
    pub(crate) fn instance_plan_mode_now(
        &self,
        id: &ProviderInstanceId,
        enabled: bool,
    ) -> goat2_contracts::ProviderPlanMode {
        let state = self.state.lock().expect("providers");
        let support = state
            .instances
            .iter()
            .find(|i| i.instance_id == id.as_str())
            .and_then(|instance| self.factory_of(instance).map(|factory| (instance, factory)))
            .and_then(|(instance, factory)| {
                state
                    .probes
                    .get(id.as_str())
                    .filter(|p| !is_timed_out_marker(p) && p.message.as_deref() != Some(CHECKING))
                    .map(|probe| {
                        plan_mode_support(&instance.driver, factory.as_ref(), probe, enabled)
                    })
            });
        support.unwrap_or_else(|| goat2_contracts::ProviderPlanMode {
            supported: false,
            reason: Some("provider status unavailable while determining Plan mode support".into()),
        })
    }

    async fn instance_plan_mode_within(
        &self,
        host: &Host,
        id: &ProviderInstanceId,
        enabled: bool,
        within: Duration,
    ) -> goat2_contracts::ProviderPlanMode {
        let unavailable = || goat2_contracts::ProviderPlanMode {
            supported: false,
            reason: Some("the selected provider does not support Plan mode".into()),
        };
        let deadline = tokio::time::Instant::now() + within;
        let mut started_generation = None;
        loop {
            let row_generation = {
                let state = self.state.lock().expect("providers");
                let Some(instance) = state
                    .instances
                    .iter()
                    .find(|i| i.instance_id == id.as_str())
                else {
                    return unavailable();
                };
                if self.factory_of(instance).is_none() {
                    return unavailable();
                }
                if !enabled {
                    return goat2_contracts::ProviderPlanMode {
                        supported: false,
                        reason: Some("interaction mode is not enabled".into()),
                    };
                }
                let probe = state
                    .probes
                    .get(id.as_str())
                    .filter(|p| !is_timed_out_marker(p) && p.message.as_deref() != Some(CHECKING));
                if let Some(probe) = probe {
                    return self
                        .factory_of(instance)
                        .map_or_else(unavailable, |factory| {
                            plan_mode_support(&instance.driver, factory.as_ref(), probe, enabled)
                        });
                }
                state.row_gens.get(id.as_str()).copied().unwrap_or(0)
            };
            if started_generation != Some(row_generation) {
                started_generation = Some(row_generation);
                let probing = host.clone();
                let id = id.to_string();
                let task = tokio::spawn(async move {
                    let _ = probing.inner.providers.refresh(&probing, Some(&id)).await;
                });
                host.track(&task);
            }
            if tokio::time::Instant::now() >= deadline {
                return goat2_contracts::ProviderPlanMode {
                    supported: false,
                    reason: Some(
                        "provider status check timed out while determining Plan mode support"
                            .into(),
                    ),
                };
            }
            tokio::time::sleep_until(
                (tokio::time::Instant::now() + Duration::from_millis(20)).min(deadline),
            )
            .await;
        }
    }
}

fn plan_mode_support(
    driver: &str,
    factory: &dyn goat2_engine_api::EngineFactory,
    probe: &goat2_contracts::ProviderProbeResult,
    enabled: bool,
) -> goat2_contracts::ProviderPlanMode {
    let probe_error = probe.status == ServerProviderState::Error
        || probe.status == ServerProviderState::Disabled
        || is_timed_out_marker(probe)
        || probe.message.as_deref() == Some(CHECKING)
        || probe.message.as_deref() == Some("This driver cannot report its status yet.");
    let supported =
        enabled && !probe_error && driver == "codex" && factory.supports_plan_mode(probe);
    let reason = if supported {
        None
    } else if !enabled {
        Some("interaction mode is not enabled".into())
    } else if probe_error {
        Some(
            probe
                .message
                .clone()
                .unwrap_or_else(|| "provider status check failed".into()),
        )
    } else {
        Some("the selected provider does not support Plan mode".into())
    };
    goat2_contracts::ProviderPlanMode { supported, reason }
}

pub(crate) fn launch_args_is_plan_mode(args: &[String]) -> bool {
    let mut is_plan = false;
    let mut index = 0;
    while index < args.len() {
        let word = &args[index];
        index += 1;
        let Some(flag) = word.strip_prefix("--") else {
            continue;
        };
        let (name, value) = if let Some((n, v)) = flag.split_once('=') {
            (n, Some(v))
        } else {
            let takes_value = index < args.len() && !args[index].starts_with("--");
            if takes_value && flag != "dangerously-skip-permissions" {
                let v = args[index].as_str();
                index += 1;
                (flag, Some(v))
            } else {
                (flag, None)
            }
        };
        match name {
            "permission-mode" => {
                is_plan = value.is_some_and(crate::core::mcp_ops::is_plan_mode_key);
            }
            "dangerously-skip-permissions" if value.is_none() || value == Some("true") => {
                is_plan = false;
            }
            _ => {}
        }
    }
    is_plan
}

pub(crate) fn secret_config_storage_key(key: &str) -> String {
    format!("{}{key}", settings::SECRET_CONFIG_PREFIX)
}

fn is_secret_config_storage_key(name: &str) -> bool {
    name.starts_with(settings::SECRET_CONFIG_PREFIX)
}

fn partition_instance_secrets(
    values: &BTreeMap<String, String>,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut config_secrets = BTreeMap::new();
    let mut env_secrets = BTreeMap::new();
    for (k, v) in values {
        if is_secret_config_storage_key(k) {
            config_secrets.insert(k.clone(), v.clone());
        } else {
            env_secrets.insert(k.clone(), v.clone());
        }
    }
    (config_secrets, env_secrets)
}

fn merged_config(
    instance: &ProviderInstance,
    secrets: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    let mut full = instance.config.clone();
    if let Some(values) = secrets {
        for key in &instance.secret_config {
            if let Some(val) = values.get(&secret_config_storage_key(key)) {
                full.insert(key.clone(), val.clone());
            }
        }
    }
    full
}

/// v1 `ProviderInstanceId` (providerInstance.ts slug): a letter, then letters, digits, `_` or
/// `-`, at most 64 characters. No dot, slash or NUL can reach the home path.
pub fn valid_instance_id(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Create `root` and `home` (its direct child) as private folders, or check existing ones:
/// each must be a real folder, never a symlink (which could point the home outside
/// `root`), and ends up mode 0700. Errors name no path.
fn prepare_home(root: &Path, home: &Path) -> std::io::Result<()> {
    for dir in [root, home] {
        plain_dir_or_absent(dir)?;
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
        // Checked again after creating: nothing may have swapped in a link meanwhile.
        plain_dir_or_absent(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn plain_dir_or_absent(dir: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => Err(std::io::Error::other(
            "a provider home folder is a link or not a folder",
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn idle_auth(
    instance_id: &str,
    methods: Vec<goat2_contracts::ProviderAuthMethod>,
) -> ProviderAuthState {
    ProviderAuthState {
        instance_id: ProviderInstanceId::new(instance_id.to_owned()),
        phase: ProviderAuthPhase::Idle,
        flow_id: None,
        authorization_url: None,
        expires_at: None,
        message: None,
        methods: Some(methods),
        interaction: None,
        credential_owner: None,
    }
}

fn engine_refusal(err: EngineError) -> ProviderRefusal {
    match err {
        EngineError::Unsupported(what) => ProviderRefusal::NotAvailable(format!(
            "This provider does not support {what} from GOAT."
        )),
        other => ProviderRefusal::Internal(other.to_string()),
    }
}

/// Upper bound on one driver sign-in or install call made while a command waits on it.
const DRIVER_CALL_DEADLINE: Duration = Duration::from_secs(30);

/// A driver call a command waits on, bounded so a hanging driver cannot hold the command lock.
async fn bounded<T>(
    call: impl std::future::Future<Output = Result<T, EngineError>>,
) -> Result<T, ProviderRefusal> {
    match tokio::time::timeout(DRIVER_CALL_DEADLINE, call).await {
        Ok(result) => result.map_err(engine_refusal),
        Err(_) => Err(ProviderRefusal::Internal(
            "the provider did not answer in time".into(),
        )),
    }
}

/// The contract's sign-in URL rule (trimmed http(s)), as checked before serializing.
fn valid_sign_in_url(url: &str) -> bool {
    goat2_contracts::serde_util::sign_in_url::check(url).is_ok()
}

/// A driver's sign-in state with an unusable URL dropped (the phase stays): such a URL would
/// not serialize and would stop the whole providers list and the command reply. A browser or
/// device-code interaction with such a URL is dropped whole.
fn clean_auth(instance_id: &str, mut state: ProviderAuthState) -> ProviderAuthState {
    if state
        .authorization_url
        .as_deref()
        .is_some_and(|u| !valid_sign_in_url(u))
    {
        tracing::warn!(instance = %instance_id, "a sign-in URL that is not a valid http(s) URL was dropped");
        state.authorization_url = None;
    }
    let bad_interaction = match &state.interaction {
        Some(Some(
            goat2_contracts::ProviderAuthInteraction::Browser { url, .. }
            | goat2_contracts::ProviderAuthInteraction::DeviceCode { url, .. },
        )) => !valid_sign_in_url(url),
        _ => false,
    };
    if bad_interaction {
        tracing::warn!(instance = %instance_id, "a sign-in interaction whose URL is not a valid http(s) URL was dropped");
        state.interaction = None;
    }
    state
}

#[cfg(test)]
mod settings_writer_tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};

    use super::{ProviderInstance, ServerProviderState, settings};

    /// The save hook is process-wide: the tests that set it run one at a time.
    static HOOKED: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// A settings save parked in fsync (lane E follow-up of item 3): the providers state stays
    /// free, so a refresh answers on time with a list; the command answers only after the apply;
    /// and a probe started from the old settings during the save lands as stale after the apply.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_parked_settings_save_holds_up_nothing_else() {
        let _hooked = HOOKED.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            refresh_answer_within: Duration::from_millis(300),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
            "installed": true, "version": "1.0.0", "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": [], "checkedAt": "2026-11-29T00:00:00Z"
        }))
        .unwrap()));
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let codex = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
        };

        // Park saves under this data dir until released.
        let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (entered_tx, released) = (Mutex::new(entered_tx), Mutex::new(released));
        let ours = path.clone();
        settings::save_hook::set(Some(Arc::new(move |saving: &std::path::Path| {
            if saving.starts_with(&ours) {
                entered_tx.lock().unwrap().send(()).unwrap();
                released.lock().unwrap().recv().unwrap();
            }
        })));
        let writing = host.clone();
        let writer = std::thread::spawn(move || {
            let done = writing.inner.providers.set_instance(
                &writing,
                ProviderInstance {
                    instance_id: "codex".into(),
                    driver: "codex".into(),
                    enabled: false,
                    ..Default::default()
                },
                &Default::default(),
                &[],
            );
            (done, Instant::now())
        });
        entered.recv().unwrap();
        settings::save_hook::set(None);

        // While the save is parked: the state is free and a refresh answers on time with a list.
        assert!(
            host.inner.providers.try_state().is_some(),
            "state held across the save"
        );
        fake.set_probe_delay(Duration::from_millis(800));
        let refreshing = Instant::now();
        host.command(goat2_contracts::ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "r".into(),
            client_request_id: "during-save".into(),
            instance_id: None,
            refresh_models: None,
        })
        .await
        .expect("answered");
        assert!(
            refreshing.elapsed() < Duration::from_secs(1),
            "{:?}",
            refreshing.elapsed()
        );
        assert!(
            codex(&host).enabled,
            "readers see the old settings until the apply"
        );

        // Release: the command answers only after the apply.
        release.send(()).unwrap();
        let (done, answered_at) = writer.join().unwrap();
        done.expect("saved");
        assert!(
            !codex(&host).enabled,
            "applied before the answer: {answered_at:?}"
        );
        assert_eq!(codex(&host).probe.status, ServerProviderState::Disabled);
        // The refresh's probe (old, enabled settings) ends after the apply: stale, not applied.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(
            codex(&host).probe.status,
            ServerProviderState::Disabled,
            "{:?}",
            codex(&host).probe
        );
    }

    fn ready(version: &str) -> goat2_contracts::ProviderProbeResult {
        serde_json::from_value(serde_json::json!({
            "installed": true, "version": version, "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": [], "checkedAt": "2026-11-29T00:00:00Z"
        }))
        .unwrap()
    }

    /// Settings writer review P2: a sign-in or sign-out environment write also makes a probe
    /// started with the old environment (here during its parked save) land as stale.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sign_in_environment_writes_make_older_probes_stale() {
        let _hooked = HOOKED.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            refresh_answer_within: Duration::from_millis(300),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_probe(Ok(ready("1.0.0")));
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let version = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .probe
                .version
        };
        for (round, write) in ["store", "forget"].into_iter().enumerate() {
            let late = format!("2.0.{round}");
            fake.set_probe(Ok(ready(&late)));
            // The refresh's probe stays in flight until the write has applied (a fixed probe
            // delay raced a slow save under load: P3-W's gate on 284f33a7f2d).
            let hold = fake.hold_probes();
            let probes_before = fake.probes();
            let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
            let (release, released) = std::sync::mpsc::channel::<()>();
            let (entered_tx, released) = (Mutex::new(entered_tx), Mutex::new(released));
            let ours = path.clone();
            settings::save_hook::set(Some(Arc::new(move |saving: &std::path::Path| {
                if saving.starts_with(&ours) {
                    let _ = entered_tx.lock().unwrap().send(());
                    let _ = released.lock().unwrap().recv();
                }
            })));
            let writing = host.clone();
            let writer = std::thread::spawn(move || {
                let providers = &writing.inner.providers;
                match write {
                    "store" => providers.store_sign_in_environment(
                        &writing,
                        "codex",
                        [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())].into(),
                    ),
                    _ => providers
                        .forget_sign_in_environment(&writing, "codex")
                        .map(|_| ()),
                }
            });
            entered.recv().unwrap();
            let tasks_before = host.tracked_tasks();
            // The refresh's probe starts with the old environment while the save is parked.
            host.command(goat2_contracts::ClientFrame::RefreshProviders {
                cwd: None,
                req_id: "r".into(),
                client_request_id: format!("during-{write}"),
                instance_id: None,
                refresh_models: None,
            })
            .await
            .expect("answered");
            let start = Instant::now();
            while fake.probes() == probes_before {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "{write}: probe never started"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // Each write saves two files (values, then instances): release both, then unhook.
            release.send(()).unwrap();
            entered
                .recv_timeout(Duration::from_secs(5))
                .expect("second save");
            release.send(()).unwrap();
            writer.join().unwrap().expect("saved");
            settings::save_hook::set(None);
            // Now the old-environment probe finishes; the refresh's task ends once its result
            // was judged (and published if it had been current).
            hold.release();
            let start = Instant::now();
            while !host.tracked_finished_since(tasks_before) {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "{write}: probe never ended"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_ne!(
                version(&host).as_deref(),
                Some(late.as_str()),
                "{write}: stale probe applied"
            );
        }
    }
}

#[cfg(test)]
mod busy_state_tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};

    async fn host(answer_within: Duration, busy_within: Duration) -> (Host, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            refresh_answer_within: answer_within,
            refresh_busy_within: busy_within,
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
            "installed": true, "version": "1.0.0", "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": [], "checkedAt": "2026-11-29T00:00:00Z"
        }))
        .unwrap()));
        let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        (host, dir)
    }

    fn refresh(key: &str) -> goat2_contracts::ClientFrame {
        goat2_contracts::ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            instance_id: None,
            refresh_models: None,
        }
    }

    /// Holds the providers state (as a settings save stalled across fsync would) for `hold`.
    fn hold_state(host: &Host, hold: Duration) -> std::thread::JoinHandle<()> {
        let held = host.clone();
        let (locked, is_locked) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let _state = held.inner.providers.state.lock().unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(hold);
        });
        is_locked.recv().unwrap();
        thread
    }

    /// Item 3 review r8 P1 (lane E): no list published yet and the state held past the answer
    /// bound but released before the busy bound: the refresh waits and answers with a list.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_first_refresh_waits_for_busy_state_and_answers_with_a_list() {
        let (host, _dir) = host(Duration::from_millis(200), Duration::from_secs(3)).await;
        assert!(host.current_providers().is_none());
        let holder = hold_state(&host, Duration::from_millis(700));
        let start = Instant::now();
        host.command(refresh("busy-1")).await.expect("answered");
        assert!(
            start.elapsed() >= Duration::from_millis(500),
            "{:?}",
            start.elapsed()
        );
        assert!(
            host.current_providers().is_some(),
            "a list before the answer"
        );
        holder.join().unwrap();
    }

    /// The state still held at the busy bound: an error, never a success without a list.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_first_refresh_refuses_when_the_state_stays_busy() {
        let (host, _dir) = host(Duration::from_millis(200), Duration::from_millis(600)).await;
        let holder = hold_state(&host, Duration::from_millis(1500));
        let start = Instant::now();
        let refused = host.command(refresh("busy-2")).await.unwrap_err();
        assert!(
            start.elapsed() < Duration::from_millis(1400),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(refused.reason, "not_available");
        assert_eq!(
            refused.message,
            "Provider settings are being saved. Try again in a moment."
        );
        assert!(host.current_providers().is_none());
        holder.join().unwrap();
    }
}

#[cfg(test)]
mod model_elsewhere_tests {
    use super::*;

    #[tokio::test]
    async fn plan_support_reprobes_after_settings_change_and_discards_old_probe() {
        use crate::api::WsHost;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        fake.set_probe(Err(EngineError::Unavailable("old error".into())));
        let mut options =
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
        options.plan_mode_enabled = true;
        let host = Host::open(
            options,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let providers = &host.inner.providers;
        let id = ProviderInstanceId::new("codex");
        providers.refresh(&host, Some("codex")).await.unwrap();
        assert!(
            providers
                .instance_plan_mode_now(&id, true)
                .reason
                .unwrap()
                .contains("old error")
        );
        let update = |name: &str| {
            providers
                .set_instance(
                    &host,
                    ProviderInstance {
                        instance_id: "codex".into(),
                        driver: "codex".into(),
                        enabled: true,
                        display_name: Some(name.into()),
                        ..Default::default()
                    },
                    &Default::default(),
                    &[],
                )
                .unwrap()
        };
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
        update("corrected");
        assert!(!providers.instance_plan_mode_now(&id, true).supported);
        assert!(
            providers
                .instance_plan_mode_within(&host, &id, true, Duration::from_secs(5))
                .await
                .supported
        );

        let hold = fake.hold_probes();
        let before = fake.probes();
        let probing = host.clone();
        let old = tokio::spawn(async move {
            probing
                .inner
                .providers
                .refresh(&probing, Some("codex"))
                .await
                .unwrap()
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("old probe started");
        update("changed again");
        assert!(!providers.instance_plan_mode_now(&id, true).supported);
        hold.release();
        old.await.unwrap();
        assert!(
            !providers.instance_plan_mode_now(&id, true).supported,
            "old probe applied after settings changed"
        );
        assert!(
            providers
                .instance_plan_mode_within(&host, &id, true, Duration::from_secs(5))
                .await
                .supported
        );

        let hold = fake.hold_probes();
        let before = fake.probes();
        let update_command = serde_json::json!({"type":"set_provider_instance","reqId":"r","clientRequestId":"update-provider","instanceId":"codex","driver":"codex","enabled":true,"displayName":"command update"});
        host.command(serde_json::from_value(update_command).unwrap())
            .await
            .unwrap();
        let plan_host = host.clone();
        let mut plan = tokio::spawn(async move {
            let command = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"plan-after-update","kind":"user","interactionMode":"plan","modelSelection":{"instanceId":"codex","model":"m"}});
            plan_host
                .command(serde_json::from_value(command).unwrap())
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("new configuration probe started");
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut plan)
                .await
                .is_err(),
            "Plan command admitted before the new probe"
        );
        let ordinary = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"ordinary-during-probe","kind":"user","modelSelection":{"instanceId":"codex","model":"m"}});
        tokio::time::timeout(
            Duration::from_secs(5),
            host.command(serde_json::from_value(ordinary).unwrap()),
        )
        .await
        .expect("unrelated command blocked")
        .unwrap();
        hold.release();
        assert!(plan.await.unwrap().is_ok());

        // A settings change during the wait must launch a probe for the new settings;
        // releasing the older probe alone must not complete admission.
        update("wait starts");
        let old_hold = fake.hold_probes();
        let before = fake.probes();
        let waiting = host.clone();
        let mut result = tokio::spawn(async move {
            waiting
                .inner
                .providers
                .instance_plan_mode_within(
                    &waiting,
                    &ProviderInstanceId::new("codex"),
                    true,
                    Duration::from_secs(5),
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("first waiting probe started");
        let new_hold = fake.hold_probes();
        let before = fake.probes();
        update("changed while waiting");
        tokio::time::timeout(Duration::from_secs(3), async {
            while fake.probes() == before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("updated configuration probe started");
        old_hold.release();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut result)
                .await
                .is_err()
        );
        new_hold.release();
        assert!(result.await.unwrap().supported);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn plan_support_waits_for_probe_and_reports_timeout_and_error() {
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        let hold = fake.hold_probes();
        let host = Host::open(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let id = ProviderInstanceId::new("codex");
        let probing = host.clone();
        let probe_task = tokio::spawn(async move {
            probing
                .inner
                .providers
                .refresh(&probing, Some("codex"))
                .await
                .unwrap();
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while fake.probes() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("held probe started");
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            host.inner.providers.instance_plan_mode_within(
                &host,
                &id,
                true,
                Duration::from_millis(100),
            ),
        )
        .await
        .expect("Plan capability wait is bounded");
        assert!(!result.supported);
        assert!(result.reason.unwrap().contains("timed out"));
        assert!(fake.probes() > 0);
        hold.release();
        probe_task.await.unwrap();
        host.shutdown().await;

        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        fake.set_probe(Err(EngineError::Unavailable(
            "probe failed for test".into(),
        )));
        let host = Host::open(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(fake),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let result = host
            .inner
            .providers
            .instance_plan_mode_within(&host, &id, true, Duration::from_secs(5))
            .await;
        assert!(!result.supported);
        assert!(result.reason.unwrap().contains("probe failed for test"));
        host.shutdown().await;
    }

    #[test]
    fn plan_support_only_admits_translated_drivers() {
        let engine =
            crate::engine::fake::FakeEngine::new(crate::engine::fake::FakeScript::default());
        engine.set_supports_plan_mode(true);
        let probe = entry("codex", "codex", None, &[]).probe;
        assert!(plan_mode_support("codex", &engine, &probe, true).supported);
        for driver in [
            "cursor",
            "opencode",
            "claudeAgent",
            "acpRegistry",
            "pi",
            "unknown",
        ] {
            let result = plan_mode_support(driver, &engine, &probe, true);
            assert!(!result.supported);
            assert_eq!(
                result.reason.as_deref(),
                Some("the selected provider does not support Plan mode")
            );
        }
        assert!(!plan_mode_support("codex", &engine, &probe, false).supported);
        for status in [ServerProviderState::Error, ServerProviderState::Disabled] {
            let mut failed = probe.clone();
            failed.status = status;
            failed.message = Some("probe unavailable".into());
            let support = plan_mode_support("codex", &engine, &failed, true);
            assert!(!support.supported);
            assert_eq!(support.reason.as_deref(), Some("probe unavailable"));
        }
        let checking = status_only(ServerProviderState::Warning, CHECKING);
        assert!(!plan_mode_support("codex", &engine, &checking, true).supported);
    }

    fn entry(id: &str, driver: &str, agent: Option<&str>, models: &[&str]) -> ServerProviderEntry {
        let models: Vec<serde_json::Value> = models
            .iter()
            .map(|m| serde_json::json!({ "slug": m, "name": m, "isCustom": false, "isDefault": false, "capabilities": null }))
            .collect();
        ServerProviderEntry {
            show_interaction_mode_toggle: false,
            workspace_snapshots: None,
            catalog_digest: None,
            plan_mode: goat2_contracts::ProviderPlanMode {
                supported: false,
                reason: Some("the selected provider does not support Plan mode".into()),
            },
            instance_id: id.into(),
            driver: driver.into(),
            display_name: None,
            enabled: true,
            acp_agent_id: agent.map(Into::into),
            setup: None,
            capabilities: crate::engine::codex::codex_capabilities(),
            probe: serde_json::from_value(serde_json::json!({
                "installed": true, "version": "1.0.0", "status": "ready",
                "auth": { "status": "authenticated", "type": "chatgpt" },
                "models": models, "checkedAt": "2026-11-29T00:00:00Z"
            }))
            .unwrap(),
            auth_flow: None,
            install: None,
            usage: None,
            config: Vec::new(),
            environment: Vec::new(),
            code_mode: None,
            code_mode_note: None,
        }
    }

    /// G9c review r2 P2: two ACP registry agents share the acpRegistry driver but are different
    /// providers; a model only agent B lists is refused on agent A, and the reverse.
    #[test]
    fn registry_agents_are_providers_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let providers = Providers::open(dir.path(), BTreeMap::new());
        providers.list.send_replace(Some(vec![
            entry("agent-a", ACP_REGISTRY, Some("a"), &["a-model"]),
            entry("agent-b", ACP_REGISTRY, Some("b"), &["b-model"]),
            entry("agent-a-2", ACP_REGISTRY, Some("a"), &["a-plus"]),
        ]));
        assert_eq!(
            providers.model_elsewhere("agent-a", "b-model").as_deref(),
            Some("agent-b")
        );
        assert_eq!(
            providers.model_elsewhere("agent-b", "a-model").as_deref(),
            Some("agent-a")
        );
        // Another instance of the same agent lists it: its own model.
        assert_eq!(providers.model_elsewhere("agent-a", "a-plus"), None);
        assert_eq!(providers.model_elsewhere("agent-a", "custom"), None);
    }

    /// G9c review r3 P2: a failed own probe can still carry fallback entries (Fx "Default"):
    /// unknown, nothing refused. Another provider's custom entry is no proof it owns the id.
    #[test]
    fn failed_own_probes_and_custom_entries_refuse_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let providers = Providers::open(dir.path(), BTreeMap::new());
        let mut failed = entry("fx", "fx", None, &["Default"]);
        failed.probe.status = ServerProviderState::Error;
        let mut claude = entry(
            "claudeAgent",
            "claudeAgent",
            None,
            &["claude-sonnet-5-5", "typed-id"],
        );
        claude.probe.models[1].is_custom = true;
        providers.list.send_replace(Some(vec![
            failed,
            entry("codex", "codex", None, &["gpt-6.1-terra"]),
            claude,
        ]));
        assert_eq!(providers.model_elsewhere("fx", "claude-sonnet-5-5"), None);
        assert_eq!(providers.model_elsewhere("codex", "typed-id"), None);
        assert_eq!(
            providers
                .model_elsewhere("codex", "claude-sonnet-5-5")
                .as_deref(),
            Some("claudeAgent")
        );
    }
}

#[cfg(test)]
mod deadline_tests {
    /// Final review of c36434a8a6, finding 5: the ACP registry's discovery and sign-out end on
    /// their own (with v1's messages, sign_in.rs) before the host gives up on the call.
    #[test]
    fn registry_sign_in_steps_end_before_the_host_deadlines() {
        use goat2_engine_acp::sign_in::{DISCOVERY_TIMEOUT, SIGN_OUT_TIMEOUT};
        let ends_first = [
            (DISCOVERY_TIMEOUT, super::PROBE_DEADLINE),
            (DISCOVERY_TIMEOUT, super::DRIVER_CALL_DEADLINE),
            (SIGN_OUT_TIMEOUT, super::DRIVER_CALL_DEADLINE),
        ];
        for (step, host) in ends_first {
            assert!(step < host, "{step:?} must end before {host:?}");
        }
    }
}

#[cfg(test)]
mod usage_tests {
    use std::sync::Arc;

    use crate::api::WsHost;
    use std::time::{Duration, Instant};

    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use goat2_contracts::ids::ProviderInstanceId;
    use goat2_contracts::{ProviderAuthPhase, ProviderAuthState, ProviderUsageSnapshot};

    fn snapshot(at: &str) -> ProviderUsageSnapshot {
        serde_json::from_value(serde_json::json!({
            "providerInstanceId": "codex",
            "accountId": "acct-secret",
            "checkedAt": at,
            "windows": [],
        }))
        .unwrap()
    }

    /// C5-17: only the producing session's end marks usage stale, the wire carries the status,
    /// and a driver-sent stale reaches the wire as absent.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn usage_is_stale_only_after_its_own_session_ended() {
        use goat2_contracts::ProviderUsageStatus;
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let codex = ProviderInstanceId::new("codex".to_owned());
        let wire_status = |host: &Host| {
            let list = serde_json::to_value(host.current_providers().unwrap()).unwrap();
            list.as_array()
                .unwrap()
                .iter()
                .find(|e| e["instanceId"] == "codex")
                .unwrap()["usage"]
                .get("status")
                .cloned()
        };
        let one = super::UsageProducer::new("thread_a".into(), 1);
        let mut driver_stale = snapshot("2026-11-30T00:00:01Z");
        driver_stale.status = Some(ProviderUsageStatus::Stale);
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            one.clone(),
            driver_stale,
        );
        assert_eq!(
            wire_status(&host),
            None,
            "a driver-sent stale is absent on the wire"
        );
        // Another session (or this thread's next process) ending changes nothing.
        providers.usage_session_ended(&host, &super::UsageProducer::new("thread_a".into(), 2));
        providers.usage_session_ended(&host, &super::UsageProducer::new("thread_b".into(), 1));
        assert_eq!(wire_status(&host), None);
        providers.usage_session_ended(&host, &one);
        assert_eq!(wire_status(&host), Some(serde_json::json!("stale")));
        // A newer report from another session replaces it.
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_b".into(), 1),
            snapshot("2026-11-30T00:00:02Z"),
        );
        assert_eq!(wire_status(&host), None);
        let wire = serde_json::to_string(&host.current_providers().unwrap()).unwrap();
        assert!(!wire.contains("acct-secret"), "no account id on the wire");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn usage_status_detail_propagates_redacts_truncates_and_clears_on_stale() {
        use goat2_contracts::{MAX_USAGE_STATUS_DETAIL_CHARS, ProviderUsageStatus};
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let codex = ProviderInstanceId::new("codex".to_owned());
        let wire_usage = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .usage
                .unwrap()
        };

        // 1. status_detail propagates to ServerProviderEntry.usage.status_detail.
        let producer = super::UsageProducer::new("thread_detail".into(), 1);
        let mut unavailable = snapshot("2026-11-30T00:00:01Z");
        unavailable.status = Some(ProviderUsageStatus::Unavailable);
        unavailable.status_detail = Some("agy 1.5.19 < 1.5.20 — run agy update".into());
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            producer.clone(),
            unavailable,
        );
        let u1 = wire_usage(&host);
        assert_eq!(u1.status, Some(ProviderUsageStatus::Unavailable));
        assert_eq!(
            u1.status_detail.as_deref(),
            Some("agy 1.5.19 < 1.5.20 — run agy update")
        );

        // 2. usage_session_ended clears status_detail when transitioning to Stale.
        providers.usage_session_ended(&host, &producer);
        let u2 = wire_usage(&host);
        assert_eq!(u2.status, Some(ProviderUsageStatus::Stale));
        assert_eq!(u2.status_detail, None);

        // 3. Secrets are redacted and >256-char details are truncated via record_probe_usage.
        //    Clear the stale snapshot first: an unavailable probe never replaces an existing
        //    non-unavailable snapshot (transient-unavailable guard).
        providers.clear_probe_usage(&host, "codex", providers.usage_epoch("codex"));
        let mut leaky = snapshot("2026-11-30T00:00:02Z");
        leaky.status = Some(ProviderUsageStatus::Unavailable);
        leaky.status_detail = Some(format!(
            "auth failed\nwith Bearer sk-secret-token-12345678901234567890 and {}",
            "x".repeat(300)
        ));
        providers.record_probe_usage(&host, providers.usage_epoch("codex"), leaky);
        let u3 = wire_usage(&host);
        let detail = u3
            .status_detail
            .as_deref()
            .expect("redacted status_detail present");
        assert!(
            !detail.contains("sk-secret-token-12345678901234567890"),
            "secret must be redacted: {detail}"
        );
        assert!(
            detail.chars().count() <= MAX_USAGE_STATUS_DETAIL_CHARS,
            "detail must be bounded to <= 256 chars, got {}",
            detail.chars().count()
        );
        assert!(detail.ends_with('…'));
        assert!(!detail.contains('\n'));

        // 4. Driver-sent Stale strips status_detail too.
        let mut driver_stale = snapshot("2026-11-30T00:00:03Z");
        driver_stale.status = Some(ProviderUsageStatus::Stale);
        driver_stale.status_detail = Some("stale detail should be dropped".into());
        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_detail".into(), 2),
            driver_stale,
        );
        let u4 = wire_usage(&host);
        assert_eq!(u4.status, None);
        assert_eq!(u4.status_detail, None);
    }

    /// The providers list carries the instance's latest rate limits without the account id, and
    /// drops them when the account may have changed: a sign-in environment write or removal, a
    /// finished sign-in, a sign-out (lane E read of 9514279a23d, P2).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn usage_shows_on_the_list_and_goes_when_the_account_may_change() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let codex = ProviderInstanceId::new("codex".to_owned());
        let shown = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .usage
        };
        assert_eq!(shown(&host), None, "absent until an engine reports");

        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:01Z"),
        );
        let usage = shown(&host).expect("on the list");
        assert_eq!(usage.checked_at, "2026-11-30T00:00:01Z");
        let wire = serde_json::to_string(&host.current_providers().unwrap()).unwrap();
        assert!(!wire.contains("acct-secret"), "no account id on the wire");

        providers
            .store_sign_in_environment(
                &host,
                "codex",
                [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())].into(),
            )
            .unwrap();
        assert_eq!(shown(&host), None, "a sign-in environment write");

        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:02Z"),
        );
        assert!(shown(&host).is_some());
        providers
            .forget_sign_in_environment(&host, "codex")
            .unwrap();
        assert_eq!(shown(&host), None, "a sign-in environment removal");

        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:03Z"),
        );
        assert!(shown(&host).is_some());
        let signed_in: ProviderAuthState = serde_json::from_value(serde_json::json!({
            "instanceId": "codex",
            "phase": "succeeded",
            "flowId": null,
            "authorizationUrl": null,
            "expiresAt": null,
            "message": null,
        }))
        .unwrap();
        assert_eq!(signed_in.phase, ProviderAuthPhase::Succeeded);
        providers.record_auth(&host, "codex", signed_in).unwrap();
        assert_eq!(shown(&host), None, "a finished sign-in");

        providers.record_usage(
            &host,
            Some(&codex),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:04Z"),
        );
        assert!(shown(&host).is_some());
        // Sign-out: the row is cleared and published before the agent answers, and stays
        // cleared when the agent's own sign-out fails.
        let hold = fake.hold_logout();
        let logging_out = {
            let host = host.clone();
            tokio::spawn(async move { host.inner.providers.auth_logout(&host, "codex").await })
        };
        let start = Instant::now();
        while fake.logouts() == 0 {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "logout never reached the agent"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(shown(&host), None, "cleared before the agent answers");
        hold.release();
        assert!(
            logging_out.await.unwrap().is_err(),
            "the agent's failure is the answer"
        );
        assert_eq!(shown(&host), None, "still cleared after a failed sign-out");
    }

    /// A session started before the account could change keeps reporting the old account's
    /// limits: those are dropped; a session started after is taken (review r1 P2).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_older_than_the_account_change_is_ignored() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let codex = ProviderInstanceId::new("codex".to_owned());
        let shown = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .usage
        };
        for change in [
            "environment",
            "sign-in",
            "sign-out",
            "sign-in environment removed",
            "home",
        ] {
            // A session started just before this change (each change judged on its own).
            let old_session = providers.usage_epoch("codex");
            match change {
                "environment" => providers
                    .store_sign_in_environment(
                        &host,
                        "codex",
                        [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())].into(),
                    )
                    .unwrap(),
                "sign-in" => {
                    let done: ProviderAuthState = serde_json::from_value(serde_json::json!({
                        "instanceId": "codex", "phase": "succeeded", "flowId": null,
                        "authorizationUrl": null, "expiresAt": null, "message": null,
                    }))
                    .unwrap();
                    providers.record_auth(&host, "codex", done).unwrap();
                }
                "sign-out" => {
                    let _ = providers.auth_logout(&host, "codex").await;
                }
                "sign-in environment removed" => {
                    providers
                        .forget_sign_in_environment(&host, "codex")
                        .unwrap();
                }
                _ => {
                    // A home folder change through the settings writer (set_instance).
                    let home = path.join("another-codex-home");
                    std::fs::create_dir_all(&home).unwrap();
                    let current = providers
                        .state
                        .lock()
                        .unwrap()
                        .instances
                        .iter()
                        .find(|i| i.instance_id == "codex")
                        .cloned()
                        .unwrap();
                    let patch = goat2_contracts::ProviderConfigPatch(
                        [(
                            super::settings::HOME_PATH.to_owned(),
                            Some(home.to_string_lossy().into_owned()),
                        )]
                        .into(),
                    );
                    providers.set_instance(&host, current, &patch, &[]).unwrap();
                }
            }
            providers.record_usage(
                &host,
                Some(&codex),
                old_session,
                super::UsageProducer::new("thread_t".into(), 1),
                snapshot("2026-11-30T00:00:09Z"),
            );
            assert_eq!(
                shown(&host),
                None,
                "{change}: a session from before it is ignored"
            );
        }
        let new_session = providers.usage_epoch("codex");
        providers.record_usage(
            &host,
            Some(&codex),
            new_session,
            super::UsageProducer::new("thread_t".into(), 1),
            snapshot("2026-11-30T00:00:10Z"),
        );
        assert_eq!(
            shown(&host).map(|u| u.checked_at),
            Some("2026-11-30T00:00:10Z".to_owned()),
            "a session started after it is taken"
        );
    }
}

#[cfg(test)]
mod acp_local_and_antigravity_settings_tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use goat2_contracts::ProviderConfigPatch;

    use super::{ACP_REGISTRY, ProviderInstance, ProviderRefusal, settings};
    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::acp::{ANTIGRAVITY, RegistrySource};
    use crate::engine::fake::{FakeEngine, FakeScript};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn set_instance_wires_local_acp_presets_custom_local_and_antigravity_auth_modes() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert(
            "codex".into(),
            Arc::new(FakeEngine::new(FakeScript::default())),
        );
        factories.insert(
            ANTIGRAVITY.into(),
            Arc::new(crate::engine::acp::antigravity_factory(
                &path,
                Some(std::path::Path::new("/goat2-no/agy")),
            )),
        );
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_acp_registry(RegistrySource::new(&path).unwrap());
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;

        // 1. Registry source without acpAgentId is still rejected.
        let err = providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "reg-missing".into(),
                    driver: ACP_REGISTRY.into(),
                    acp_agent_id: None,
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &[],
            )
            .unwrap_err();
        assert!(matches!(err, ProviderRefusal::Invalid(_)), "{err:?}");

        // 2. Custom local ACP command without acpAgentId succeeds.
        let local_patch = ProviderConfigPatch(
            [
                (settings::SOURCE.to_owned(), Some("local".to_owned())),
                (
                    settings::COMMAND_PATH.to_owned(),
                    Some("/goat2-no/custom-acp".to_owned()),
                ),
                (
                    settings::COMMAND_ARGS.to_owned(),
                    Some(r#"["acp","--stdio"]"#.to_owned()),
                ),
            ]
            .into(),
        );
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "my-local-acp".into(),
                    driver: ACP_REGISTRY.into(),
                    acp_agent_id: None,
                    enabled: true,
                    ..Default::default()
                },
                &local_patch,
                &[],
            )
            .unwrap();
        assert!(providers.instance("my-local-acp").is_some());

        // 3. Built-in local preset ("omp" / "minimax-code") succeeds without needing source patch.
        for (id, preset) in [("omp-inst", "omp"), ("mcode-inst", "minimax-code")] {
            providers
                .set_instance(
                    &host,
                    ProviderInstance {
                        instance_id: id.into(),
                        driver: ACP_REGISTRY.into(),
                        acp_agent_id: Some(preset.into()),
                        enabled: true,
                        ..Default::default()
                    },
                    &ProviderConfigPatch::default(),
                    &[],
                )
                .unwrap();
        }

        // 4. Antigravity auth settings update without exposing secret apiKey values on the wire.
        let agy_patch = ProviderConfigPatch(
            [
                (
                    settings::AUTH_METHOD.to_owned(),
                    Some("gemini-api-key".to_owned()),
                ),
                (
                    settings::API_KEY.to_owned(),
                    Some("AIza-never-on-wire-999".to_owned()),
                ),
            ]
            .into(),
        );
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: ANTIGRAVITY.into(),
                    driver: ANTIGRAVITY.into(),
                    enabled: true,
                    ..Default::default()
                },
                &agy_patch,
                &[],
            )
            .unwrap();
        let entry = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|e| e.instance_id.as_str() == ANTIGRAVITY)
            .unwrap();
        assert!(entry.config.contains(&settings::AUTH_METHOD.to_owned()));
        assert!(entry.config.contains(&settings::API_KEY.to_owned()));
        let wire_json = serde_json::to_string(&entry).unwrap();
        assert!(
            !wire_json.contains("AIza-never-on-wire-999"),
            "apiKey leaked onto providers wire: {wire_json}"
        );
    }

    #[tokio::test]
    async fn delete_instance_removes_extra_and_refuses_default_or_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions::new(path.clone(), 1, "secret".into(), "/".into());
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert(
            "codex".into(),
            Arc::new(FakeEngine::new(FakeScript::default())),
        );
        factories.insert(
            "grok".into(),
            Arc::new(crate::engine::acp::grok_factory(
                &path,
                Some(std::path::Path::new("/goat2-no/grok")),
            )),
        );
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;

        // 1. Refuses deleting built-in default instances.
        let err = providers.delete_instance(&host, "codex").unwrap_err();
        assert!(matches!(err, ProviderRefusal::Invalid(_)), "{err:?}");

        // 2. Refuses deleting unknown instances.
        let err = providers.delete_instance(&host, "codex-99").unwrap_err();
        assert!(matches!(err, ProviderRefusal::NotFound(_)), "{err:?}");

        // 3. Adds an extra Codex account with an env secret and private home, then deletes it cleanly.
        let env_patch = vec![goat2_contracts::ProviderEnvironmentPatch {
            name: "OPENAI_ORG_ID".into(),
            value: Some("org-secret-123".into()),
            sensitive: Some(true),
        }];
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "codex-2".into(),
                    driver: "codex".into(),
                    display_name: Some("Work".into()),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &env_patch,
            )
            .unwrap();
        let home_dir = dir.path().join("provider-homes").join("codex-2");
        std::fs::create_dir_all(&home_dir).unwrap();
        std::fs::write(home_dir.join("auth.json"), "{}").unwrap();

        providers.delete_instance(&host, "codex-2").unwrap();
        assert!(providers.instance("codex-2").is_none());
        assert!(!home_dir.exists(), "private home dir should be removed");
        assert!(
            !host
                .current_providers()
                .unwrap_or_default()
                .iter()
                .any(|e| e.instance_id.as_str() == "codex-2")
        );

        // 4. Deleting an extra Grok instance also cleans up its per-instance stored API key file.
        let grok_auth =
            goat2_engine_acp::agents::grok_auth::GrokAuth::new(dir.path().join("providers/grok"));
        grok_auth.save_key("grok-2", "xai-extra-key").unwrap();
        assert!(grok_auth.has_key("grok-2"));
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "grok-2".into(),
                    driver: "grok".into(),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &[],
            )
            .unwrap();
        providers.delete_instance(&host, "grok-2").unwrap();
        assert!(!grok_auth.has_key("grok-2"));
        assert!(providers.instance("grok-2").is_none());

        // 5. P1-5: Probe generation stays monotonic across delete + re-add.
        let gen_after_delete = providers
            .state
            .lock()
            .unwrap()
            .gens
            .get("codex-2")
            .copied()
            .unwrap_or(0);
        assert!(
            gen_after_delete > 0,
            "gens must stay monotonic after delete, got {gen_after_delete}"
        );
    }

    #[tokio::test]
    async fn delete_antigravity_clears_in_memory_account_cache_and_runtime_temp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions::new(path.clone(), 1, "secret".into(), "/".into());
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let agy_factory = crate::engine::acp::antigravity_factory(
            &path,
            Some(std::path::Path::new("/goat2-no/agy")),
        );
        let accounts = agy_factory
            .flavor()
            .antigravity_accounts()
            .expect("antigravity accounts");
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert(ANTIGRAVITY.into(), Arc::new(agy_factory));
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;

        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "antigravity-2".into(),
                    driver: ANTIGRAVITY.into(),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &[],
            )
            .unwrap();
        let home_dir = path.join("provider-homes").join("antigravity-2");
        let dirs = goat2_engine_acp::agents::antigravity_auth::instance_directories(
            &path,
            "antigravity-2",
        );
        std::fs::create_dir_all(&dirs.runtime_temp).unwrap();
        accounts.session_started_with_logout(
            &home_dir,
            &goat2_engine_acp::wire::SessionSetup::default(),
            false,
            Some("1.6.0"),
            true,
        );
        assert!(accounts.observed(&home_dir).is_some());

        providers.delete_instance(&host, "antigravity-2").unwrap();
        assert_eq!(
            accounts.observed(&home_dir),
            None,
            "in-memory AntigravityAccounts cache must be cleared on delete"
        );
        assert!(
            !dirs.runtime_temp.exists(),
            "runtime_temp dir must be removed on delete"
        );
    }

    #[tokio::test]
    async fn record_probe_usage_enforces_epoch_and_active_instance_and_minimax_flag_visibility() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions::new(path.clone(), 1, "secret".into(), "/".into());
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert(
            "codex".into(),
            Arc::new(FakeEngine::new(FakeScript::default())),
        );
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_acp_registry(RegistrySource::new(&path).unwrap());
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;

        // Add MiniMax preset with explicit readMiniMaxCodeQuota="true".
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "mcode-1".into(),
                    driver: ACP_REGISTRY.into(),
                    acp_agent_id: Some("minimax-code".into()),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch(
                    [
                        (settings::SOURCE.to_owned(), Some("local".to_owned())),
                        (
                            settings::READ_MINIMAX_CODE_QUOTA.to_owned(),
                            Some("true".to_owned()),
                        ),
                    ]
                    .into(),
                ),
                &[],
            )
            .unwrap();
        let has_flag = |h: &Host| {
            h.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "mcode-1")
                .map(|e| {
                    e.config
                        .contains(&settings::READ_MINIMAX_CODE_QUOTA.to_owned())
                })
                .unwrap_or(false)
        };
        assert!(has_flag(&host), "true should expose readMiniMaxCodeQuota");

        // P1-4: Stale epoch is rejected; current epoch succeeds.
        let snap = |at: &str| goat2_contracts::ProviderUsageSnapshot {
            provider_instance_id: "mcode-1".into(),
            account_id: None,
            checked_at: at.into(),
            windows: vec![],
            status: None,
            status_detail: None,
        };
        let ep = providers.usage_epoch("mcode-1");
        providers.record_probe_usage(&host, ep.wrapping_add(99), snap("2026-11-30T00:00:01Z"));
        assert!(providers.latest_usage("mcode-1").is_none());
        providers.record_probe_usage(&host, ep, snap("2026-11-30T00:00:02Z"));
        assert_eq!(
            providers.latest_usage("mcode-1").unwrap().checked_at,
            "2026-11-30T00:00:02Z"
        );

        // P1-3: Setting readMiniMaxCodeQuota="false" hides the flag on the wire and bumps epoch.
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "mcode-1".into(),
                    driver: ACP_REGISTRY.into(),
                    acp_agent_id: Some("minimax-code".into()),
                    enabled: true,
                    ..Default::default()
                },
                &ProviderConfigPatch(
                    [(
                        settings::READ_MINIMAX_CODE_QUOTA.to_owned(),
                        Some("false".to_owned()),
                    )]
                    .into(),
                ),
                &[],
            )
            .unwrap();
        assert!(
            !has_flag(&host),
            "false must NOT expose readMiniMaxCodeQuota on the wire"
        );
        // Old epoch captured before settings update is rejected.
        providers.record_probe_usage(&host, ep, snap("2026-11-30T00:00:03Z"));
        assert!(providers.latest_usage("mcode-1").is_none());

        // Deleted instance rejects probe usage even if an epoch matches.
        let ep_before_delete = providers.usage_epoch("mcode-1");
        providers.delete_instance(&host, "mcode-1").unwrap();
        providers.record_probe_usage(&host, ep_before_delete, snap("2026-11-30T00:00:04Z"));
        assert!(providers.latest_usage("mcode-1").is_none());
    }
}

#[cfg(test)]
mod probe_full_usage_tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use async_trait::async_trait;
    use goat2_contracts::{
        ProviderCapabilities, ProviderInstanceId, ProviderProbeResult, ProviderUsageSnapshot,
        ProviderUsageWindow, UsageWindowKind,
    };
    use tokio::sync::Notify;

    use super::*;
    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::{EngineHandle, ProbeOutcome, ProbeUsageUpdate, SessionSpec};

    struct ScriptedUsageFactory {
        next_usage: Mutex<ProbeUsageUpdate>,
        hold: Mutex<Option<(Arc<Notify>, Arc<Notify>)>>,
    }

    impl ScriptedUsageFactory {
        fn new(initial: ProbeUsageUpdate) -> Self {
            Self {
                next_usage: Mutex::new(initial),
                hold: Mutex::new(None),
            }
        }

        fn set_usage(&self, update: ProbeUsageUpdate) {
            *self.next_usage.lock().unwrap() = update;
        }

        fn arm_hold(&self) -> (Arc<Notify>, Arc<Notify>) {
            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            *self.hold.lock().unwrap() = Some((Arc::clone(&entered), Arc::clone(&release)));
            (entered, release)
        }
    }

    #[async_trait]
    impl EngineFactory for ScriptedUsageFactory {
        async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
            Err(EngineError::Unavailable("test".into()))
        }

        fn capabilities(&self) -> ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }

        async fn probe_instance_full(
            &self,
            _target: &ProviderTarget,
            _options: &ProbeOptions,
        ) -> Result<ProbeOutcome, EngineError> {
            let gate = self.hold.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                entered.notify_one();
                release.notified().await;
            }
            let usage = self.next_usage.lock().unwrap().clone();
            let probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
                "installed": true,
                "version": "1.0.0",
                "status": "ready",
                "auth": { "status": "authenticated" },
                "models": [],
                "checkedAt": "2026-11-30T00:00:00Z"
            }))
            .unwrap();
            Ok(ProbeOutcome { probe, usage })
        }
    }

    fn usage_snap(at: &str, percent: f64) -> ProviderUsageSnapshot {
        ProviderUsageSnapshot {
            // Intentionally wrong id to prove probe_targets normalizes it to instance_id.
            provider_instance_id: ProviderInstanceId::new("wrong-id"),
            account_id: Some("secret-account-id".into()),
            checked_at: at.into(),
            windows: vec![ProviderUsageWindow {
                id: "five_hour".into(),
                kind: UsageWindowKind::Session,
                label: "Session".into(),
                model_ids: None,
                used_percent: percent,
                resets_at: None,
                window_duration_mins: Some(300),
                exhausted: None,
                observed_at: None,
            }],
            status: None,
            status_detail: None,
        }
    }

    /// A headless host (no UI ever subscribes) still answers agent and CLI provider reads:
    /// providers_ready starts the initial probes itself and waits for the first list. Before
    /// this, provider.list answered "Provider catalog is not available yet" forever there.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn providers_ready_starts_initial_probes_on_a_headless_host() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(ScriptedUsageFactory::new(ProbeUsageUpdate::Unchanged));
        let host = Host::open(opts, Arc::new(store), factory, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            host.current_providers().is_none(),
            "nothing subscribed, so no probe ran yet"
        );
        let list = host
            .providers_ready(Duration::from_secs(10))
            .await
            .expect("first list within the wait");
        assert!(list.iter().any(|e| e.instance_id.as_str() == "codex"));
        // A second caller gets the published list at once.
        assert!(host.providers_ready(Duration::ZERO).await.is_some());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_instance_full_applies_snapshot_unchanged_clear_and_epoch_guard() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let factory = Arc::new(ScriptedUsageFactory::new(ProbeUsageUpdate::Snapshot(
            usage_snap("2026-11-30T01:00:00Z", 42.0),
        )));
        let host = Host::open(opts, Arc::new(store), factory.clone(), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let providers = &host.inner.providers;
        let wire_usage = |host: &Host| {
            host.current_providers()
                .unwrap()
                .into_iter()
                .find(|e| e.instance_id.as_str() == "codex")
                .unwrap()
                .usage
        };

        // 1. Snapshot records usage, normalizes provider_instance_id, and strips account_id on wire.
        let u1 = wire_usage(&host).expect("initial probe usage recorded");
        assert_eq!(u1.provider_instance_id.as_str(), "codex");
        assert_eq!(u1.checked_at, "2026-11-30T01:00:00Z");
        assert_eq!(u1.windows[0].used_percent, 42.0);
        let raw_wire = serde_json::to_string(&host.current_providers().unwrap()).unwrap();
        assert!(!raw_wire.contains("secret-account-id"));

        // 2. Unchanged preserves existing usage.
        factory.set_usage(ProbeUsageUpdate::Unchanged);
        providers.refresh(&host, Some("codex")).await.unwrap();
        let u2 = wire_usage(&host).expect("unchanged preserves usage");
        assert_eq!(u2.checked_at, "2026-11-30T01:00:00Z");

        // 2b. Transient Unavailable probe does NOT wipe previously good usage (P1-1).
        factory.set_usage(ProbeUsageUpdate::Snapshot(ProviderUsageSnapshot {
            provider_instance_id: ProviderInstanceId::new("codex"),
            account_id: None,
            checked_at: "2026-11-30T01:05:00Z".into(),
            windows: Vec::new(),
            status: Some(goat2_contracts::ProviderUsageStatus::Unavailable),
            status_detail: None,
        }));
        providers.refresh(&host, Some("codex")).await.unwrap();
        let u2b = wire_usage(&host).expect("unavailable probe must keep existing good usage");
        assert_eq!(u2b.checked_at, "2026-11-30T01:00:00Z");
        assert_eq!(u2b.status, None);
        assert_eq!(u2b.windows[0].used_percent, 42.0);

        // 2c. Older probe checked_at does NOT overwrite fresher live usage, while newer does (P1-1).
        let codex_id = ProviderInstanceId::new("codex");
        providers.record_usage(
            &host,
            Some(&codex_id),
            providers.usage_epoch("codex"),
            super::UsageProducer::new("thread_live".into(), 1),
            ProviderUsageSnapshot {
                provider_instance_id: codex_id.clone(),
                account_id: None,
                checked_at: "2026-11-30T01:30:00Z".into(),
                windows: usage_snap("2026-11-30T01:30:00Z", 67.0).windows,
                status: None,
                status_detail: None,
            },
        );
        factory.set_usage(ProbeUsageUpdate::Snapshot(usage_snap(
            "2026-11-30T01:20:00Z",
            11.0,
        )));
        providers.refresh(&host, Some("codex")).await.unwrap();
        let u2c = wire_usage(&host).expect("older probe must keep fresher live usage");
        assert_eq!(u2c.checked_at, "2026-11-30T01:30:00Z");
        assert_eq!(u2c.windows[0].used_percent, 67.0);

        factory.set_usage(ProbeUsageUpdate::Snapshot(usage_snap(
            "2026-11-30T01:45:00Z",
            71.0,
        )));
        providers.refresh(&host, Some("codex")).await.unwrap();
        let u2d = wire_usage(&host).expect("newer probe replaces older usage");
        assert_eq!(u2d.checked_at, "2026-11-30T01:45:00Z");
        assert_eq!(u2d.windows[0].used_percent, 71.0);

        // 3. Clear removes existing usage.
        factory.set_usage(ProbeUsageUpdate::Clear);
        providers.refresh(&host, Some("codex")).await.unwrap();
        assert!(wire_usage(&host).is_none(), "clear drops recorded usage");

        // 4. Stale probe started before a settings/auth change has its Snapshot rejected by epoch.
        factory.set_usage(ProbeUsageUpdate::Snapshot(usage_snap(
            "2026-11-30T02:00:00Z",
            99.0,
        )));
        let (entered, release) = factory.arm_hold();
        let stale_host = host.clone();
        let stale_task = tokio::spawn(async move {
            stale_host
                .inner
                .providers
                .refresh(&stale_host, Some("codex"))
                .await
                .unwrap();
        });
        entered.notified().await;
        // Mutate instance sign-in env while probe is in flight (bumps usage_epoch + gens).
        providers
            .store_sign_in_environment(
                &host,
                "codex",
                [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())].into(),
            )
            .unwrap();
        release.notify_one();
        stale_task.await.unwrap();
        assert!(
            wire_usage(&host).is_none(),
            "stale probe snapshot after settings change must be rejected"
        );
    }

    #[test]
    fn target_of_injects_claude_auto_compact_window_env() {
        let dir = tempfile::tempdir().unwrap();
        let providers = Providers::open(dir.path(), BTreeMap::new());
        let instance = ProviderInstance {
            instance_id: "claudeAgent".into(),
            driver: "claudeAgent".into(),
            enabled: true,
            config: BTreeMap::from([(settings::AUTO_COMPACT_WINDOW.into(), "350000".into())]),
            ..Default::default()
        };
        let target = providers.target_of(&instance).unwrap();
        let launch = target
            .launch
            .expect("launch spec created for autoCompactWindow");
        assert_eq!(
            launch
                .env
                .get("CLAUDE_CODE_AUTO_COMPACT_WINDOW")
                .map(String::as_str),
            Some("350000")
        );

        // Non-claudeAgent driver does not receive CLAUDE_CODE_AUTO_COMPACT_WINDOW.
        let codex = ProviderInstance {
            instance_id: "codex".into(),
            driver: "codex".into(),
            enabled: true,
            config: BTreeMap::from([(settings::AUTO_COMPACT_WINDOW.into(), "350000".into())]),
            ..Default::default()
        };
        let codex_target = providers.target_of(&codex).unwrap();
        assert!(
            codex_target
                .launch
                .as_ref()
                .and_then(|l| l.env.get("CLAUDE_CODE_AUTO_COMPACT_WINDOW"))
                .is_none()
        );
    }

    /// Owner decision 2026-12-01: provider.list redacts stored secrets as substrings only from
    /// MIN_SECRET_CHARS on, so a save refuses a shorter secret before anything is written.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn short_provider_secrets_are_refused_before_anything_is_written() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        ));
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert("codex".into(), fake.clone());
        factories.insert("opencode".into(), fake.clone());
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let providers = &host.inner.providers;
        let secrets_path = path.join("provider-secrets.json");
        let opencode = || ProviderInstance {
            instance_id: "oc-short".into(),
            driver: "opencode".into(),
            enabled: true,
            ..Default::default()
        };
        let password = |value: &str| {
            goat2_contracts::ProviderConfigPatch(BTreeMap::from([(
                settings::SERVER_PASSWORD.to_owned(),
                Some(value.to_owned()),
            )]))
        };
        let variable = |value: &str, sensitive: bool| goat2_contracts::ProviderEnvironmentPatch {
            name: "OPENCODE_KEY".to_owned(),
            value: Some(value.to_owned()),
            sensitive: Some(sensitive),
        };
        let refused = |err: ProviderRefusal| match err {
            ProviderRefusal::Invalid(m) => {
                assert!(
                    m.contains("shorter than 6 characters can't be saved"),
                    "{m}"
                );
                assert!(
                    !m.contains("12345") && !m.contains("abcde"),
                    "value in message: {m}"
                );
            }
            other => panic!("expected invalid: {other:?}"),
        };

        // A 5-character password (6 before the store's trim), a 5-character sensitive variable,
        // and a 5-character variable omitting `sensitive` (defaults to secret) are all refused;
        // nothing is saved.
        refused(
            providers
                .set_instance(&host, opencode(), &password(" 12345 "), &[])
                .unwrap_err(),
        );
        refused(
            providers
                .set_instance(
                    &host,
                    opencode(),
                    &Default::default(),
                    &[variable("abcde", true)],
                )
                .unwrap_err(),
        );
        refused(
            providers
                .set_instance(
                    &host,
                    opencode(),
                    &Default::default(),
                    &[goat2_contracts::ProviderEnvironmentPatch {
                        name: "OPENCODE_KEY".to_owned(),
                        value: Some("abcde".to_owned()),
                        sensitive: None,
                    }],
                )
                .unwrap_err(),
        );
        assert!(providers.instance("oc-short").is_none());
        assert!(!secrets_path.exists(), "a refused save wrote secrets");

        // Six characters save, and a short non-sensitive variable is not a secret.
        providers
            .set_instance(
                &host,
                opencode(),
                &password("123456"),
                &[variable("abcdef", true)],
            )
            .unwrap();
        providers
            .set_instance(
                &host,
                opencode(),
                &Default::default(),
                &[variable("1", false)],
            )
            .unwrap();
        let saved = std::fs::read_to_string(&secrets_path).unwrap();
        assert!(saved.contains("123456"), "6-character password not saved");

        // A sign-in value is refused the same way and leaves the stored values as they were.
        let err = providers
            .store_sign_in_environment(
                &host,
                "oc-short",
                BTreeMap::from([("SIGN_IN_KEY".into(), "abcde".into())]),
            )
            .unwrap_err();
        assert!(
            err.contains("shorter than 6 characters can't be saved"),
            "{err}"
        );
        assert_eq!(std::fs::read_to_string(&secrets_path).unwrap(), saved);
        providers
            .store_sign_in_environment(
                &host,
                "oc-short",
                BTreeMap::from([("SIGN_IN_KEY".into(), "abcdef".into())]),
            )
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn opencode_server_password_stored_in_0600_secrets_and_never_in_instances_or_env() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        ));
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({
            "installed": true, "version": "2.1.0", "status": "ready",
            "auth": { "status": "authenticated" },
            "models": [], "checkedAt": "2026-11-30T00:00:00Z"
        }))
        .unwrap()));
        let mut factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        factories.insert("codex".into(), fake.clone());
        factories.insert("opencode".into(), fake.clone());
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let _rx = host.watch_providers();
        let start = Instant::now();
        while host.current_providers().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no first list");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        const PW: &str = "opencode-secret-pw-987654321";
        let providers = &host.inner.providers;
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "opencode".into(),
                    driver: "opencode".into(),
                    enabled: true,
                    ..Default::default()
                },
                &goat2_contracts::ProviderConfigPatch(BTreeMap::from([
                    (
                        settings::SERVER_URL.to_owned(),
                        Some("https://opencode.internal:4096".to_owned()),
                    ),
                    (settings::SERVER_PASSWORD.to_owned(), Some(PW.to_owned())),
                ])),
                &[goat2_contracts::ProviderEnvironmentPatch {
                    name: "CUSTOM_VAR".to_owned(),
                    value: Some("custom-val".to_owned()),
                    sensitive: Some(true),
                }],
            )
            .unwrap();

        // 1. Plaintext password MUST NOT appear in provider-instances.json or wire frames.
        let instances_raw = std::fs::read_to_string(path.join("provider-instances.json")).unwrap();
        assert!(
            !instances_raw.contains(PW),
            "serverPassword leaked to provider-instances.json: {instances_raw}"
        );
        let secrets_path = path.join("provider-secrets.json");
        let secrets_raw = std::fs::read_to_string(&secrets_path).unwrap();
        assert!(
            secrets_raw.contains(PW),
            "serverPassword missing from secrets"
        );
        assert!(secrets_raw.contains("__config__:serverPassword"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&secrets_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "provider-secrets.json must be 0600");
        }

        let wire = host.current_providers().unwrap();
        let wire_json = serde_json::to_string(&wire).unwrap();
        assert!(
            !wire_json.contains(PW),
            "serverPassword leaked onto providers wire: {wire_json}"
        );
        assert!(
            !wire_json.contains("__config__:"),
            "internal secret prefix leaked onto providers wire: {wire_json}"
        );
        let entry = wire
            .iter()
            .find(|e| e.instance_id.as_str() == "opencode")
            .unwrap();
        assert!(entry.config.contains(&settings::SERVER_URL.to_owned()));
        assert!(entry.config.contains(&settings::SERVER_PASSWORD.to_owned()));
        assert_eq!(entry.environment, vec!["CUSTOM_VAR".to_owned()]);

        // 2. target_of populates server_url & server_password and excludes __config__: from env.
        let inst = providers.instance("opencode").unwrap();
        let target = providers.target_of(&inst).unwrap();
        assert_eq!(
            target.server_url.as_deref(),
            Some("https://opencode.internal:4096")
        );
        assert_eq!(target.server_password.as_deref(), Some(PW));
        let launch_env = &target.launch.as_ref().unwrap().env;
        assert_eq!(
            launch_env.get("CUSTOM_VAR").map(String::as_str),
            Some("custom-val")
        );
        assert!(
            launch_env
                .keys()
                .all(|k| !k.starts_with(settings::SECRET_CONFIG_PREFIX) && k != "serverPassword"),
            "secret config leaked into child env: {launch_env:?}"
        );

        // 3. Updating serverUrl alone preserves stored serverPassword.
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "opencode".into(),
                    driver: "opencode".into(),
                    enabled: true,
                    ..Default::default()
                },
                &goat2_contracts::ProviderConfigPatch(BTreeMap::from([(
                    settings::SERVER_URL.to_owned(),
                    Some("http://127.0.0.1:4097".to_owned()),
                )])),
                &[],
            )
            .unwrap();
        let inst2 = providers.instance("opencode").unwrap();
        let target2 = providers.target_of(&inst2).unwrap();
        assert_eq!(target2.server_url.as_deref(), Some("http://127.0.0.1:4097"));
        assert_eq!(target2.server_password.as_deref(), Some(PW));

        // 4. Reload from disk restores both server_url and server_password.
        let mut reload_factories: BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> =
            BTreeMap::new();
        reload_factories.insert("opencode".into(), fake.clone());
        let reloaded = Providers::open(&path, reload_factories);
        let reloaded_inst = reloaded.instance("opencode").unwrap();
        let reloaded_target = reloaded.target_of(&reloaded_inst).unwrap();
        assert_eq!(
            reloaded_target.server_url.as_deref(),
            Some("http://127.0.0.1:4097")
        );
        assert_eq!(reloaded_target.server_password.as_deref(), Some(PW));

        // 5. Clearing serverPassword removes it from secrets, wire config, and target_of.
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "opencode".into(),
                    driver: "opencode".into(),
                    enabled: true,
                    ..Default::default()
                },
                &goat2_contracts::ProviderConfigPatch(BTreeMap::from([(
                    settings::SERVER_PASSWORD.to_owned(),
                    None,
                )])),
                &[],
            )
            .unwrap();
        let secrets_after_clear = std::fs::read_to_string(&secrets_path).unwrap();
        assert!(!secrets_after_clear.contains(PW));
        assert!(!secrets_after_clear.contains("__config__:serverPassword"));
        let target3 = providers
            .target_of(&providers.instance("opencode").unwrap())
            .unwrap();
        assert_eq!(target3.server_password, None);
        assert_eq!(target3.server_url.as_deref(), Some("http://127.0.0.1:4097"));
        let entry_after = host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|e| e.instance_id.as_str() == "opencode")
            .unwrap();
        assert!(
            !entry_after
                .config
                .contains(&settings::SERVER_PASSWORD.to_owned())
        );

        // 6. User-added OpenCode instance: delete_instance cleans up its stored serverPassword.
        const PW2: &str = "opencode-extra-secret-pw-55555";
        providers
            .set_instance(
                &host,
                ProviderInstance {
                    instance_id: "opencode-2".into(),
                    driver: "opencode".into(),
                    enabled: true,
                    ..Default::default()
                },
                &goat2_contracts::ProviderConfigPatch(BTreeMap::from([
                    (
                        settings::SERVER_URL.to_owned(),
                        Some("http://127.0.0.1:4098".to_owned()),
                    ),
                    (settings::SERVER_PASSWORD.to_owned(), Some(PW2.to_owned())),
                ])),
                &[],
            )
            .unwrap();
        assert!(
            std::fs::read_to_string(&secrets_path)
                .unwrap()
                .contains(PW2)
        );
        providers.delete_instance(&host, "opencode-2").unwrap();
        assert!(
            !std::fs::read_to_string(&secrets_path)
                .unwrap()
                .contains(PW2)
        );
    }
}
