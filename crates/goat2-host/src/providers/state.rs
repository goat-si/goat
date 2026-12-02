use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use goat2_contracts::{
    AcpRegistryUrlAuthAction, ProviderAuthState, ProviderInstallState, ProviderProbeResult,
    ServerProviderAuth, ServerProviderAuthStatus, ServerProviderEntry, ServerProviderState,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::settings;
use crate::engine::EngineFactory;

/// The latest list, `None` until every enabled instance was probed once.
pub type ProviderList = Option<Vec<ServerProviderEntry>>;

pub(super) const FILE: &str = "provider-instances.json";
/// Folder under the data dir that holds each non-default instance's private home.
pub(super) const HOMES: &str = "provider-homes";
/// Upper bound on one driver's probe; a slower probe is reported as timed out.
pub(crate) const PROBE_DEADLINE: Duration = Duration::from_secs(44);
/// How long before a refresh's deadline it stops waiting for probes (at most a tenth of the time
/// left), for the marking, publishing and the connection's flush that follow.
pub(super) const ANSWER_MARGIN: Duration = Duration::from_millis(500);
/// The message of a row whose probe is still running.
pub(super) const CHECKING: &str = "Checking status…";
/// The message of a row whose check was still running when refresh_providers had to answer.
pub(super) const CHECK_TIMED_OUT: &str = "The status check timed out.";
/// How long refresh_providers waits for the probes before it answers with what it has: under
/// the web client's 15 s command bound.
pub const REFRESH_ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// Environment variable values per instance (`{instanceId: {name: value}}`, 0600): kept apart
/// from the instances file, never on the providers frame.
pub(super) const SECRETS_FILE: &str = "provider-secrets.json";

/// Shortest provider secret (API key, password, sign-in value) a save accepts, in characters.
/// provider.list redacts stored values as substrings only from this length on: shorter
/// needles would corrupt ordinary text (a 3-letter PIN inside model names). Saves refuse
/// shorter secrets, and provider.list masks a value already stored shorter than this by exact
/// whole-field equality (core/mcp_ops.rs provider_list).
pub(crate) const MIN_SECRET_CHARS: usize = 6;

/// The refusal for a non-empty secret shorter than [MIN_SECRET_CHARS]. Names only, never values.
pub(super) fn short_secret(name: &str, value: &str) -> Option<String> {
    let count = value.chars().count();
    (count > 0 && count < MIN_SECRET_CHARS).then(|| {
        format!("{name}: API keys shorter than {MIN_SECRET_CHARS} characters can't be saved")
    })
}

/// Upper bound on one driver sign-in or install call made while a command waits on it.
pub(super) const DRIVER_CALL_DEADLINE: Duration = Duration::from_secs(30);

/// v1 `ProviderDriverKind` of registry agents: an instance names its agent with `acpAgentId`.
pub(super) const ACP_REGISTRY: &str = "acpRegistry";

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

pub(super) struct State {
    pub(super) instances: Vec<ProviderInstance>,
    pub(super) probes: HashMap<String, ProviderProbeResult>,
    /// Latest sign-in state per instance (memory only: a flow does not survive a restart).
    pub(super) auth: HashMap<String, ProviderAuthState>,
    /// Latest install state per driver kind.
    pub(super) installs: HashMap<String, ProviderInstallState>,
    /// Latest rate limits per (instance, account), from engine events only (memory only, never
    /// stored or logged; the account id never leaves the host).
    /// Each with the order it arrived in: "newest" is the last one recorded, never a comparison
    /// of the drivers' time strings.
    /// And the session that reported it: when that session ends without a newer report, the
    /// snapshot is marked stale.
    pub(super) usage: HashMap<
        (String, Option<String>),
        (u64, UsageProducer, goat2_contracts::ProviderUsageSnapshot),
    >,
    /// Bumped by every recorded usage snapshot.
    pub(super) usage_seq: u64,
    /// Per instance, bumped whenever its rate limits are dropped (settings write, finished
    /// sign-in, sign-out): a session started before reports for the old account and is ignored.
    /// Conservative on purpose: any settings write counts, also one that keeps the account
    /// (launch arguments, say), so the row shows no limits until a session started after it
    /// reports.
    pub(super) usage_epochs: HashMap<String, u64>,
    /// Per-instance generation, bumped by a settings change and by the start of each refresh: a
    /// probe result is applied only if its instance's generation did not move meanwhile.
    pub(super) gens: HashMap<String, u64>,
    /// The generation that wrote each instance's row (a probe result or a settings row); a
    /// refresh's timed-out marker is no result and leaves it as it was.
    pub(super) row_gens: HashMap<String, u64>,
    /// Set once every listed instance has a row (a probe result or a Checking row): before
    /// that nothing is published (no partial first list). Probes start on demand.
    pub(super) ready: bool,
    /// Environment variable values per instance (the secrets file).
    pub(super) secrets: BTreeMap<String, BTreeMap<String, String>>,
    /// Bumped by every applied settings write; a writer checks it did not move between its
    /// read and its apply (all writers hold `Providers::writer`, so it never does).
    pub(super) settings_version: u64,
}

pub struct Providers {
    pub(super) data_dir: PathBuf,
    pub(super) path: PathBuf,
    pub(super) secrets_path: PathBuf,
    /// `<dataDir>/provider-homes`: one private folder per non-default instance.
    pub(super) homes: PathBuf,
    pub(super) factories: BTreeMap<String, Arc<dyn EngineFactory>>,
    /// Factories of `acpRegistry` instances, by agent id (none: the driver is not in this build).
    pub(super) registry: OnceLock<Arc<dyn RegistryAgents>>,
    pub(super) state: Mutex<State>,
    /// Serializes the settings writers (instances and secrets files). The only lock held across
    /// their saves (fsync): the state mutex is held only to read and to apply, so probes,
    /// publishing and refreshes never wait for the disk.
    pub(super) writer: Mutex<()>,
    pub(super) list: watch::Sender<ProviderList>,
    /// Set by the first subscription, which starts the initial probes.
    pub(super) initial_probe: std::sync::atomic::AtomicBool,
}

/// A row with only a state and a reason: nothing about install, sign-in or models is known.
/// `installed` stays true because v1's UI reads `installed:false` as "not found", which such a
/// row does not know (v1 shows these as "needs attention").
pub(super) fn status_only(status: ServerProviderState, message: &str) -> ProviderProbeResult {
    ProviderProbeResult {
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

/// After a settings write: the instance's row now stands for the new settings, so no probe
/// started before it (from the old settings, also while the save ran) may replace the row, not
/// even over a timed-out marker (item 3 review r5 P2; settings writer review P2).
pub(super) fn invalidate_probes(state: &mut State, instance_id: &str) {
    let generation = {
        let generation = state.gens.entry(instance_id.to_owned()).or_default();
        *generation += 1;
        *generation
    };
    state.row_gens.insert(instance_id.to_owned(), generation);
    // The rate limits were the old settings' account (another home, environment or sign-in).
    forget_usage(state, instance_id);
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
pub(super) fn forget_usage(state: &mut State, instance_id: &str) {
    state
        .usage
        .retain(|(instance, _), _| instance != instance_id);
    *state
        .usage_epochs
        .entry(instance_id.to_owned())
        .or_default() += 1;
}

/// The rate limits recorded last for this instance (any account), account id cleared.
pub(super) fn latest_usage_in(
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

pub(crate) fn secret_config_storage_key(key: &str) -> String {
    format!("{}{key}", settings::SECRET_CONFIG_PREFIX)
}

pub(super) fn is_secret_config_storage_key(name: &str) -> bool {
    name.starts_with(settings::SECRET_CONFIG_PREFIX)
}

pub(super) fn partition_instance_secrets(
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

pub(super) fn merged_config(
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
pub(super) fn prepare_home(root: &Path, home: &Path) -> std::io::Result<()> {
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

/// The contract's sign-in URL rule (trimmed http(s)), as checked before serializing.
pub(super) fn valid_sign_in_url(url: &str) -> bool {
    goat2_contracts::serde_util::sign_in_url::check(url).is_ok()
}
