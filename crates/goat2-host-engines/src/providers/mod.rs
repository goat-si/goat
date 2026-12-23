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
/// Longer values are redacted as substrings; shorter ones are masked by exact whole-field equality.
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
    probe.auth.plan_tier = trim_non_empty_opt(probe.auth.plan_tier);
    probe.catalog_fetched_at = trim_non_empty_opt(probe.catalog_fetched_at);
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
        if let Some(caps) = model.capabilities.as_mut() {
            caps.retirement_at = trim_non_empty_opt(caps.retirement_at.take());
            caps.upgrade_target_slug = trim_non_empty_opt(caps.upgrade_target_slug.take());
            if let Some(descriptors) = caps.option_descriptors.as_mut() {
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
                        goat2_contracts::ProviderOptionDescriptor::Boolean {
                            description, ..
                        } => {
                            *description = trim_non_empty_opt(description.take());
                        }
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

pub mod account_edit;
pub mod account_health;
mod account_select;
pub mod account_start;
mod auth;
pub mod binary_identity;
pub mod bot_api_confined;
pub mod capability_manifest;
pub mod catalog_cache;
pub mod cloud_accounts;
pub mod codex_hooks;
mod entries;
pub mod install_recipes;
mod instances;
mod launch;
mod lifecycle;
pub mod mcp_list;
mod refresh;
pub mod routes;
mod secrets_wal;
pub mod settings;
mod sign_in_check;
use secrets_wal::{SECRETS_WAL_FILE, SecretsWal, recover_secrets_wal, sha256_hex};
mod usage;
mod usage_account;
pub mod usage_ledger;
pub mod workspace;
use auth::{idle_auth, valid_sign_in_url};
use instances::{
    is_secret_config_storage_key, merged_config, partition_instance_secrets, prepare_home, save,
};
use launch::plan_mode_support;
pub use lifecycle::SetupRefusal;
use refresh::{is_timed_out_marker, row_skills, unknown_auth};
use usage::{forget_usage, wire_usage_in};
use workspace::{WorkspaceInventory, merge_workspace};

pub(crate) use instances::secret_config_storage_key;
pub use instances::valid_instance_id;
pub use launch::{is_plan_mode_key, launch_args_is_plan_mode};
pub use refresh::{invalidate_probes, list_settled, status_only};
pub use usage::UsageProducer;

use crate::skills::provider::merge_provider_skills;

/// Known input price (USD per million tokens) and context window (tokens) of a model id, from the
/// pinned offline pricing table and the documented context limits; `None` where unknown. Memory
/// Dreaming ranks Tier 1 models with it.
pub fn model_price_and_context(model: &str) -> (Option<f64>, Option<u64>) {
    (
        usage_ledger::pricing::lookup_pricing(model).map(|p| p.input_per_million),
        goat2_engine_acp::context_limits::model_limits(model).max_tokens,
    )
}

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
    /// A Devin account added while another existed: its data folder is in its private home. Set when the
    /// instance is added and never changed ([cloud_accounts::needs_own_data_home]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_data_home: bool,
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
            .field("own_data_home", &self.own_data_home)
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
/// Keeps any driver fallback models as non-selectable catalog metadata instead of wiping them.
fn not_installed_row(mut probe: ProviderProbeResult) -> ProviderProbeResult {
    probe.status = ServerProviderState::Disabled;
    probe.installed = false;
    probe.cli = Some(goat2_contracts::ServerProviderCli::Missing);
    probe.version = None;
    probe.installed_version = None;
    probe.binary_path = None;
    if !probe.models.is_empty() && probe.catalog_freshness.is_none() {
        probe.catalog_freshness = Some(goat2_contracts::CatalogFreshness::CuratedFallback);
    }
    probe.auth = unknown_auth();
    probe.auth.login_state = Some(goat2_contracts::ProviderLoginState::NotInstalled);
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
    /// Cooldowns and closed sign-ins per account ([account_health]), kept across a restart.
    health: account_health::CooldownBook,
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
    /// Active auth-transition barrier counts per provider instance: while > 0, new and queued
    /// turns for that instance wait before starting a session.
    auth_barriers: HashMap<String, usize>,
    /// Sign-in flows `(instance_id, flow_id)` currently holding an auth-transition barrier.
    auth_flow_barriers: std::collections::HashSet<(String, String)>,
    /// Sign-in flows `(instance_id, flow_id)` currently executing `auth_complete` (enforces
    /// single-completion admission across manual paste and automatic loopback relay).
    auth_completing: std::collections::HashSet<(String, String)>,
    sign_in_checks: sign_in_check::SignInChecks,
    /// Instances whose external account switch/sign-out still has sessions that failed to stop
    /// before deadline: keeps admission blocked and retries session recycling on subsequent probes.
    pending_session_recycle: std::collections::HashSet<String>,
    /// Set when two-phase WAL recovery failed or a rollback write failed: blocks further sign-in
    /// credential writes until recovery succeeds (fail-closed).
    secrets_recovery_blocked: bool,
    /// Durable per-instance model catalog cache on disk (`provider-catalog-cache.json`).
    catalog_cache: catalog_cache::ProviderCatalogCache,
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
    secrets_wal_path: PathBuf,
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
    #[cfg(any(test, feature = "test-support"))]
    list_copies: std::sync::atomic::AtomicUsize,
    /// Set by the first subscription, which starts the initial probes.
    initial_probe: std::sync::atomic::AtomicBool,
    /// Route health of the instances whose driver names a model route ([routes]).
    routes: Mutex<routes::RouteTable>,
    /// The route table's version, for host status subscribers ([Providers::watch_routes]).
    routes_version: watch::Sender<u64>,
    /// Installs this host runs with a vendor's installer for drivers that do not install
    /// themselves ([install_recipes]).
    recipe_installs: Arc<install_recipes::RecipeInstalls>,
    /// Serializes per-flow auth-barrier acquisition and release so concurrent responses cannot
    /// bypass an in-progress session stop.
    auth_barrier_gate: tokio::sync::Mutex<()>,
    /// Recipes are used only when the host enabled them (real engines; never with stand-ins).
    install_recipes_enabled: std::sync::atomic::AtomicBool,
    /// Driver -> npm prefix of a CLI this host installed itself ([lifecycle::MANAGED_FILE]), and
    /// where that record is kept.
    managed: Mutex<BTreeMap<String, PathBuf>>,
    managed_path: PathBuf,
    /// Serializes writes to `<dataDir>/provider-catalog-cache.json` across concurrent probe tasks.
    catalog_cache_writer: tokio::sync::Mutex<()>,
    /// Per driver: admission of an install or a removal, one at a time ([lifecycle]), and the
    /// drivers whose CLI is being removed (an install waits for none and is refused meanwhile).
    lifecycle_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Per instance: credential changes (sign-in start, its answer or pasted address, sign-out)
    /// one at a time, so a second start finds the first's running flow and a sign-out that
    /// outlives its caller still finishes before the next change ([Providers::auth_gate]).
    auth_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    removing: Mutex<std::collections::HashSet<String>>,
    /// Host settings store attached on startup for live `allowedModelProviders` enforcement.
    settings: OnceLock<Arc<goat2_host_kit::settings::SettingsStore>>,
    /// The revision of [State::health] on disk; held across its save.
    health_saved: Mutex<u64>,
    /// Accounts each running search for an open one already visited.
    walk_cuts: Mutex<account_health::WalkCuts>,
    /// Host-side Codex hooks cache, single-flight table, and per-home write locks.
    codex_hooks: Arc<codex_hooks::CodexHooksState>,
    /// Background catalog auto-refresh loop state and shutdown signal.
    auto_refresh: refresh::AutoRefreshControl,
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
        // Variable values. Reconcile any interrupted two-phase WAL before loading secrets so an
        // uncommitted write never leaves `provider-secrets.json` ahead of `provider-instances.json`.
        let secrets_path = data_dir.join(SECRETS_FILE);
        let secrets_wal_path = data_dir.join(SECRETS_WAL_FILE);
        let secrets_recovery_blocked =
            recover_secrets_wal(&path, &secrets_path, &secrets_wal_path).is_err();
        let secrets: BTreeMap<String, BTreeMap<String, String>> = if secrets_recovery_blocked {
            BTreeMap::new()
        } else {
            match std::fs::read(&secrets_path) {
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
            secrets_wal_path,
            managed: Mutex::new(lifecycle::load_managed(
                &data_dir.join(lifecycle::MANAGED_FILE),
            )),
            managed_path: data_dir.join(lifecycle::MANAGED_FILE),
            catalog_cache_writer: tokio::sync::Mutex::new(()),
            lifecycle_gates: Mutex::default(),
            auth_gates: Mutex::default(),
            removing: Mutex::default(),
            settings: OnceLock::new(),
            health_saved: Mutex::new(0),
            walk_cuts: Mutex::default(),
            codex_hooks: Arc::new(codex_hooks::CodexHooksState::default()),
            auto_refresh: refresh::AutoRefreshControl::default(),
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
                health: account_select::load(data_dir),
                gens: HashMap::new(),
                row_gens: HashMap::new(),
                ready: false,
                secrets,
                settings_version: 0,
                host_skills: HashMap::new(),
                auth_barriers: HashMap::new(),
                auth_flow_barriers: std::collections::HashSet::new(),
                auth_completing: std::collections::HashSet::new(),
                sign_in_checks: sign_in_check::SignInChecks::default(),
                pending_session_recycle: std::collections::HashSet::new(),
                secrets_recovery_blocked,
                catalog_cache: catalog_cache::ProviderCatalogCache::open(data_dir),
            }),
            writer: Mutex::new(()),
            list: watch::channel(None).0,
            #[cfg(any(test, feature = "test-support"))]
            list_copies: Default::default(),
            initial_probe: std::sync::atomic::AtomicBool::new(false),
            routes: Mutex::new(routes::RouteTable::default()),
            routes_version: watch::channel(0).0,
            recipe_installs: Arc::default(),
            auth_barrier_gate: tokio::sync::Mutex::new(()),
            install_recipes_enabled: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<ProviderList> {
        self.list.subscribe()
    }

    /// Attach the host's sign-in environment store to every registered built-in engine factory so
    /// credential sign-in methods (Claude `setup-token`/`api-key`, Cursor `api-key`, etc.) can
    /// persist verified tokens into `provider-secrets.json` and remove them on sign-out.
    pub fn set_sign_in_environment_store(
        &self,
        store: Arc<dyn goat2_engine_api::SignInEnvironmentStore>,
    ) {
        for factory in self.factories.values() {
            factory.set_sign_in_environment_store(Arc::clone(&store));
        }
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

    /// Listed provider instance IDs that have not yet produced a probe result (or are still
    /// showing a checking/timed-out placeholder), sorted deterministically for diagnostics.
    pub fn pending_instances(&self) -> Vec<String> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut pending: Vec<String> = state
            .instances
            .iter()
            .filter(|i| {
                self.listed(i)
                    && (i.enabled || i.auto())
                    && state
                        .probes
                        .get(&i.instance_id)
                        .is_none_or(refresh::holds_no_result)
            })
            .map(|i| i.instance_id.clone())
            .collect();
        pending.sort();
        pending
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

    /// The driver factory of an instance, without preparing anything for a start (no folders,
    /// permissions or secrets, unlike [Self::factory_for_start]): for capability questions only.
    pub fn factory_of_instance(&self, instance_id: &str) -> Option<Arc<dyn EngineFactory>> {
        self.factory_of(&self.instance(instance_id)?)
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
            .find(|e| {
                !same(e, own)
                    && e.enabled
                    && e.probe.installed
                    && e.probe.status == ServerProviderState::Ready
                    && catalogs(e)
            })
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
        if let Err(violation) = self.check_instance_allowed(&instance) {
            return Err(violation.message);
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
}

pub mod policy;
pub use policy::{
    ERR_MODEL_PROVIDER_NOT_ALLOWED, ModelProviderPolicy, ModelProviderPolicyViolation,
};

#[cfg(test)]
mod retain_inventory_tests;

#[cfg(test)]
mod model_elsewhere_tests;

#[cfg(test)]
mod deadline_tests;

#[cfg(test)]
mod price_context_tests;
