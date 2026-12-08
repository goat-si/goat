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

use crate::ProvidersHost;
use crate::engine::{EngineError, EngineFactory, ProbeOptions, ProbeUsageUpdate, ProviderTarget};

/// The latest list, `None` until every enabled instance was probed once.
pub type ProviderList = Option<Vec<ServerProviderEntry>>;

const FILE: &str = "provider-instances.json";
/// Folder under the data dir that holds each non-default instance's private home.
const HOMES: &str = "provider-homes";
/// Upper bound on one driver's probe; a slower probe is reported as timed out.
pub const PROBE_DEADLINE: Duration = Duration::from_secs(44);
/// How long an agent or CLI read waits for the first provider list on a host no UI has
/// subscribed to yet (headless servers): most probes answer within seconds.
pub const FIRST_LIST_WAIT: Duration = Duration::from_secs(30);
/// How long before a refresh's deadline it stops waiting for probes (at most a tenth of the time
/// left), for the marking, publishing and the connection's flush that follow.
const ANSWER_MARGIN: Duration = Duration::from_millis(500);
/// The message of a row whose probe is still running.
const CHECKING: &str = "Checking status…";
/// The message of a row whose check was still running when refresh_providers had to answer.
pub const CHECK_TIMED_OUT: &str = "The status check timed out.";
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
pub const MIN_SECRET_CHARS: usize = 6;

fn trim_non_empty_opt(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

/// Normalize every optional/nullable string field on a probe so blank values never reach the wire.
fn sanitize_probe(mut probe: ProviderProbeResult) -> ProviderProbeResult {
    probe.version = trim_non_empty_opt(probe.version);
    probe.installed_version = probe.installed_version.map(trim_non_empty_opt);
    probe.binary_path = trim_non_empty_opt(probe.binary_path);
    probe.message = trim_non_empty_opt(probe.message);
    probe.auth.auth_type = trim_non_empty_opt(probe.auth.auth_type);
    probe.auth.label = trim_non_empty_opt(probe.auth.label);
    probe.auth.email = trim_non_empty_opt(probe.auth.email);
    probe.auth.profile_id = trim_non_empty_opt(probe.auth.profile_id);
    probe.auth.workspace_id = trim_non_empty_opt(probe.auth.workspace_id);
    probe.auth.endpoint = trim_non_empty_opt(probe.auth.endpoint);
    for model in &mut probe.models {
        model.short_name = trim_non_empty_opt(model.short_name.take());
        model.sub_provider = trim_non_empty_opt(model.sub_provider.take());
        if let Some(aliases) = model.aliases.take() {
            let cleaned: Vec<String> = aliases
                .into_iter()
                .filter_map(|alias| trim_non_empty_opt(Some(alias)))
                .collect();
            model.aliases = (!cleaned.is_empty()).then_some(cleaned);
        }
        if let Some(caps) = model.capabilities.as_mut()
            && let Some(descriptors) = caps.option_descriptors.as_mut()
        {
            for descriptor in descriptors {
                match descriptor {
                    goat2_contracts::ProviderOptionDescriptor::Select {
                        description,
                        options,
                        current_value,
                        prompt_injected_values,
                        ..
                    } => {
                        *description = trim_non_empty_opt(description.take());
                        *current_value = trim_non_empty_opt(current_value.take());
                        for choice in options {
                            choice.description = trim_non_empty_opt(choice.description.take());
                        }
                        if let Some(values) = prompt_injected_values.take() {
                            let cleaned: Vec<String> = values
                                .into_iter()
                                .filter_map(|value| trim_non_empty_opt(Some(value)))
                                .collect();
                            *prompt_injected_values = (!cleaned.is_empty()).then_some(cleaned);
                        }
                    }
                    goat2_contracts::ProviderOptionDescriptor::Boolean { description, .. } => {
                        *description = trim_non_empty_opt(description.take());
                    }
                }
            }
        }
    }
    if let Some(commands) = probe.slash_commands.as_mut() {
        for command in commands {
            command.description = trim_non_empty_opt(command.description.take());
            if let Some(input) = command.input.as_mut() {
                match trim_non_empty_opt(Some(std::mem::take(&mut input.hint))) {
                    Some(hint) => input.hint = hint,
                    None => command.input = None,
                }
            }
        }
    }
    if let Some(skills) = probe.skills.as_mut() {
        for skill in skills {
            skill.description = trim_non_empty_opt(skill.description.take());
            skill.scope = trim_non_empty_opt(skill.scope.take());
            skill.display_name = trim_non_empty_opt(skill.display_name.take());
            skill.short_description = trim_non_empty_opt(skill.short_description.take());
        }
    }
    probe
}

/// The refusal for a non-empty secret shorter than [MIN_SECRET_CHARS]. Names only, never values.
fn short_secret(name: &str, value: &str) -> Option<String> {
    let count = value.chars().count();
    (count > 0 && count < MIN_SECRET_CHARS).then(|| {
        format!("{name}: API keys shorter than {MIN_SECRET_CHARS} characters can't be saved")
    })
}

pub mod install_recipes;
pub mod routes;
pub mod settings;
mod usage_account;
pub mod usage_ledger;
pub mod workspace;
use workspace::{WorkspaceInventory, merge_workspace};

use crate::skills::provider::merge_provider_skills;

/// v1 `ProviderDriverKind` of registry agents: an instance names its agent with `acpAgentId`.
#[doc(hidden)]
pub const ACP_REGISTRY: &str = "acpRegistry";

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
    /// Who decides `enabled` (#4258). `Some(true)`: GOAT does, for a built-in default slot the
    /// person never set: it stays on exactly while the provider is installed on this machine, so
    /// a new machine never lists missing providers as broken. `Some(false)`: the person set it.
    /// `None`: any write through this module (saved as `Some(false)`), or a file written before
    /// this field, which [Providers::open] reads once ([untouched_default]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_enabled: Option<bool>,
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
            .field("auto_enabled", &self.auto_enabled)
            .finish()
    }
}

impl ProviderInstance {
    /// The built-in slot of `driver` (instance id = driver) as GOAT seeds it: on, and GOAT's to
    /// decide until the person sets it (#4258).
    pub fn default_slot(driver: &str) -> Self {
        Self {
            instance_id: driver.to_owned(),
            driver: driver.to_owned(),
            enabled: true,
            auto_enabled: Some(true),
            ..Default::default()
        }
    }

    /// Whether GOAT decides this instance's `enabled` (see [ProviderInstance::auto_enabled]).
    pub fn auto(&self) -> bool {
        self.auto_enabled == Some(true)
    }
}

/// A default slot exactly as GOAT seeded it before `auto_enabled` existed: on, with nothing the
/// person set (name, settings, variables, sign-in values). A slot the person switched off, named
/// or configured is theirs.
fn untouched_default(instance: &ProviderInstance) -> bool {
    instance.instance_id == instance.driver
        && instance.enabled
        && instance.acp_agent_id.is_none()
        && instance.display_name.is_none()
        && instance.config.is_empty()
        && instance.secret_config.is_empty()
        && instance.environment.is_empty()
        && instance.sign_in_environment.is_empty()
}

/// The instances as saved: one whose `auto_enabled` is unset was written by a person's command,
/// so the file says so (a later start must not read it as an untouched legacy slot).
fn for_file(instances: &[ProviderInstance]) -> Vec<ProviderInstance> {
    instances
        .iter()
        .cloned()
        .map(|mut instance| {
            instance.auto_enabled.get_or_insert(false);
            instance
        })
        .collect()
}

/// What a check says about a GOAT-decided slot's install state: `Some(false)` when the
/// provider is known missing, `Some(true)` when known present, `None` when the check could
/// not tell: a [status_only] row (a timeout, a failure before the provider was found, a driver
/// that cannot report) says `installed: true` without knowing, and keeps the slot as it is.
fn install_known(probe: &ProviderProbeResult) -> Option<bool> {
    let status_only = probe.version.is_none()
        && probe.cli.is_none()
        && probe.binary_path.is_none()
        && probe.models.is_empty()
        && matches!(
            probe.status,
            ServerProviderState::Error | ServerProviderState::Warning
        );
    if !probe.installed || probe.cli == Some(goat2_contracts::ServerProviderCli::Missing) {
        Some(false)
    } else if status_only {
        None
    } else {
        Some(true)
    }
}

/// The row of a GOAT-decided slot switched off because the provider is not installed here:
/// off (`disabled`), and known missing (`installed: false`, `cli: missing`), unlike the
/// placeholder of a slot the person switched off, whose install state is unknown.
fn not_installed_row(mut probe: ProviderProbeResult) -> ProviderProbeResult {
    probe.status = ServerProviderState::Disabled;
    probe.installed = false;
    probe.cli = Some(goat2_contracts::ServerProviderCli::Missing);
    probe.version = None;
    probe.installed_version = None;
    probe.binary_path = None;
    probe.models.clear();
    probe.auth = unknown_auth();
    if probe.message.as_deref().is_none_or(str::is_empty) {
        probe.message = Some(NOT_INSTALLED.to_owned());
    }
    probe
}

/// The message of a [not_installed_row] whose check gave none.
const NOT_INSTALLED: &str = "Not installed on this machine.";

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

#[doc(hidden)]
pub struct State {
    #[doc(hidden)]
    pub instances: Vec<ProviderInstance>,
    #[doc(hidden)]
    pub probes: HashMap<String, ProviderProbeResult>,
    workspaces: HashMap<String, Vec<WorkspaceInventory>>,
    workspace_generations: HashMap<(String, String), u64>,
    workspace_epochs: HashMap<String, u64>,
    probe_catalog_epochs: HashMap<String, u64>,
    /// Per (instance, cwd), the catalog a live session reported last (tests read it).
    #[doc(hidden)]
    pub live_catalogs: HashMap<(String, String), LiveCatalog>,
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
    /// Per instance, what each live session routed away from the provider's own service reported
    /// instead of account limits ([Providers::record_routed_usage]), oldest first. While one is
    /// held, the newest is what the instance shows: the account limits other sessions report do
    /// not gate that session (OpenCodex, owner report 2026-12-08).
    routed_usage: HashMap<String, Vec<(UsageProducer, goat2_contracts::ProviderUsageSnapshot)>>,
    /// Per instance, bumped whenever its rate limits are dropped (settings write, finished
    /// sign-in, sign-out): a session started before reports for the old account and is ignored.
    /// Conservative on purpose: any settings write counts, also one that keeps the account
    /// (launch arguments, say), so the row shows no limits until a session started after it
    /// reports.
    usage_epochs: HashMap<String, u64>,
    /// Per instance, the account scope its limits are keyed with for the current usage epoch
    /// (lane goat2_p6_fleet_usage): the signed-in email and the workspace id of the first probe
    /// that named that email, kept until the account may change ([forget_usage]) or a probe names
    /// another email, so a later probe that omits or adds the workspace never re-keys the row.
    usage_scopes: HashMap<String, usage_account::Scope>,
    /// Per-instance generation, bumped by a settings change and by the start of each refresh: a
    /// probe result is applied only if its instance's generation did not move meanwhile.
    #[doc(hidden)]
    pub gens: HashMap<String, u64>,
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
    /// Per instance, the host's machine-wide skill scan, kept apart from the driver's own list so
    /// a cwd snapshot inheriting the machine list never revives an older scan.
    host_skills: HashMap<String, Vec<goat2_contracts::ServerProviderSkill>>,
}

#[derive(Clone)]
pub struct LiveCatalog {
    producer: UsageProducer,
    session_id: String,
    checked_at: String,
    commands: Vec<goat2_contracts::ServerProviderSlashCommand>,
    skills: Vec<goat2_contracts::ServerProviderSkill>,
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
    #[doc(hidden)]
    pub state: Mutex<State>,
    /// Serializes the settings writers (instances and secrets files). The only lock held across
    /// their saves (fsync): the state mutex is held only to read and to apply, so probes,
    /// publishing and refreshes never wait for the disk.
    writer: Mutex<()>,
    list: watch::Sender<ProviderList>,
    /// Set by the first subscription, which starts the initial probes.
    initial_probe: std::sync::atomic::AtomicBool,
    /// Route health of the instances whose driver names a model route ([routes]).
    routes: Mutex<routes::RouteTable>,
    /// The route table's version, for host status subscribers ([Providers::watch_routes]).
    routes_version: watch::Sender<u64>,
    /// Installs this host runs with a vendor's installer for drivers that do not install
    /// themselves ([install_recipes]).
    recipe_installs: Arc<install_recipes::RecipeInstalls>,
    /// Recipes are used only when the host enabled them (real engines; never with stand-ins).
    install_recipes_enabled: std::sync::atomic::AtomicBool,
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
        // A default slot saved before `auto_enabled` existed and still exactly as GOAT seeded it
        // was never set by the person: GOAT decides it from now on (#4258).
        for instance in &mut instances {
            if instance.auto_enabled.is_none()
                && factories.contains_key(&instance.driver)
                && untouched_default(instance)
            {
                instance.auto_enabled = Some(true);
            }
        }
        // A built-in slot the file does not list yet: GOAT decides whether it is on (on until the
        // first check says the provider is not installed here).
        for driver in factories.keys() {
            if !instances.iter().any(|i| &i.instance_id == driver) {
                instances.push(ProviderInstance::default_slot(driver));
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
            } else if instance.driver == crate::engine::acp::GROK {
                crate::engine::acp::update_grok_config(
                    data_dir,
                    &instance.instance_id,
                    &instance.config,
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
                probe_catalog_epochs: HashMap::new(),
                live_catalogs: HashMap::new(),
                workspace_sequence: 0,
                auth: HashMap::new(),
                installs: HashMap::new(),
                usage: HashMap::new(),
                usage_seq: 0,
                routed_usage: HashMap::new(),
                usage_epochs: HashMap::new(),
                usage_scopes: HashMap::new(),
                gens: HashMap::new(),
                row_gens: HashMap::new(),
                ready: false,
                secrets,
                settings_version: 0,
                host_skills: HashMap::new(),
            }),
            writer: Mutex::new(()),
            list: watch::channel(None).0,
            initial_probe: std::sync::atomic::AtomicBool::new(false),
            routes: Mutex::new(routes::RouteTable::default()),
            routes_version: watch::channel(0).0,
            recipe_installs: Arc::default(),
            install_recipes_enabled: std::sync::atomic::AtomicBool::new(false),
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
        host: &dyn ProvidersHost,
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
        host: &dyn ProvidersHost,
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

    /// Let drivers that do not install themselves install with their vendor's installer
    /// ([install_recipes]). The production host calls this; hosts with stand-in engines do not.
    pub fn enable_install_recipes(&self) {
        self.install_recipes_enabled
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The install recipe this instance uses, when its driver does not install itself.
    fn install_recipe(
        &self,
        instance: &ProviderInstance,
        factory: &dyn EngineFactory,
    ) -> Option<&'static install_recipes::Recipe> {
        if !self
            .install_recipes_enabled
            .load(std::sync::atomic::Ordering::SeqCst)
            || instance.driver == ACP_REGISTRY
            || factory.setup().can_install
        {
            return None;
        }
        install_recipes::recipe_for(&instance.driver)
    }

    /// The instance's setup flags: a registry agent's per instance, else its driver's.
    fn setup_of(
        &self,
        instance: &ProviderInstance,
        factory: &dyn EngineFactory,
    ) -> goat2_contracts::ProviderSetup {
        match (instance.driver == ACP_REGISTRY, self.registry.get()) {
            (true, Some(registry)) => registry.setup_for_instance(instance),
            _ => {
                let mut setup = factory.setup();
                // A driver that does not install itself installs with its vendor's installer.
                setup.can_install |= self.install_recipe(instance, factory).is_some();
                setup
            }
        }
    }

    /// True exactly once: the caller starts the initial probes.
    pub fn claim_initial_probe(&self) -> bool {
        !self
            .initial_probe
            .swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// Driver kinds this host can add, including the ACP registry when installed.
    pub fn addable_drivers(&self) -> Vec<String> {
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
    pub fn redaction_values(&self) -> Vec<String> {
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
    pub async fn refresh(
        &self,
        host: &dyn ProvidersHost,
        only: Option<&str>,
    ) -> Result<(), ProviderRefusal> {
        let targets = self.begin_refresh(only)?;
        self.probe_targets(host, targets, None, ProbeOptions::default())
            .await;
        Ok(())
    }

    /// Refresh one cwd without holding the command lock across the driver probe.
    pub async fn refresh_workspace_for_command(
        &self,
        host: &dyn ProvidersHost,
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
        let host_for_task = host.clone_host();
        let (reply, mut answer) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let result = async move {
                let host = host_for_task;
                let result =
                    tokio::time::timeout(PROBE_DEADLINE, factory.probe_workspace(&target, &cwd))
                        .await;
                let cwd_skills = host.host_skills(&instance.driver, Some(&cwd)).await;
                let providers = host.providers();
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
                    // No discovery of its own: the host's skills, the machine's commands.
                    Ok(Err(EngineError::Unsupported(_))) => {
                        goat2_engine_api::WorkspaceProbeResult {
                            slash_commands: None,
                            slash_commands_pending: false,
                            skills: None,
                            checked_at: crate::util::now_rfc3339(),
                        }
                    }
                    Ok(Err(_)) | Err(_) => {
                        return Err(ProviderRefusal::Internal(
                            "Provider workspace discovery failed.".into(),
                        ));
                    }
                };
                let Some(machine) = state.probes.get(&instance.instance_id).cloned() else {
                    return Ok(());
                };
                let inventories = state
                    .workspaces
                    .entry(instance.instance_id.clone())
                    .or_default();
                let previous = inventories
                    .iter()
                    .position(|item| item.snapshot.cwd == cwd)
                    .map(|index| inventories.remove(index));
                let mut inventory = merge_workspace(cwd, result, previous, &machine);
                inventory.host_skills = cwd_skills;
                inventories.push(inventory);
                let evicted = (inventories.len() > 16).then(|| inventories.remove(0).snapshot.cwd);
                if let Some(evicted) = evicted {
                    state.live_catalogs.remove(&(instance.instance_id, evicted));
                }
                providers.publish_locked(&*host, &state);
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
        host: &dyn ProvidersHost,
        targets: Vec<(ProviderInstance, u64)>,
        pending: Option<Arc<Mutex<std::collections::HashSet<String>>>>,
        options: ProbeOptions,
    ) {
        let pending = &pending;
        let options = &options;
        // A GOAT-decided slot switched on or off by its check: saved once all checks are in.
        let decided = &std::sync::atomic::AtomicBool::new(false);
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
                // `route`: the model route the probe read (None: turned off, not probed or no
                // route), recorded only when this probe's result is applied below.
                // A GOAT-decided slot is checked even while off: its check decides it (#4258).
                let (mut probe, usage_update, target, machine_skills, route) =
                    if !i.enabled && !i.auto() {
                        (
                            status_only(ServerProviderState::Disabled, "Turned off in settings."),
                            ProbeUsageUpdate::Unchanged,
                            None,
                            Vec::new(),
                            None,
                        )
                    } else {
                        match self.target_of(i) {
                            Ok(target) => {
                                // First, so an ACP waiting_row lands as its sign-in is published.
                                let skills = host.host_skills(&i.driver, None).await;
                                let (probe, usage_update) = probe(factory, &target, options).await;
                                let route = factory.model_route(&target);
                                (probe, usage_update, Some(target), skills, route)
                            }
                            Err(why) => (
                                status_only(ServerProviderState::Error, &why),
                                ProbeUsageUpdate::Unchanged,
                                None,
                                Vec::new(),
                                None,
                            ),
                        }
                    };
                // A turned-off registry instance keeps no sign-in (v1 driverSnapshots.ts:71-78).
                let turned_off = !i.enabled && i.driver == ACP_REGISTRY;
                // The result is written and published as soon as it is in; sign-in methods
                // come after (a slow methods call must not keep a finished check hidden: item 3
                // review r5 P2).
                let (applied, renewed_epoch) = {
                    let mut state = self.state.lock().expect("providers");
                    if let Some(pending) = pending {
                        pending.lock().expect("pending").remove(&id);
                    }
                    // A settings change or a newer refresh since this probe started wins, except
                    // over a row that holds no result yet (the timed-out marker, or the
                    // "Checking status…" row of an instance just turned on) and that no newer
                    // result has replaced: an older refresh's result still lands when the newer
                    // probe is slower (item 3 review r4 P2). Without it, provider.set_default on
                    // a turned-off provider dropped its own refresh's models whenever the
                    // background probe of the re-enable took the newer generation, and answered
                    // "no discovered models". A settings change moves row_gens past every probe
                    // started before it, so such a probe still never lands.
                    let row_gen = state.row_gens.get(&id).copied().unwrap_or(0);
                    let marker = state.probes.get(&id).is_some_and(holds_no_result);
                    let applied = state.gens.get(&id) == Some(&generation)
                        || (marker && row_gen < generation);
                    let mut renewed_epoch = None;
                    if applied {
                        // A GOAT-decided slot follows its check: off while the provider is not
                        // installed here, on once it is (#4258). A person's choice is never moved.
                        let st = &mut *state;
                        if let Some(slot) = st
                            .instances
                            .iter_mut()
                            .find(|s| s.instance_id == id && s.auto())
                        {
                            match install_known(&probe) {
                                Some(installed) => {
                                    if slot.enabled != installed {
                                        slot.enabled = installed;
                                        decided.store(true, std::sync::atomic::Ordering::SeqCst);
                                    }
                                    if !installed {
                                        probe = not_installed_row(probe);
                                    }
                                }
                                // Switched off as not installed, and this check could not
                                // tell: the slot keeps its not-installed row (rebuilt after a
                                // restart, when no row is held yet).
                                None if !slot.enabled => {
                                    probe = match st.probes.get(&id) {
                                        Some(previous)
                                            if install_known(previous) == Some(false) =>
                                        {
                                            previous.clone()
                                        }
                                        _ => not_installed_row(ProviderProbeResult {
                                            message: None,
                                            ..probe
                                        }),
                                    };
                                }
                                None => {}
                            }
                        }
                        let epoch = state.workspace_epochs.get(&id).copied().unwrap_or(0);
                        if i.enabled
                            && state.probe_catalog_epochs.get(&id) == Some(&epoch)
                            && let Some(previous) = state.probes.get(&id)
                        {
                            retain_missing_inventory(&mut probe, previous);
                        }
                        if probe.slash_commands.is_some() || probe.skills.is_some() {
                            state.probe_catalog_epochs.insert(id.clone(), epoch);
                        }
                        let probe = sanitize_probe(probe);
                        if usage_account::note_scope(&mut state.usage_scopes, &id, &probe) {
                            // Signed in as someone else outside GOAT (a CLI sign-in): the limits
                            // held are the previous account's, and so are a running session's
                            // reports. A new epoch drops them; this probe read the new login, so
                            // its own reading lands in the new epoch (when no other change raced).
                            let before = state.usage_epochs.get(&id).copied().unwrap_or(0);
                            forget_usage(&mut state, &id);
                            let _ = usage_account::note_scope(&mut state.usage_scopes, &id, &probe);
                            if before == usage_epoch {
                                renewed_epoch = state.usage_epochs.get(&id).copied();
                            }
                        }
                        state.probes.insert(id.clone(), probe);
                        state.host_skills.insert(id.clone(), machine_skills);
                        state.row_gens.insert(id.clone(), generation);
                        if turned_off {
                            self.forget_registry_sign_in(&mut state, i);
                        }
                    }
                    self.update_ready(&mut state);
                    (applied, renewed_epoch)
                };
                let usage_epoch = renewed_epoch.unwrap_or(usage_epoch);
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
                    // The route this probe read, only with its result (a stale probe whose
                    // result did not land must not move the route either); checked in the
                    // background (2 s at most), so it never holds the published result back.
                    if self.set_route(&id, route.as_deref()) {
                        let checker = host.clone_host();
                        let instance = id.clone();
                        let task = tokio::spawn(async move {
                            checker.providers().check_route(&instance).await;
                        });
                        host.track(&task);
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
        if decided.load(std::sync::atomic::Ordering::SeqCst) {
            self.save_decided();
        }
    }

    /// Save what the checks decided for GOAT-decided slots, so the next start begins from it.
    /// Through the writer like every settings write; a failed save only means the next start
    /// decides again. Never creates the file: a host whose list is only GOAT's defaults has no
    /// file, so the GOAT 2 (Dev) import (`import_if_absent`, under the same writer) still offers
    /// the person's own settings; such a host decides again at each start.
    fn save_decided(&self) {
        let _writer = self.writer.lock().expect("provider settings writer");
        if std::fs::symlink_metadata(&self.path).is_err() {
            return;
        }
        let instances = self.state.lock().expect("providers").instances.clone();
        if let Err(err) = save(&self.path, &instances) {
            tracing::warn!(%err, "provider defaults decided by their checks not saved");
        }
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
        host: &dyn ProvidersHost,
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
        let probing = host.clone_host();
        let still = pending.clone();
        let task = tokio::spawn(async move {
            probing
                .providers()
                .probe_targets(&*probing, targets, Some(still), options)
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
                    let mut marker = status_only(ServerProviderState::Warning, CHECK_TIMED_OUT);
                    let epoch = state.workspace_epochs.get(id).copied().unwrap_or(0);
                    if state.probe_catalog_epochs.get(id) == Some(&epoch)
                        && let Some(previous) = state.probes.get(id)
                    {
                        retain_missing_inventory(&mut marker, previous);
                    }
                    state.probes.insert(id.clone(), marker);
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
    #[doc(hidden)]
    pub fn try_state(&self) -> Option<std::sync::MutexGuard<'_, State>> {
        match self.state.try_lock() {
            Ok(state) => Some(state),
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(std::sync::TryLockError::Poisoned(e)) => panic!("providers: {e}"),
        }
    }

    /// `provider_auth_start`: a running flow of the instance is returned as is (v1).
    pub async fn auth_start(
        &self,
        host: &dyn ProvidersHost,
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
        let watching = host.clone_host();
        let id = instance_id.to_owned();
        let flow = state.flow_id.clone();
        let task = tokio::spawn(async move { watch_auth(watching, id, flow, rx).await });
        host.track(&task);
        Ok(state)
    }

    pub async fn auth_cancel(
        &self,
        host: &dyn ProvidersHost,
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
        host: &dyn ProvidersHost,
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
    fn reprobe_after_sign_in(&self, host: &dyn ProvidersHost, instance_id: &str) {
        let probing = host.clone_host();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing.providers().refresh(&*probing, Some(&id)).await;
        });
        host.track(&task);
    }

    pub fn can_logout_instance(&self, instance_id: &str) -> bool {
        let Ok((instance, _)) = self.lookup(instance_id) else {
            return false;
        };
        let probe_can_logout = self
            .state
            .lock()
            .expect("providers")
            .probes
            .get(instance_id)
            .and_then(|p| p.auth.can_logout);
        if probe_can_logout == Some(true) {
            return true;
        }
        probe_can_logout != Some(false) && instance.driver == "antigravity"
    }

    pub async fn auth_logout(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<ProviderAuthState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Internal)?;
        // The signed-out account's rate limits are not this instance's any more (lane E read
        // of 9514279a23d, P2); dropped also if the agent's own sign-out fails.
        invalidate_probes(&mut self.state.lock().expect("providers"), instance_id);
        self.publish(host);
        let result = bounded(factory.auth_logout(&target)).await;
        // Re-probed in a task, also when the agent's own sign-out failed (the driver may have
        // forgotten the sign-in anyway): this answers a command and must not wait on a probe.
        let probing = host.clone_host();
        let id = instance_id.to_owned();
        let task = tokio::spawn(async move {
            let _ = probing.providers().refresh(&*probing, Some(&id)).await;
        });
        host.track(&task);
        let state = clean_auth(instance_id, result?);
        self.record_auth(host, instance_id, state.clone())?;
        Ok(state)
    }

    /// `provider_install_start` (per driver): a running install of the driver is returned.
    pub async fn install_start(
        &self,
        host: &dyn ProvidersHost,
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
        let state = match self.install_recipe(&instance, factory.as_ref()) {
            Some(recipe) => {
                // A repair goes into the npm install the check found, when it is provably one.
                let found = (self.state.lock().expect("providers").probes)
                    .get(instance_id)
                    .filter(|p| install_known(p) == Some(true))
                    .and_then(|p| p.binary_path.clone());
                self.recipe_installs
                    .start(
                        recipe,
                        std::path::PathBuf::from("/bin/sh"),
                        vec!["-c".into(), install_recipes::script(recipe)],
                        install_recipes::repair_prefix(recipe, found.as_deref()),
                        tx,
                        install_recipes::INSTALL_TIMEOUT,
                    )
                    .map_err(ProviderRefusal::Internal)?
            }
            None => bounded(factory.install_start(None, tx)).await?,
        };
        self.record_install(host, &instance.driver, state.clone())?;
        let watching = host.clone_host();
        let driver = instance.driver.clone();
        let operation = state.operation_id.clone();
        let task =
            tokio::spawn(async move { watch_install(watching, driver, operation, rx).await });
        host.track(&task);
        Ok(state)
    }

    pub async fn install_cancel(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        operation_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        if self.recipe_installs.cancel(operation_id) {
            // The install's own task reports Cancelled once its process group is gone.
            let current = self
                .state
                .lock()
                .expect("providers")
                .installs
                .get(&instance.driver)
                .cloned();
            if let Some(current) =
                current.filter(|c| c.operation_id.as_deref() == Some(operation_id))
            {
                return Ok(current);
            }
        }
        // A cancel after the end (a late click, a Pen 2 retry) answers how it ended.
        if let Some(done) = self
            .recipe_installs
            .finished(operation_id)
            .filter(|done| done.driver == instance.driver)
        {
            return Ok(done);
        }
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
    #[doc(hidden)]
    pub fn record_auth(
        &self,
        host: &dyn ProvidersHost,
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
        host: &dyn ProvidersHost,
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
        host: &dyn ProvidersHost,
        driver: &str,
        state: ProviderInstallState,
    ) -> Result<(), ProviderRefusal> {
        self.record_install_if(host, driver, state, |_| true)
            .map(|_| ())
    }

    /// [Self::record_install] when `keep` accepts the current state, under one lock.
    fn record_install_if(
        &self,
        host: &dyn ProvidersHost,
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
        host: &dyn ProvidersHost,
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
            } else if next.driver == crate::engine::acp::GROK {
                crate::engine::acp::update_grok_config(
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

    /// Atomically patches `enabled` and/or `codeMode` on an ALREADY-EXISTING provider instance
    /// under `self.writer`. Never recreates a deleted instance (`ProviderRefusal::NotFound`), and
    /// preserves the target host's latest `driver`, `acp_agent_id`, `display_name`, secrets, and
    /// unrelated config keys across concurrent person edits.
    pub fn patch_existing_instance(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        enabled: Option<bool>,
        code_mode: Option<goat2_contracts::ProviderCodeMode>,
    ) -> Result<(bool, goat2_contracts::ProviderCodeMode), ProviderRefusal> {
        if enabled.is_none() && code_mode.is_none() {
            return Err(ProviderRefusal::Invalid(
                "at least one of enabled or codeMode must be provided".into(),
            ));
        }
        let mut config_patch = goat2_contracts::ProviderConfigPatch::default();
        if let Some(mode) = code_mode {
            let val = match mode {
                goat2_contracts::ProviderCodeMode::Auto => "auto",
                goat2_contracts::ProviderCodeMode::Off => "off",
            };
            config_patch
                .0
                .insert(settings::CODE_MODE.to_owned(), Some(val.to_owned()));
        }
        let _writer = self.writer.lock().expect("provider settings writer");
        let (next, instances, secrets, full_config, version, effective_code_mode) = {
            let state = self.state.lock().expect("providers");
            let mut instances = state.instances.clone();
            let Some(existing_idx) = instances.iter().position(|i| i.instance_id == instance_id)
            else {
                return Err(ProviderRefusal::NotFound(format!(
                    "No provider instance named '{instance_id}'."
                )));
            };
            let mut next = instances[existing_idx].clone();
            if let Some(next_enabled) = enabled {
                next.enabled = next_enabled;
                // The person set it: GOAT no longer decides this slot (#4258).
                next.auto_enabled = Some(false);
            }
            let existing_secrets = state.secrets.get(&next.instance_id);
            let current_full_config = merged_config(&next, existing_secrets);
            let full_config = if code_mode.is_some() {
                let updated = settings::apply_config(
                    &next.driver,
                    next.instance_id == next.driver,
                    &current_full_config,
                    &config_patch,
                )
                .map_err(ProviderRefusal::Invalid)?;
                let mut non_secret_config = BTreeMap::new();
                for (k, v) in &updated {
                    if !settings::is_secret_config_key(&next.driver, k) {
                        non_secret_config.insert(k.clone(), v.clone());
                    }
                }
                next.config = non_secret_config;
                updated
            } else {
                current_full_config
            };
            let effective_code_mode = settings::code_mode_of(&next.config);
            instances[existing_idx] = next.clone();
            (
                next,
                instances,
                state.secrets.clone(),
                full_config,
                state.settings_version,
                effective_code_mode,
            )
        };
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
            } else if next.driver == crate::engine::acp::GROK {
                crate::engine::acp::update_grok_config(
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
            } else if state
                .probes
                .get(&next.instance_id)
                .is_none_or(|p| p.status == ServerProviderState::Disabled)
            {
                state.probes.insert(
                    next.instance_id.clone(),
                    status_only(ServerProviderState::Warning, CHECKING),
                );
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
        Ok((next.enabled, effective_code_mode))
    }

    /// Import sanitized `ProviderInstance` entries into `<dataDir>/provider-instances.json` only
    /// when no `provider-instances.json` file exists yet on disk (never overwriting an existing
    /// file, never importing secrets or provider login homes).
    ///
    /// Returns `Ok(Some(imported_count))` if written and published, or `Ok(None)` if
    /// `provider-instances.json` already existed.
    pub fn import_if_absent(
        &self,
        host: &dyn ProvidersHost,
        imported: Vec<ProviderInstance>,
    ) -> Result<Option<u32>, ProviderRefusal> {
        let _writer = self.writer.lock().expect("provider settings writer");
        if std::fs::symlink_metadata(&self.path).is_ok() {
            return Ok(None);
        }
        let imported_count = u32::try_from(imported.len()).unwrap_or(u32::MAX);
        let mut next_instances = imported;
        // Keep a default instance for every built-in factory not explicitly listed in Dev.
        for driver in self.factories.keys() {
            if !next_instances.iter().any(|i| &i.instance_id == driver) {
                next_instances.push(ProviderInstance::default_slot(driver));
            }
        }
        let (secrets, version) = {
            let state = self.state.lock().expect("providers");
            (state.secrets.clone(), state.settings_version)
        };
        let wrote = settings::save_private_if_absent(&self.path, &for_file(&next_instances))
            .map_err(|e| ProviderRefusal::Internal(format!("provider instances not saved: {e}")))?;
        if !wrote {
            return Ok(None);
        }
        let refresh_targets = {
            let mut state = self.state.lock().expect("providers");
            self.apply_settings(&mut state, version, next_instances.clone(), secrets);
            for instance in &next_instances {
                invalidate_probes(&mut state, &instance.instance_id);
                if instance.driver == ACP_REGISTRY
                    && let Some(registry) = self.registry.get()
                {
                    registry.sync_instance(instance);
                }
                if instance.driver == crate::engine::acp::ANTIGRAVITY {
                    crate::engine::acp::update_antigravity_auth(
                        &self.data_dir,
                        &instance.instance_id,
                        &instance.config,
                    );
                } else if instance.driver == crate::engine::acp::GROK {
                    crate::engine::acp::update_grok_config(
                        &self.data_dir,
                        &instance.instance_id,
                        &instance.config,
                    );
                }
                if !instance.enabled {
                    state.probes.insert(
                        instance.instance_id.clone(),
                        status_only(ServerProviderState::Disabled, "Turned off in settings."),
                    );
                    if instance.driver == ACP_REGISTRY {
                        self.forget_registry_sign_in(&mut state, instance);
                    }
                } else {
                    state.probes.insert(
                        instance.instance_id.clone(),
                        status_only(ServerProviderState::Warning, CHECKING),
                    );
                }
            }
            if self.initial_probe.load(std::sync::atomic::Ordering::SeqCst) {
                self.begin_refresh_locked(&mut state, None).ok()
            } else {
                None
            }
        };
        self.publish(host);
        if let Some(targets) = refresh_targets
            && !targets.is_empty()
        {
            let host_clone = host.clone_host();
            tokio::spawn(async move {
                host_clone
                    .providers()
                    .probe_targets(&*host_clone, targets, None, ProbeOptions::default())
                    .await;
            });
        }
        Ok(Some(imported_count))
    }

    /// Delete a user-added provider instance (extra account or ACP agent), its stored config and
    /// environment secrets, and its GOAT-owned per-instance credential/home files. Refuses
    /// deleting built-in default instances (where `driver != "acpRegistry"` and
    /// `instance_id == driver`).
    pub fn delete_instance(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<(), ProviderRefusal> {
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
            crate::engine::acp::remove_grok_config(&self.data_dir, instance_id);
            let grok_auth =
                goat2_engine_acp::agents::grok_auth::GrokAuth::with_data_dir(&self.data_dir);
            let _ = grok_auth.remove_key(instance_id);
            let _ = grok_auth.slots().clear_slot(
                goat2_engine_acp::agents::grok_slots::GrokAuthSlot::Unified,
                instance_id,
            );
            let _ = grok_auth.slots().clear_slot(
                goat2_engine_acp::agents::grok_slots::GrokAuthSlot::LegacySub,
                instance_id,
            );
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
    pub fn publish(&self, host: &dyn ProvidersHost) {
        let state = self.state.lock().expect("providers");
        self.publish_locked(host, &state);
    }

    /// [Providers::publish] with the state the caller already holds.
    #[doc(hidden)]
    pub fn publish_locked(&self, host: &dyn ProvidersHost, state: &State) {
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
        host: &dyn ProvidersHost,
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
        host: &dyn ProvidersHost,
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

    /// A session routed away from the provider's own service
    /// ([goat2_engine_api::EngineEvent::ProviderUsageRouted]): its reading is what the instance
    /// shows while the session lives, over account limits other sessions report, since those do
    /// not gate it. Mixed routing (one project through OpenCodex, another on OpenAI): the account
    /// limits show again once no routed session of the instance lives. Same instance and epoch
    /// checks as [Self::record_usage].
    pub fn record_routed_usage(
        &self,
        host: &dyn ProvidersHost,
        session_instance: Option<&goat2_contracts::ids::ProviderInstanceId>,
        session_epoch: u64,
        producer: UsageProducer,
        mut usage: goat2_contracts::ProviderUsageSnapshot,
    ) {
        usage.status_detail = sanitize_usage_status_detail(usage.status_detail);
        usage.account_id = None;
        usage.windows.clear();
        usage.status = Some(goat2_contracts::ProviderUsageStatus::Unavailable);
        if session_instance != Some(&usage.provider_instance_id) {
            tracing::debug!(
                "routed usage for another provider instance than the session's dropped"
            );
            return;
        }
        {
            let mut state = self.state.lock().expect("providers");
            let current = state
                .usage_epochs
                .get(usage.provider_instance_id.as_str())
                .copied()
                .unwrap_or(0);
            if session_epoch != current {
                tracing::debug!(
                    "routed usage from a session older than the instance's account dropped"
                );
                return;
            }
            let held = state
                .routed_usage
                .entry(usage.provider_instance_id.to_string())
                .or_default();
            held.retain(|(by, _)| by != &producer);
            held.push((producer, usage));
        }
        self.publish(host);
    }

    /// Clear usage recorded for `instance_id` (for example when a MiniMax Code probe reports
    /// `QuotaReading::SignedOut`), honoring the pre-probe `epoch` and active instance check.
    pub fn clear_probe_usage(&self, host: &dyn ProvidersHost, instance_id: &str, epoch: u64) {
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
    pub fn usage_session_ended(&self, host: &dyn ProvidersHost, producer: &UsageProducer) {
        let changed = {
            let mut state = self.state.lock().expect("providers");
            let mut changed = false;
            for held in state.routed_usage.values_mut() {
                let before = held.len();
                held.retain(|(by, _)| by != producer);
                changed |= held.len() != before;
            }
            state.routed_usage.retain(|_, held| !held.is_empty());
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

    pub fn workspace_epoch(&self, instance_id: &str) -> u64 {
        self.state
            .lock()
            .expect("providers")
            .workspace_epochs
            .get(instance_id)
            .copied()
            .unwrap_or(0)
    }

    /// Records the catalog a live session reported for its host-resolved cwd (see
    /// docs/part2/provider-wire.md): dropped when the settings epoch moved or an older process
    /// or another session of the same thread wrote last.
    #[allow(clippy::too_many_arguments)]
    pub fn record_live_catalog(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        cwd: &str,
        epoch: u64,
        producer: UsageProducer,
        session_id: String,
        commands: Vec<goat2_contracts::ServerProviderSlashCommand>,
        skills: Vec<goat2_contracts::ServerProviderSkill>,
    ) {
        let mut state = self.state.lock().expect("providers");
        if state
            .workspace_epochs
            .get(instance_id)
            .copied()
            .unwrap_or(0)
            != epoch
            || !state
                .instances
                .iter()
                .any(|instance| instance.instance_id == instance_id && self.listed(instance))
        {
            return;
        }
        if cwd.is_empty() {
            return;
        }
        let key = (instance_id.to_owned(), cwd.to_owned());
        if state.live_catalogs.get(&key).is_some_and(|previous| {
            previous.producer.thread == producer.thread
                && (previous.producer.process_generation > producer.process_generation
                    || (previous.producer.process_generation == producer.process_generation
                        && previous.session_id != session_id))
        }) {
            return;
        }
        let checked_at = goat2_engine_api::now_rfc3339();
        state.live_catalogs.insert(
            key,
            LiveCatalog {
                producer,
                session_id,
                checked_at: checked_at.clone(),
                commands: commands.clone(),
                skills: skills.clone(),
            },
        );
        // A cwd no workspace probe has scanned yet gets the host's machine-wide skills.
        let machine_host_skills = state
            .host_skills
            .get(instance_id)
            .cloned()
            .unwrap_or_default();
        let inventories = state.workspaces.entry(instance_id.to_owned()).or_default();
        if let Some(index) = inventories.iter().position(|item| item.snapshot.cwd == cwd) {
            let mut item = inventories.remove(index);
            item.snapshot.checked_at = checked_at.clone();
            inventories.push(item);
        } else {
            inventories.push(WorkspaceInventory {
                snapshot: goat2_contracts::ServerProviderWorkspaceSnapshot {
                    cwd: cwd.to_owned(),
                    checked_at,
                    slash_commands: commands,
                    skills,
                    slash_commands_pending: None,
                },
                commands_inherited: false,
                skills_inherited: false,
                host_skills: machine_host_skills,
            });
        }
        let evicted = if inventories.len() > 16 {
            Some(inventories.remove(0).snapshot.cwd)
        } else {
            None
        };
        if let Some(evicted) = evicted {
            state
                .live_catalogs
                .remove(&(instance_id.to_owned(), evicted));
        }
        self.publish_locked(host, &state);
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
        host: &dyn ProvidersHost,
        state: &State,
        links: &[crate::SigninLink],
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
            let mut probe = sanitize_probe(probe.clone());
            let own_skills = probe.skills.take();
            let machine_skills = state.host_skills.get(&instance.instance_id);
            probe.skills = row_skills(
                &instance.driver,
                machine_skills.cloned().unwrap_or_default(),
                own_skills.clone(),
            );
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
                                let live = state
                                    .live_catalogs
                                    .get(&(instance.instance_id.clone(), snapshot.cwd.clone()));
                                // A live session catalog is the driver's own list for its cwd;
                                // the host's skills still come first (they win a name).
                                let own = if let Some(live) = live {
                                    snapshot.checked_at = live.checked_at.clone();
                                    snapshot.slash_commands = live.commands.clone();
                                    snapshot.slash_commands_pending = None;
                                    Some(live.skills.clone())
                                } else if inventory.skills_inherited {
                                    own_skills.clone()
                                } else {
                                    Some(snapshot.skills)
                                };
                                snapshot.skills = row_skills(
                                    &instance.driver,
                                    inventory.host_skills.clone(),
                                    own,
                                )
                                .unwrap_or_default();
                                snapshot
                            })
                            .collect()
                    });
            let catalog_digest = {
                use sha2::{Digest, Sha256};
                let mut live: Vec<_> = state
                    .live_catalogs
                    .iter()
                    .filter(|((id, _), _)| id == &instance.instance_id)
                    .map(|((_, cwd), catalog)| (cwd, &catalog.commands, &catalog.skills))
                    .collect();
                live.sort_by(|a, b| a.0.cmp(b.0));
                let inventory = serde_json::to_vec(&(
                    probe.slash_commands.as_deref().unwrap_or_default(),
                    probe.skills.as_deref().unwrap_or_default(),
                    live,
                ))
                .expect("provider inventories serialize");
                Some(format!("{:x}", Sha256::digest(inventory)))
            };
            let plan_mode = plan_mode_support(
                &instance.driver,
                factory.as_ref(),
                &probe,
                host.plan_mode_enabled(),
            );
            let usage = wire_usage_in(state, &instance.instance_id, &instance.driver, &probe);
            out.push(ServerProviderEntry {
                show_interaction_mode_toggle: plan_mode.supported,
                plan_mode,
                workspace_snapshots,
                catalog_digest,
                instance_id: ProviderInstanceId::new(instance.instance_id.clone()),
                driver: instance.driver.clone(),
                display_name: trim_non_empty_opt(instance.display_name.clone()),
                enabled: instance.enabled,
                acp_agent_id: trim_non_empty_opt(instance.acp_agent_id.clone()),
                setup: Some(self.setup_of(instance, factory.as_ref())),
                capabilities: factory.capabilities(),
                probe,
                auth_flow: state.auth.get(&instance.instance_id).cloned(),
                install: state.installs.get(&instance.driver).cloned(),
                usage,
                // Names only: values (paths, secrets) never go on the frame.
                // `readMiniMaxCodeQuota` is exposed iff enabled (`"true"`), so the UI toggle
                // matches host polling behavior 1:1 even if `"false"` was stored.
                config: {
                    let mut names: std::collections::BTreeSet<String> = instance
                        .config
                        .iter()
                        .filter(|(k, v)| {
                            !matches!(
                                k.as_str(),
                                settings::READ_MINIMAX_CODE_QUOTA
                                    | settings::GROK_LEGACY_SUB
                                    | settings::GROK_PRIVATE_INFERENCE
                                    | settings::GROK_OCX_PASSTHROUGH
                            ) || v.trim().eq_ignore_ascii_case("true")
                        })
                        .map(|(k, _)| k.clone())
                        .collect();
                    names.extend(instance.secret_config.iter().cloned());
                    if instance.driver == crate::engine::acp::GROK {
                        let slot_store =
                            goat2_engine_acp::agents::grok_slots::GrokSlotStore::under_data_dir(
                                &self.data_dir,
                            );
                        let dual = slot_store.dual_status(&instance.instance_id);
                        if dual.unified.signed_in {
                            names.insert("grokSlotUnifiedSignedIn".to_owned());
                        }
                        if dual.legacy_sub.signed_in {
                            names.insert("grokSlotLegacySubSignedIn".to_owned());
                        }
                        if goat2_engine_acp::agents::grok_slots::probe_running_ocx(None).is_some() {
                            names.insert("grokOcxDetected".to_owned());
                        }
                    }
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
                            host.sandbox_gate_reason()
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

/// A row that stands in for a result still to come: the timed-out marker, or the
/// "Checking status…" row of an instance that was just turned on or added.
fn holds_no_result(probe: &ProviderProbeResult) -> bool {
    is_timed_out_marker(probe)
        || (probe.status == ServerProviderState::Warning
            && probe.message.as_deref() == Some(CHECKING)
            && probe.models.is_empty())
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
#[doc(hidden)]
pub fn status_only(status: ServerProviderState, message: &str) -> ProviderProbeResult {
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
        // A GOAT-decided slot a check switched while this write was saving keeps the check's
        // decision (the writer copied the list before it); a person's write already made the
        // slot theirs.
        let mut instances = instances;
        for next in instances.iter_mut().filter(|i| i.auto()) {
            if let Some(current) = state
                .instances
                .iter()
                .find(|c| c.instance_id == next.instance_id && c.auto())
            {
                next.enabled = current.enabled;
            }
        }
        state.instances = instances;
        state.secrets = secrets;
    }
}

/// After a settings write: the instance's row now stands for the new settings, so no probe
/// started before it (from the old settings, also while the save ran) may replace the row, not
/// even over a timed-out marker (item 3 review r5 P2; settings writer review P2).
#[doc(hidden)]
pub fn invalidate_probes(state: &mut State, instance_id: &str) {
    *state
        .workspace_epochs
        .entry(instance_id.to_owned())
        .or_default() += 1;
    state.live_catalogs.retain(|(id, _), _| id != instance_id);
    state.probe_catalog_epochs.remove(instance_id);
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

/// Drivers whose engine runs a `$name` from its own list natively (Claude, v1
/// ClaudeSkillDispatch.ts:23-35 over the provider's skills), so their own skills win a name on
/// the row as on the send path; for every other driver the host's skills win, as on theirs.
const NATIVE_SKILL_DRIVERS: &[&str] = &["claudeAgent"];

/// A row's (or workspace snapshot's) skills: the host's and the driver's own, with the side that
/// owns a name on this driver's send path first.
fn row_skills(
    driver: &str,
    host: Vec<goat2_contracts::ServerProviderSkill>,
    own: Option<Vec<goat2_contracts::ServerProviderSkill>>,
) -> Option<Vec<goat2_contracts::ServerProviderSkill>> {
    match own {
        Some(own) if NATIVE_SKILL_DRIVERS.contains(&driver) => {
            merge_provider_skills(own, Some(host))
        }
        own => merge_provider_skills(host, own),
    }
}

fn retain_missing_inventory(next: &mut ProviderProbeResult, previous: &ProviderProbeResult) {
    if next.slash_commands.is_none() {
        next.slash_commands.clone_from(&previous.slash_commands);
    }
    if next.skills.is_none() {
        next.skills.clone_from(&previous.skills);
    }
}

#[cfg(test)]
mod retain_inventory_tests {
    use super::*;
    use goat2_contracts::{ServerProviderSkill, ServerProviderSlashCommand};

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

    #[test]
    fn claude_rows_let_their_own_skill_win_a_name_and_others_let_the_host_win() {
        let mut host = skill("review");
        host.path = "/host/review".into();
        let mut own = skill("review");
        own.path = "/claude/review".into();
        let claude = row_skills(
            "claudeAgent",
            vec![host.clone(), skill("host-only")],
            Some(vec![own.clone()]),
        )
        .unwrap();
        assert_eq!(claude, vec![own.clone(), skill("host-only")]);
        let codex = row_skills("codex", vec![host.clone()], Some(vec![own.clone()])).unwrap();
        assert_eq!(codex, vec![host.clone()]);
        // No list of its own (a failed or unsupported discovery): the host's skills only.
        assert_eq!(
            row_skills("claudeAgent", vec![host.clone()], None),
            Some(vec![host])
        );
        assert_eq!(row_skills("claudeAgent", vec![], None), None);
    }

    #[test]
    fn machine_probe_missing_inventory_preserves_previous_but_empty_clears() {
        let mut previous = status_only(ServerProviderState::Ready, "");
        previous.slash_commands = Some(vec![command("compact")]);
        previous.skills = Some(vec![skill("review")]);
        let mut failed = status_only(ServerProviderState::Warning, "discovery failed");
        retain_missing_inventory(&mut failed, &previous);
        assert_eq!(failed.slash_commands, previous.slash_commands);
        assert_eq!(failed.skills, previous.skills);
        let mut empty = status_only(ServerProviderState::Ready, "");
        empty.slash_commands = Some(vec![]);
        empty.skills = Some(vec![]);
        retain_missing_inventory(&mut empty, &previous);
        assert_eq!(empty.slash_commands, Some(vec![]));
        assert_eq!(empty.skills, Some(vec![]));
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
    state.routed_usage.remove(instance_id);
    state.usage_scopes.remove(instance_id);
    *state
        .usage_epochs
        .entry(instance_id.to_owned())
        .or_default() += 1;
}

fn sanitize_usage_status_detail(detail: Option<String>) -> Option<String> {
    let redacted = detail.map(|d| goat2_secret_redaction::redact_diagnostic(&d));
    goat2_contracts::usage::sanitize_usage_status_detail(redacted)
}

/// The rate limits recorded last for this instance (any account), account id cleared; while a
/// routed session lives, its reading instead ([Providers::record_routed_usage]).
fn latest_usage_in(
    state: &State,
    instance_id: &str,
) -> Option<goat2_contracts::ProviderUsageSnapshot> {
    if let Some((_, routed)) = state
        .routed_usage
        .get(instance_id)
        .and_then(|held| held.last())
    {
        return Some(routed.clone());
    }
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

/// The providers-list usage of an instance: the latest limits, account id cleared, with the
/// account key and masked label of lane goat2_p6_fleet_usage's identity rule
/// ([usage_account::identity]).
fn wire_usage_in(
    state: &State,
    instance_id: &str,
    driver: &str,
    probe: &goat2_contracts::ProviderProbeResult,
) -> Option<goat2_contracts::ProviderWireUsage> {
    let mut wire: goat2_contracts::ProviderWireUsage = latest_usage_in(state, instance_id)?.into();
    // Every account id the driver reported with this instance's limits, with its arrival order.
    let reported = state
        .usage
        .iter()
        .filter(|((instance, _), _)| instance == instance_id)
        .map(|((_, account), (seq, _, _))| (*seq, account.as_deref()));
    let workspace = usage_account::workspace(state.usage_scopes.get(instance_id), probe);
    if let Some(id) = usage_account::identity(reported, driver, probe, workspace) {
        wire.account_key = Some(id.key);
        wire.account_label = Some(id.label);
    }
    Some(wire)
}

fn save(path: &Path, instances: &[ProviderInstance]) -> std::io::Result<()> {
    settings::save_private(path, &for_file(instances))
}

/// Later phases of one sign-in flow; an update of an older flow or another instance is dropped.
async fn watch_auth(
    host: Arc<dyn ProvidersHost>,
    instance_id: String,
    flow_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderAuthState>,
) {
    while let Some(state) = rx.recv().await {
        let providers = host.providers();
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
            .record_auth_if(&*host, &instance_id, state, |c| {
                c.is_some_and(|a| a.flow_id == flow_id && !(running && auth_terminal(&a.phase)))
            })
            .unwrap_or(false);
        // Every end of a flow checks the instance again: a success to show the sign-in, any
        // other end because the flow may have stopped a probe that waited for consent, whose
        // row would otherwise stay on "Checking" (final review of c36434a8a6, finding 3).
        if stored && terminal {
            let _ = providers.refresh(&*host, Some(&instance_id)).await;
        }
    }
}

/// Later phases of one install; an update of an older operation is dropped.
async fn watch_install(
    host: Arc<dyn ProvidersHost>,
    driver: String,
    operation_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderInstallState>,
) {
    while let Some(state) = rx.recv().await {
        let providers = host.providers();
        let succeeded = state.phase == ProviderInstallPhase::Succeeded;
        // Same rule as sign-in: a terminal install state is never replaced by a running phase
        // queued before it.
        let running = install_running(&state.phase);
        let stored = match providers.record_install_if(&*host, &driver, state, |c| {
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
            let _ = providers.refresh(&*host, None).await;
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

    /// Record the model route `instance`'s driver named after its probe. True when it names an
    /// endpoint to check ([Providers::check_route]).
    pub fn set_route(&self, instance: &str, route: Option<&str>) -> bool {
        let checkable = {
            let mut table = self.routes.lock().expect("routes");
            table.set(instance, route, &crate::util::now_rfc3339());
            table.targets().iter().any(|(id, _, _)| id == instance)
        };
        self.publish_routes();
        checkable
    }

    /// Check `instance`'s route now (2 s at most).
    pub async fn check_route(&self, instance: &str) {
        let target = self
            .routes
            .lock()
            .expect("routes")
            .targets()
            .into_iter()
            .find(|(id, _, _)| id == instance);
        if let Some((_, host, port)) = target {
            let result = routes::check(&host, port, routes::ROUTE_CHECK_TIMEOUT).await;
            self.routes.lock().expect("routes").record(
                instance,
                &(host, port),
                result,
                &crate::util::now_rfc3339(),
            );
        }
        self.publish_routes();
    }

    /// Check every known route again (the host does this every minute: a proxy that comes back
    /// after the host started shows as reachable without a provider refresh).
    pub async fn check_routes(&self) {
        let targets = self.routes.lock().expect("routes").targets();
        let results = futures_util::future::join_all(targets.into_iter().map(
            |(id, host, port)| async move {
                let result = routes::check(&host, port, routes::ROUTE_CHECK_TIMEOUT).await;
                (id, (host, port), result)
            },
        ))
        .await;
        {
            let now = crate::util::now_rfc3339();
            let mut table = self.routes.lock().expect("routes");
            for (id, checked, result) in results {
                table.record(&id, &checked, result, &now);
            }
        }
        self.publish_routes();
    }

    /// Route health for host status: listed, turned-on instances only, by instance id.
    pub fn routes(&self) -> Vec<goat2_contracts::ProviderRouteHealth> {
        let on: std::collections::HashSet<String> = {
            let state = self.state.lock().expect("providers");
            state
                .instances
                .iter()
                .filter(|i| i.enabled && self.listed(i))
                .map(|i| i.instance_id.clone())
                .collect()
        };
        let health = {
            let mut table = self.routes.lock().expect("routes");
            table.retain(&|id| on.contains(id));
            table.health()
        };
        self.publish_routes();
        health
    }

    /// Wakes when a route's state or reason changes, or a route comes or goes.
    pub fn watch_routes(&self) -> watch::Receiver<u64> {
        self.routes_version.subscribe()
    }

    fn publish_routes(&self) {
        let version = self.routes.lock().expect("routes").version();
        self.routes_version.send_if_modified(|current| {
            let changed = *current != version;
            *current = version;
            changed
        });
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
    #[doc(hidden)]
    pub fn target_of(&self, instance: &ProviderInstance) -> Result<ProviderTarget, String> {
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
    pub fn instance_launch_args_is_plan_mode(&self, instance_id: &ProviderInstanceId) -> bool {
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

    pub async fn instance_plan_mode(
        &self,
        host: &dyn ProvidersHost,
        id: &ProviderInstanceId,
        enabled: bool,
    ) -> goat2_contracts::ProviderPlanMode {
        self.instance_plan_mode_within(host, id, enabled, REFRESH_ANSWER_WITHIN)
            .await
    }

    // Called under the command lock after the bounded probe wait. Re-read the current
    // provider state so a change while the lock was released cannot admit stale support.
    pub fn instance_plan_mode_now(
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

    pub async fn instance_plan_mode_within(
        &self,
        host: &dyn ProvidersHost,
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
                let probing = host.clone_host();
                let id = id.to_string();
                let task = tokio::spawn(async move {
                    let _ = probing.providers().refresh(&*probing, Some(&id)).await;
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

pub fn launch_args_is_plan_mode(args: &[String]) -> bool {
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
                is_plan = value.is_some_and(is_plan_mode_key);
            }
            "dangerously-skip-permissions" if value.is_none() || value == Some("true") => {
                is_plan = false;
            }
            _ => {}
        }
    }
    is_plan
}

/// Whether a mode string represents read-only Plan mode (e.g. `"plan"`, `"plan_mode"`,
/// `"plan-mode"`, `"architect/plan"`, `"readonly_plan"`), avoiding false positives such as
/// `"explanation"`.
pub fn is_plan_mode_key(text: &str) -> bool {
    let tail = text.trim().rsplit(['#', '/']).next().unwrap_or("").trim();
    let key: String = tail
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    key == "plan" || key.starts_with("plan") || key.ends_with("plan") || key.contains("planmode")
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
        #[cfg_attr(not(unix), allow(unused_mut))]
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
mod model_elsewhere_tests {
    use super::*;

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

    #[test]
    fn sanitize_probe_turns_blank_version_and_optional_strings_into_none() {
        let mut raw = entry("pi", "pi", None, &["default"]).probe;
        raw.version = Some("   ".into());
        raw.installed_version = Some(Some(" \t ".into()));
        raw.binary_path = Some("".into());
        raw.message = Some(" \n ".into());
        raw.auth.auth_type = Some("".into());
        raw.auth.label = Some("  Pro  ".into());
        raw.auth.email = Some(" ".into());
        raw.auth.profile_id = Some("".into());
        raw.auth.workspace_id = Some("  ".into());
        raw.auth.endpoint = Some("".into());
        raw.models[0].short_name = Some(" ".into());
        raw.models[0].sub_provider = Some("".into());
        raw.models[0].aliases = Some(vec![" ".into(), "  pi-def  ".into()]);

        let cleaned = sanitize_probe(raw);
        assert_eq!(cleaned.version, None);
        assert_eq!(cleaned.installed_version, Some(None));
        assert_eq!(cleaned.binary_path, None);
        assert_eq!(cleaned.message, None);
        assert_eq!(cleaned.auth.auth_type, None);
        assert_eq!(cleaned.auth.label.as_deref(), Some("Pro"));
        assert_eq!(cleaned.auth.email, None);
        assert_eq!(cleaned.auth.profile_id, None);
        assert_eq!(cleaned.auth.workspace_id, None);
        assert_eq!(cleaned.auth.endpoint, None);
        assert_eq!(cleaned.models[0].short_name, None);
        assert_eq!(cleaned.models[0].sub_provider, None);
        assert_eq!(cleaned.models[0].aliases, Some(vec!["pi-def".into()]));

        // Wire JSON must never carry blank strings for version/optional fields.
        let json = serde_json::to_value(&cleaned).unwrap();
        assert_eq!(json["version"], serde_json::Value::Null);
        assert_eq!(json["installedVersion"], serde_json::Value::Null);
        assert!(json.get("message").is_none());
        assert!(json.get("binaryPath").is_none());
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
