//! ACP driver wiring: Grok, fx and Antigravity, plus the ACP registry catalog.
//!
//! `goat2-engine-acp` (lane P2-B) owns the drivers. The host supplies what they cannot see: the
//! programs (`GOAT2_GROK_BIN`, `GOAT2_FX_BIN`, `GOAT2_ANTIGRAVITY_BIN`), GOAT 2's own Antigravity
//! profile under the data dir, an attachment's saved file in the thread folder and GOAT's stdio MCP
//! bridge (`goat2-acp-mcp-bridge` beside the `goat2-host` executable, where lane G bundles it in
//! `Contents/Resources/bin`, or `GOAT2_ACP_MCP_BRIDGE`; found by the driver's
//! `McpBridgeCommand::locate` when a factory is built). Registry agents (v1 driver `acpRegistry`)
//! come from one [RegistrySource]: the catalog (search, prepare), the runtime coordinator (URL
//! sign-ins waiting for consent) and one factory per agent id, resolved through
//! [registry_agent_factory] when an instance of that agent first probes or starts.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use async_trait::async_trait;
use goat2_contracts::{EngineItemLocator, TurnItem};
use goat2_contracts::{
    ProviderAuthMethod, ProviderAuthPhase, ProviderAuthState, ProviderCapabilities,
    ProviderProbeResult, ProviderSetup, ServerProviderAuthStatus, ServerProviderState,
};
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityAuthResolver, AntigravityInstallation, AntigravityLaunch,
    RUNTIME_PROGRAM,
};
use goat2_engine_acp::agents::antigravity_auth::{
    AntigravityAuthConfig, AntigravityAuthMethod, AntigravityProfile, browser_command,
    instance_directories,
};
use goat2_engine_acp::agents::fx::Fx;
use goat2_engine_acp::agents::grok::Grok;
use goat2_engine_acp::agents::grok_auth::GrokAuth;
use goat2_engine_acp::agents::grok_slots::{GrokAuthSlot, GrokSlotConfig, GrokSlotResolver};
use goat2_engine_acp::probe::ProbeConfig;
use goat2_engine_acp::probe::antigravity::{managed_directory, resolve_antigravity_runtime};
use goat2_engine_acp::probe::minimax::{
    MiniMaxCodeQuotaReader, QuotaHttp, QuotaReading, ReqwestQuotaHttp, UsageLimits,
};
use goat2_engine_acp::probe::registry::{
    Inspection as ProbeInspection, ProbeAuthMethod, RegistryStatus, checked_registry_snapshot,
};
use goat2_engine_acp::probe::support::{resolve_executable, resolve_provider_probe_timeout};
use goat2_engine_acp::registry::auth_state::{ConfirmedSignIn, binding};
use goat2_engine_acp::registry::catalog::{Inspection, LaunchKind};
use goat2_engine_acp::registry::contracts::{
    AcpRegistryAcceptUrlAuthInput, AcpRegistryListSessionsResult, AcpRegistryPrepareInput,
    AcpRegistrySearchInput, Contract,
};
use goat2_engine_acp::registry::coordinator::RuntimeCoordinator;
use goat2_engine_acp::registry::index::cache::{HttpsFetch, RegistryFetch};
use goat2_engine_acp::registry::local_presets::LocalPreset;
use goat2_engine_acp::registry::runtime_temp::RuntimeTempLease;
use goat2_engine_acp::registry::session_list::{self, ListSessionsError};
use goat2_engine_acp::registry::session_pages::SessionPageStore;
use goat2_engine_acp::registry::settings::{DistributionPreference, Source};
use goat2_engine_acp::registry::{
    AcpRegistryCatalog, ArchiveDownload, CatalogOptions, HostContext, HttpsDownload,
    RegistryAgentFlavor, RegistryError, RegistrySettings,
};
use goat2_engine_acp::sign_in::{self, SignInFlows};
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, AttachmentResolver, LaunchCommand};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, EngineInput, EngineSession, LaunchSpec,
    ProviderTarget, RequestAnswer, SendGate, SessionSpec, SteerResult, TurnSettings,
    TurnStartResult,
};

/// v1 ProviderDriverKind slugs, as each flavor names its driver.
pub const GROK: &str = "grok";
pub const FX: &str = "fx";
pub const ANTIGRAVITY: &str = "antigravity";
/// v1 `ProviderDriverKind` of every registry agent; the instance's `acpAgentId` names the agent.
pub const ACP_REGISTRY: &str = "acpRegistry";

/// The three ACP drivers GOAT 2 registers beside Codex and Claude, keyed by driver kind.
pub fn acp_factories(
    data_dir: &Path,
    grok_bin: Option<&Path>,
    fx_bin: Option<&Path>,
    antigravity_bin: Option<&Path>,
) -> Vec<(String, AcpEngineFactory)> {
    [
        grok_factory(data_dir, grok_bin),
        fx_factory(data_dir, fx_bin),
        antigravity_factory(data_dir, antigravity_bin),
    ]
    .into_iter()
    .map(|factory| (factory.flavor().driver().to_owned(), factory))
    .collect()
}

/// Parse Grok dual-slot & Private Inference settings from an instance's `config` map.
pub fn grok_slot_config(config: &BTreeMap<String, String>) -> GrokSlotConfig {
    let active_slot = if config
        .get(crate::providers::settings::GROK_LEGACY_SUB)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
    {
        GrokAuthSlot::LegacySub
    } else {
        GrokAuthSlot::Unified
    };
    let legacy_binary_path = config
        .get(crate::providers::settings::GROK_LEGACY_BINARY_PATH)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .and_then(crate::providers::settings::expand_home);
    let private_inference = config
        .get(crate::providers::settings::GROK_PRIVATE_INFERENCE)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
    let private_inference_endpoint = config
        .get(crate::providers::settings::GROK_PRIVATE_ENDPOINT)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let ocx_passthrough = config
        .get(crate::providers::settings::GROK_OCX_PASSTHROUGH)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
    GrokSlotConfig {
        active_slot,
        legacy_binary_path,
        private_inference,
        private_inference_endpoint,
        ocx_passthrough,
        slot_generation: 0,
    }
}

/// Live per-(dataDir, instanceId) Grok slot configs updated by `Providers::open` and
/// `Providers::set_instance` so toggling between Unified and Legacy Grok Subscription takes
/// effect immediately, recycles idle sessions, and leaves in-flight threads pinned.
static GROK_SLOT_CONFIGS: std::sync::LazyLock<Mutex<HashMap<(PathBuf, String), GrokSlotConfig>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn update_grok_config(
    data_dir: &Path,
    instance_id: &str,
    config: &BTreeMap<String, String>,
) {
    let mut next = grok_slot_config(config);
    let mut map = lock(&GROK_SLOT_CONFIGS);
    let key = (data_dir.to_path_buf(), instance_id.to_owned());
    let prev_gen = map.get(&key).map(|prev| {
        let changed = prev.active_slot != next.active_slot
            || prev.legacy_binary_path != next.legacy_binary_path
            || prev.private_inference != next.private_inference
            || prev.private_inference_endpoint != next.private_inference_endpoint;
        if changed {
            prev.slot_generation.saturating_add(1)
        } else {
            prev.slot_generation
        }
    });
    next.slot_generation = prev_gen.unwrap_or(1);
    map.insert(key, next);
}

pub(crate) fn remove_grok_config(data_dir: &Path, instance_id: &str) {
    lock(&GROK_SLOT_CONFIGS).remove(&(data_dir.to_path_buf(), instance_id.to_owned()));
}

fn lookup_grok_config(data_dir: &Path, instance_id: &str) -> Option<GrokSlotConfig> {
    if let Some(cfg) = lock(&GROK_SLOT_CONFIGS)
        .get(&(data_dir.to_path_buf(), instance_id.to_owned()))
        .cloned()
    {
        return Some(cfg);
    }
    let bytes = std::fs::read(data_dir.join("provider-instances.json")).ok()?;
    let instances: Vec<crate::providers::ProviderInstance> = serde_json::from_slice(&bytes).ok()?;
    instances
        .into_iter()
        .find(|i| i.instance_id == instance_id && i.driver == GROK)
        .map(|i| grok_slot_config(&i.config))
}

/// Grok: `grok` on PATH unless `GOAT2_GROK_BIN` names the program (v1 `GrokSettings.binaryPath`).
/// - Dual isolated `GROK_HOME` slots live under `<dataDir>/auth/grok-unified/` and
///   `<dataDir>/auth/grok-legacy-sub/` with isolated store namespaces
///   `goat2.provider.grok.unified.v1` and `goat2.provider.grok.legacy-sub.v1`.
/// - In-app xAI API keys stay per instance under `<dataDir>/providers/grok` (mode 0600).
pub fn grok_factory(data_dir: &Path, grok_bin: Option<&Path>) -> AcpEngineFactory {
    let auth = Arc::new(GrokAuth::with_data_dir(data_dir));
    let root = data_dir.to_path_buf();
    let slot_resolver: GrokSlotResolver =
        Arc::new(move |instance_id: &str| lookup_grok_config(&root, instance_id));
    let slot_config = lookup_grok_config(data_dir, GROK).unwrap_or_default();
    let flavor = Grok {
        binary_path: grok_bin.map(Path::to_path_buf),
        // Leave `stored_api_key` unset on the shared factory so `Grok::with_target` and
        // `Grok::launch` resolve each instance's own stored key via `auth` instead of pinning the
        // default `"grok"` instance's key across accounts.
        stored_api_key: None,
        auth: Some(auth),
        slot_config,
        slot_resolver: Some(slot_resolver),
        target_instance_id: None,
        ..Grok::default()
    };
    host_factory(data_dir, Arc::new(flavor), ProbeConfig::default())
}

/// fx: `fx` on PATH unless `GOAT2_FX_BIN` names the program (v1 `FxSettings.binaryPath`). Every
/// instance shares fx's own login, as in v1.
pub fn fx_factory(data_dir: &Path, fx_bin: Option<&Path>) -> AcpEngineFactory {
    let flavor = Fx {
        binary_path: fx_bin.map(|bin| bin.to_string_lossy().into_owned()),
        ..Fx::default()
    };
    host_factory(data_dir, Arc::new(flavor), ProbeConfig::default())
}

/// GOAT 2's Antigravity profile for the default instance: v1's per-instance layout
/// (`<dataDir>/providers/antigravity/<sha256(instanceId)>`, mode 0700), so GOAT 2 never signs in
/// with or writes the person's own `~/.gemini`. A second instance's profile lives in its own home
/// (`ProviderTarget.home`; the driver's `with_home`).
pub fn antigravity_profile(data_dir: &Path) -> PathBuf {
    instance_directories(data_dir, ANTIGRAVITY).profile
}

/// Parse Antigravity's 4 auth modes (`oauth-personal`, `oauth-business`, `gemini-api-key`,
/// `agent-platform`) and credential fields from an instance's `config` map (v1
/// `AntigravityDriver.ts:167-173`).
pub fn antigravity_auth_config(config: &BTreeMap<String, String>) -> AntigravityAuthConfig {
    let auth_method = config
        .get(crate::providers::settings::AUTH_METHOD)
        .and_then(|value| AntigravityAuthMethod::from_id(value.trim()))
        .unwrap_or_default();
    let api_key = config
        .get(crate::providers::settings::API_KEY)
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let gcp_project = config
        .get(crate::providers::settings::GCP_PROJECT)
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let gcp_location = config
        .get(crate::providers::settings::GCP_LOCATION)
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    AntigravityAuthConfig {
        auth_method,
        api_key,
        gcp_project,
        gcp_location,
    }
}

/// Live per-(dataDir, instanceId) Antigravity auth configs updated by `Providers::open` and
/// `Providers::set_instance` so mode/key edits take effect without restarting the host.
static ANTIGRAVITY_AUTH_CONFIGS: std::sync::LazyLock<
    Mutex<HashMap<(PathBuf, String), AntigravityAuthConfig>>,
> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// Live per-dataDir `AntigravityAccounts` caches so deleting an instance clears its cached
/// `SignedIn` state immediately without waiting for host restart.
static ANTIGRAVITY_ACCOUNTS: std::sync::LazyLock<
    Mutex<HashMap<PathBuf, goat2_engine_acp::agents::antigravity_account::AntigravityAccounts>>,
> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn update_antigravity_auth(
    data_dir: &Path,
    instance_id: &str,
    config: &BTreeMap<String, String>,
) {
    let auth = antigravity_auth_config(config);
    lock(&ANTIGRAVITY_AUTH_CONFIGS).insert((data_dir.to_path_buf(), instance_id.to_owned()), auth);
}

pub(crate) fn remove_antigravity_auth(
    data_dir: &Path,
    instance_id: &str,
    extra_home: Option<&Path>,
) {
    lock(&ANTIGRAVITY_AUTH_CONFIGS).remove(&(data_dir.to_path_buf(), instance_id.to_owned()));
    let dirs = instance_directories(data_dir, instance_id);
    if let Some(accounts) = lock(&ANTIGRAVITY_ACCOUNTS).get(data_dir).cloned() {
        accounts.remove_profile(&dirs.profile);
        if let Some(home) = extra_home {
            accounts.remove_profile(home);
        }
    }
}

fn lookup_antigravity_auth(data_dir: &Path, instance_id: &str) -> Option<AntigravityAuthConfig> {
    if let Some(auth) = lock(&ANTIGRAVITY_AUTH_CONFIGS)
        .get(&(data_dir.to_path_buf(), instance_id.to_owned()))
        .cloned()
    {
        return Some(auth);
    }
    let bytes = std::fs::read(data_dir.join("provider-instances.json")).ok()?;
    let instances: Vec<crate::providers::ProviderInstance> = serde_json::from_slice(&bytes).ok()?;
    let secrets: BTreeMap<String, BTreeMap<String, String>> =
        std::fs::read(data_dir.join("provider-secrets.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
    instances
        .into_iter()
        .find(|i| i.instance_id == instance_id && i.driver == ANTIGRAVITY)
        .map(|i| {
            let mut config = i.config;
            if let Some(map) = secrets.get(&i.instance_id) {
                for key in &i.secret_config {
                    let storage_key = crate::providers::secret_config_storage_key(key);
                    if let Some(val) = map.get(&storage_key) {
                        config.insert(key.clone(), val.clone());
                    }
                }
            }
            antigravity_auth_config(&config)
        })
}

/// Antigravity: the runtime resolved as the driver's own probe resolves it (`GOAT2_ANTIGRAVITY_BIN`,
/// else the ACP runtime and then `agy` on the host's PATH; v1 `AntigravityInstallation.resolve`
/// without managed releases), configured with the instance's `AntigravityAuthConfig` (any of v1's
/// 4 auth modes: `oauth-personal`, `oauth-business`, `gemini-api-key`, `agent-platform`) through
/// GOAT 2's own profile. When nothing resolves at host start the probe reports why, and a session
/// tries `agy` (or the configured program) with the same profile; it never runs without it.
pub fn antigravity_factory(data_dir: &Path, antigravity_bin: Option<&Path>) -> AcpEngineFactory {
    let auth = lookup_antigravity_auth(data_dir, ANTIGRAVITY).unwrap_or_default();
    let root = data_dir.to_path_buf();
    let resolver: AntigravityAuthResolver =
        Arc::new(move |instance_id: &str| lookup_antigravity_auth(&root, instance_id));
    antigravity_factory_inner(data_dir, antigravity_bin, auth, Some(resolver))
}

/// [antigravity_factory] with an explicit [AntigravityAuthConfig] (for callers and tests that set
/// `authMethod`, `apiKey`, `gcpProject`, `gcpLocation` directly).
pub fn antigravity_factory_with_auth(
    data_dir: &Path,
    antigravity_bin: Option<&Path>,
    auth: AntigravityAuthConfig,
) -> AcpEngineFactory {
    antigravity_factory_inner(data_dir, antigravity_bin, auth, None)
}

/// The GOAT 1 homes ([goat2_engine_acp::agents::antigravity_goat1_sign_in::goat1_homes], with v1's
/// `GOAT_HOME`) when `data_dir` is a GOAT 2 data dir directly in the person's home (`~/.goat2`,
/// `~/.goat2-dev`, ...): only such a host adopts that person's GOAT 1 Antigravity sign-in. A data
/// dir elsewhere (tests, scratch hosts, a custom `GOAT2_DATA_DIR`) adopts nothing.
fn goat1_sign_in_homes(
    data_dir: &Path,
    user_home: Option<&Path>,
    goat_home: Option<&str>,
) -> Vec<PathBuf> {
    let Some(home) = user_home else {
        return Vec::new();
    };
    let in_home = data_dir.parent() == Some(home)
        && data_dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(".goat2"));
    if !in_home {
        return Vec::new();
    }
    goat2_engine_acp::agents::antigravity_goat1_sign_in::goat1_homes(home, goat_home)
}

/// The outcome of [AntigravityProfile::adopt_goat1_sign_in], logged without paths or contents.
fn log_goat1_sign_in_adoption(
    adoption: Option<
        std::io::Result<goat2_engine_acp::agents::antigravity_goat1_sign_in::Adoption>,
    >,
) {
    use goat2_engine_acp::agents::antigravity_goat1_sign_in::Adoption;
    match adoption {
        Some(Ok(Adoption::Adopted)) => {
            tracing::info!("Antigravity sign-in adopted from GOAT 1");
        }
        Some(Err(error)) => {
            tracing::warn!(kind = ?error.kind(), "GOAT 1 Antigravity sign-in not adopted");
        }
        _ => {}
    }
}

fn antigravity_factory_inner(
    data_dir: &Path,
    antigravity_bin: Option<&Path>,
    auth: AntigravityAuthConfig,
    auth_resolver: Option<AntigravityAuthResolver>,
) -> AcpEngineFactory {
    let dirs = instance_directories(data_dir, ANTIGRAVITY);
    let env = host_environment();
    // v1 resolution order: the configured program, GOAT 2's own active managed release, then
    // the runtime and `agy` on PATH (AntigravityInstallation.ts:272-308).
    let managed = managed_directory(data_dir);
    let installation = match resolve_antigravity_runtime(
        antigravity_bin,
        Path::new(RUNTIME_PROGRAM),
        &env,
        Some(&managed),
    ) {
        Ok(runtime) => AntigravityInstallation {
            version: runtime.version,
            managed: runtime.managed,
            ..AntigravityInstallation::external(runtime.executable)
        },
        Err(detail) => {
            // The detail is one of the driver's fixed messages: no path.
            tracing::info!(detail, "Antigravity runtime not resolved at host start");
            AntigravityInstallation::external(
                antigravity_bin.map_or_else(|| PathBuf::from("agy"), Path::to_path_buf),
            )
        }
    };
    // v1 resolveAntigravityUserHome (AntigravitySkills.ts:16-29): the person's ~/.gemini
    // skills and rules are linked into the profile.
    let user_home = goat2_engine_acp::agents::antigravity_user_files::user_home(
        |name| env.get(name).cloned(),
        cfg!(windows),
    );
    let profile = AntigravityProfile {
        goat1_homes: goat1_sign_in_homes(
            data_dir,
            user_home.as_deref(),
            env.get("GOAT_HOME").map(String::as_str),
        ),
        user_home,
        ..AntigravityProfile::new(&dirs.profile, sign_in_browser_command(&env))
    };
    private_dir(&dirs.profile);
    private_dir(&dirs.runtime_temp);
    if let Err(message) = profile.prepare(&auth) {
        // A fixed message: the profile path stays out of the log.
        tracing::warn!(message, "Antigravity profile not prepared");
    }
    for message in profile.link_user_files() {
        // Fixed messages: no path (v1 antigravityAuthSupport.ts:299-307 logs and goes on).
        tracing::warn!(message, "Antigravity user files not linked");
    }
    log_goat1_sign_in_adoption(profile.adopt_goat1_sign_in(ANTIGRAVITY));
    let flavor = Antigravity {
        auth,
        launch: Some(AntigravityLaunch {
            installation,
            profile,
            runtime_temp_directory: Some(dirs.runtime_temp),
            base_env: None,
        }),
        auth_resolver,
        custom_binary: antigravity_bin.is_some(),
        ..Antigravity::default()
    };
    // A background model catalog check that ended changed the instance's row: the host probes
    // it again (through [RegistrySource::probe_changes]).
    flavor.accounts.on_change(Arc::new(|instance_id: &str| {
        let _ = ANTIGRAVITY_CHANGES.send(instance_id.to_owned());
    }));
    lock(&ANTIGRAVITY_ACCOUNTS).insert(data_dir.to_path_buf(), flavor.accounts.clone());
    // The probe checks the configured program itself, so a wrong `GOAT2_ANTIGRAVITY_BIN` shows
    // v1's custom-executable message.
    let probe = ProbeConfig {
        launch: antigravity_bin.map(|bin| LaunchSpec {
            binary: Some(bin.to_path_buf()),
            ..LaunchSpec::default()
        }),
        antigravity_managed: Some(managed),
        ..ProbeConfig::default()
    };
    host_factory(data_dir, Arc::new(flavor), probe)
}

/// Antigravity instances whose row changed outside a probe (the background catalog check).
static ANTIGRAVITY_CHANGES: std::sync::LazyLock<tokio::sync::broadcast::Sender<String>> =
    std::sync::LazyLock::new(|| tokio::sync::broadcast::channel(64).0);

/// The ACP registry catalog (index cache, managed installs) under the data dir, v1's layout
/// (`caches`, `tools`, `userdata/antigravity-tmp/acp-registry`), on HTTPS transports.
pub type RegistryCatalog = AcpRegistryCatalog<HttpsFetch>;

pub fn registry_catalog(data_dir: &Path) -> Result<RegistryCatalog, String> {
    Ok(AcpRegistryCatalog::new(
        CatalogOptions::under(data_dir),
        HttpsFetch::new()?,
        Arc::new(HttpsDownload::new()?),
        HostContext::current(),
    ))
}

/// v1 settings for a registry agent or built-in local preset (`omp`, `minimax-code`) named by
/// `acpAgentId`.
pub fn registry_agent_settings(agent_id: &str) -> RegistrySettings {
    if let Some(preset) = LocalPreset::find(agent_id) {
        return RegistrySettings {
            agent_id: agent_id.to_owned(),
            ..preset.settings()
        };
    }
    RegistrySettings {
        agent_id: agent_id.to_owned(),
        ..RegistrySettings::default()
    }
}

/// Build [RegistrySettings] for an `acpRegistry` provider instance from its optional `acpAgentId`
/// and per-instance `config` keys (`source`, `commandPath`, `commandArgs`, `authMethodId`,
/// `distribution`, `readMiniMaxCodeQuota`). Built-in local presets (`omp`, `minimax-code`) supply
/// default `source: local`, `commandPath`, and `commandArgs` unless explicitly overridden.
pub fn registry_agent_settings_from_config(
    agent_id: Option<&str>,
    config: &BTreeMap<String, String>,
) -> RegistrySettings {
    use crate::providers::settings as cfg;

    let agent_id = agent_id.map(str::trim).filter(|id| !id.is_empty());
    let explicit_source = config.get(cfg::SOURCE).map(|s| s.trim());
    let mut settings = match (explicit_source, agent_id.and_then(LocalPreset::find)) {
        (Some("registry"), _) => RegistrySettings {
            source: Source::Registry,
            agent_id: agent_id.unwrap_or_default().to_owned(),
            ..RegistrySettings::default()
        },
        (_, Some(preset)) => RegistrySettings {
            agent_id: agent_id.unwrap_or_default().to_owned(),
            ..preset.settings()
        },
        _ => RegistrySettings {
            agent_id: agent_id.unwrap_or_default().to_owned(),
            ..RegistrySettings::default()
        },
    };
    match explicit_source {
        Some("local") => settings.source = Source::Local,
        Some("registry") => settings.source = Source::Registry,
        _ => {}
    }
    if let Some(command_path) = config
        .get(cfg::COMMAND_PATH)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        settings.command_path = if command_path == "~" || command_path.starts_with("~/") {
            cfg::expand_home(command_path)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| command_path.to_owned())
        } else {
            command_path.to_owned()
        };
    }
    if let Some(raw_args) = config.get(cfg::COMMAND_ARGS) {
        settings.command_args = cfg::parse_command_args(raw_args);
    }
    if let Some(auth_method_id) = config.get(cfg::AUTH_METHOD_ID) {
        settings.auth_method_id = auth_method_id.trim().to_owned();
    }
    if let Some(distribution) = config.get(cfg::DISTRIBUTION).map(|s| s.trim()) {
        settings.distribution = match distribution {
            "binary" => DistributionPreference::Binary,
            "npx" => DistributionPreference::Npx,
            "uvx" => DistributionPreference::Uvx,
            _ => DistributionPreference::Auto,
        };
    }
    if let Some(quota) = config.get(cfg::READ_MINIMAX_CODE_QUOTA) {
        settings.read_mini_max_code_quota = quota.trim().eq_ignore_ascii_case("true");
    }
    settings
}

/// One registry agent's factory and the runtime temp folder it owns while it is in use.
pub struct RegistryAgentFactory {
    pub factory: AcpEngineFactory,
    /// Released when dropped; keep it as long as the factory starts sessions.
    pub runtime_temp: Option<RuntimeTempLease>,
}

/// A factory for the registry agent `settings` names, resolved through `catalog` (v1 registry
/// adapter: index lookup, install when `allow_install`, command path, session environment), with
/// the host's attachment lookup and the MCP bridge, and the settings as its probe settings. The
/// providers module calls this once a provider target carries the instance's agent id.
pub async fn registry_agent_factory<F: RegistryFetch>(
    catalog: &AcpRegistryCatalog<F>,
    data_dir: &Path,
    settings: &RegistrySettings,
    cwd: &Path,
    allow_install: bool,
) -> Result<RegistryAgentFactory, RegistryError> {
    let launch = catalog.launch(settings, cwd, None, allow_install).await?;
    let probe = ProbeConfig {
        registry: Some(settings.clone()),
        registry_version: launch.resolved.agent.as_ref().and_then(|a| {
            let trimmed = a.version.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }),
        ..ProbeConfig::default()
    };
    Ok(RegistryAgentFactory {
        factory: host_factory(data_dir, Arc::new(launch.flavor), probe),
        runtime_temp: launch.runtime_temp,
    })
}

/// How a registry command was refused: bad input, or the catalog's v1 error (reason and message).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryRefusal {
    Invalid(String),
    /// The catalog's v1 error. Its `registry_unavailable` comes only from the index refresh
    /// (search, and prepare before it installs anything); see the catalog's `unavailable`.
    Failed(RegistryError),
    /// An answer (a prepared install included) that does not convert to the wire: wire
    /// `registry_unavailable` with [REGISTRY_SHAPE_MISMATCH]. It can follow an install, so the
    /// command dedupe replays it (P3-T).
    ShapeMismatch,
}

/// The index fetch behind a pointer: HTTPS in the host, a stand-in in tests.
pub struct DynFetch(pub Arc<dyn RegistryFetch>);

#[async_trait]
impl RegistryFetch for DynFetch {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        self.0.fetch(url).await
    }
}

/// Everything the host knows about registry agents: the catalog under the data dir, v1's runtime
/// coordinator and one factory per agent id (v1 builds one registry driver per instance; GOAT 2
/// shares the agent's factory between its instances, and each probe and session still runs as its
/// own instance). Cheap to clone.
#[derive(Clone)]
pub struct RegistrySource {
    inner: Arc<SourceInner>,
}

struct SourceInner {
    catalog: AcpRegistryCatalog<DynFetch>,
    data_dir: PathBuf,
    coordinator: RuntimeCoordinator,
    agents: Mutex<HashMap<String, Arc<RegistryAgentEngine>>>,
    /// Per-instance [RegistrySettings] synced from `Providers` (source, commandPath, commandArgs,
    /// authMethodId, distribution, readMiniMaxCodeQuota).
    instance_settings: Mutex<HashMap<String, RegistrySettings>>,
    /// The host environment agents run with (v1 `processEnvironment` in the sign-in binding).
    host_environment: BTreeMap<String, String>,
    /// Where an env_var sign-in's values are kept: the instance's environment variables in the
    /// host's provider settings (v1 keeps them there). Set by the host.
    environment_store: OnceLock<Arc<dyn SignInEnvironment>>,
    /// Where probe-derived usage readings (MiniMax Code quota) are forwarded to the host's
    /// providers state (`ServerProviderEntry.usage`). Set by the host.
    usage_sink: OnceLock<Arc<dyn RegistryUsageSink>>,
    /// Shared HTTP transport for MiniMax Code quota reads (reqwest in production, mock in tests).
    quota_http: Option<Arc<dyn QuotaHttp>>,
    /// Per-instance MiniMax quota readers so `KeepLast` / `SignedOut` tracks each instance's account.
    quota_readers: Mutex<HashMap<String, Arc<MiniMaxCodeQuotaReader>>>,
    /// Instance ids whose detached probe ended (the host refreshes them to show its result).
    probe_done: tokio::sync::broadcast::Sender<String>,
    /// One forced index reload at a time ([SourceInner::reload_index]), holding the refresh
    /// requests ([goat2_engine_api::ProbeOptions::refresh]) whose reload finished: the other
    /// probes of those refreshes share it.
    index_reload: Arc<tokio::sync::Mutex<IndexReloads>>,
    /// Test seam: lets a test pause the index reload inside an invalidation.
    #[cfg(test)]
    invalidation_gate: InvalidationGate,
}

/// Test seam of [SourceInner::reload_index]: before each agent's invalidation it tells
/// `entered` and waits for `gate`, which a test holds to pause the reload there.
#[cfg(test)]
#[derive(Default)]
struct InvalidationGate {
    entered: tokio::sync::Notify,
    gate: tokio::sync::Mutex<()>,
}

#[cfg(test)]
impl InvalidationGate {
    async fn pass(&self) {
        self.entered.notify_one();
        drop(self.gate.lock().await);
    }
}

/// How many finished refresh requests [IndexReloads] remembers. Refreshes overlap only a few at
/// a time (one per `refresh_providers` command), so a probe of a refresh this many reloads
/// old is long gone; if one came, it would only reload once more.
const REMEMBERED_REFRESHES: usize = 64;

/// The refresh requests whose index reload finished, oldest first, at most
/// [REMEMBERED_REFRESHES].
#[derive(Default)]
struct IndexReloads {
    done: std::collections::VecDeque<u64>,
}

impl IndexReloads {
    fn finished(&self, refresh: u64) -> bool {
        self.done.contains(&refresh)
    }

    fn finish(&mut self, refresh: u64) {
        if self.done.len() == REMEMBERED_REFRESHES {
            self.done.pop_front();
        }
        self.done.push_back(refresh);
    }
}

/// Receives probe-computed usage readings (MiniMax Code quota) so they reach
/// `ServerProviderEntry.usage`, guarded by the pre-probe `usage_epoch`.
pub trait RegistryUsageSink: Send + Sync {
    fn usage_epoch(&self, instance_id: &str) -> u64;
    fn record(&self, epoch: u64, usage: goat2_contracts::ProviderUsageSnapshot);
    fn clear(&self, instance_id: &str, epoch: u64);
}

/// The instance environment variables a credentials sign-in keeps (the host's secrets file).
pub trait SignInEnvironment: Send + Sync {
    /// Keep `values` as instance `instance_id`'s environment variables and remember that a
    /// sign-in set these names.
    fn store(&self, instance_id: &str, values: BTreeMap<String, String>) -> Result<(), String>;
    /// Sign-out: remove every variable a sign-in of the instance set; returns their names.
    fn forget(&self, instance_id: &str) -> Result<Vec<String>, String>;
}

impl RegistrySource {
    /// v1's catalog layout under the data dir, on HTTPS transports.
    pub fn new(data_dir: &Path) -> Result<Self, String> {
        Ok(Self::with_transports(
            data_dir,
            CatalogOptions::under(data_dir),
            Arc::new(HttpsFetch::new()?),
            Arc::new(HttpsDownload::new()?),
            HostContext::current(),
        ))
    }

    /// [Self::new] with other transports, index URL, platform or environment (tests).
    pub fn with_transports(
        data_dir: &Path,
        options: CatalogOptions,
        fetch: Arc<dyn RegistryFetch>,
        download: Arc<dyn ArchiveDownload>,
        host: HostContext,
    ) -> Self {
        let host_environment = host.environment.clone();
        Self {
            inner: Arc::new(SourceInner {
                catalog: AcpRegistryCatalog::new(options, DynFetch(fetch), download, host),
                data_dir: data_dir.to_path_buf(),
                coordinator: RuntimeCoordinator::new(),
                agents: Mutex::new(HashMap::new()),
                instance_settings: Mutex::new(HashMap::new()),
                host_environment,
                environment_store: OnceLock::new(),
                usage_sink: OnceLock::new(),
                quota_http: ReqwestQuotaHttp::new()
                    .map(|http| Arc::new(http) as Arc<dyn QuotaHttp>),
                quota_readers: Mutex::new(HashMap::new()),
                probe_done: tokio::sync::broadcast::channel(64).0,
                index_reload: Arc::default(),
                #[cfg(test)]
                invalidation_gate: InvalidationGate::default(),
            }),
        }
    }

    /// Instance ids whose probe went on waiting for consent and has now ended, and Antigravity
    /// instances whose background model catalog check ended: refresh them to show the result
    /// (the refresh takes it, nothing runs again).
    pub fn probe_changes(&self) -> impl futures_util::Stream<Item = String> + Send + 'static {
        let ids = |rx: tokio::sync::broadcast::Receiver<String>| {
            futures_util::stream::unfold(rx, |mut rx| async move {
                loop {
                    match rx.recv().await {
                        Ok(id) => return Some((id, rx)),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                    }
                }
            })
        };
        futures_util::stream::select(
            ids(self.inner.probe_done.subscribe()),
            ids(ANTIGRAVITY_CHANGES.subscribe()),
        )
    }

    /// Where env_var sign-ins keep their values (the host's provider secrets). Set once.
    pub fn set_environment_store(&self, store: Arc<dyn SignInEnvironment>) {
        let _ = self.inner.environment_store.set(store);
    }

    /// Where MiniMax Code quota readings from registry probes are published. Set once.
    pub fn set_usage_sink(&self, sink: Arc<dyn RegistryUsageSink>) {
        let _ = self.inner.usage_sink.set(sink);
    }

    /// v1 `server.searchAcpRegistry` (ws.ts:2062, AcpRegistrySupport.ts:1478-1529): compatible
    /// registry agents ranked for `query`, at most `limit` (v1's default without one).
    pub async fn search(
        &self,
        query: String,
        limit: Option<u32>,
    ) -> Result<goat2_contracts::AcpRegistrySearchResult, RegistryRefusal> {
        let mut input = AcpRegistrySearchInput {
            query,
            limit: limit.map(f64::from),
        };
        input.normalize().map_err(invalid)?;
        let found = self
            .inner
            .catalog
            .search(&input)
            .await
            .map_err(RegistryRefusal::Failed)?;
        to_contract(&found)
    }

    /// v1 `server.prepareAcpRegistryAgent` (ws.ts:2066, AcpRegistrySupport.ts:1531-1555): install
    /// the agent's compatible distribution from the latest index. The agent's next probe or session
    /// resolves it again, so a newer version is used.
    pub async fn prepare(
        &self,
        agent_id: String,
    ) -> Result<goat2_contracts::AcpRegistryPrepareResult, RegistryRefusal> {
        let mut input = AcpRegistryPrepareInput { agent_id };
        input.normalize().map_err(invalid)?;
        let prepared = self
            .inner
            .catalog
            .prepare(&input)
            .await
            .map_err(RegistryRefusal::Failed)?;
        let engine = lock(&self.inner.agents).get(&prepared.agent_id).cloned();
        if let Some(engine) = engine {
            engine.forget_resolved().await;
        }
        to_contract(&prepared)
    }

    /// v1 `server.uninstallAcpRegistryManagedBinary` (ws.ts:2074, AcpRegistrySupport.ts:1867-1957):
    /// remove the agent's downloaded binary, unless an instance still uses it (every instance synced
    /// from `Providers`; a deleted one is gone from them) or it was prepared in the last 30 seconds.
    pub async fn uninstall_managed_binary(
        &self,
        agent_id: String,
    ) -> Result<goat2_contracts::AcpRegistryManagedBinaryUninstallResult, RegistryRefusal> {
        let mut input = AcpRegistryPrepareInput { agent_id };
        input.normalize().map_err(invalid)?;
        let configured: Vec<RegistrySettings> = lock(&self.inner.instance_settings)
            .values()
            .cloned()
            .collect();
        let done = self
            .inner
            .catalog
            .uninstall_managed_binary(&input, &configured)
            .await
            .map_err(RegistryRefusal::Failed)?;
        Ok(goat2_contracts::AcpRegistryManagedBinaryUninstallResult {
            agent_id: done.agent_id,
            removed: done.removed,
        })
    }

    /// v1 `server.acceptAcpRegistryUrlAuth` (ws.ts:2082, AcpRegistryRuntimeCoordinator.ts:367-376):
    /// consent to the instance's pending sign-in if `elicitation_id` is still the one waiting.
    pub fn accept_url_auth(&self, instance_id: &str, elicitation_id: &str) -> bool {
        let mut input = AcpRegistryAcceptUrlAuthInput {
            instance_id: instance_id.to_owned(),
            elicitation_id: elicitation_id.to_owned(),
        };
        input.normalize().is_ok() && self.inner.coordinator.accept_url_authentication(&input)
    }

    /// The instance's sign-in waiting for consent (v1 driver.ts:306-309 puts it on the snapshot).
    pub fn url_auth_action(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::AcpRegistryUrlAuthAction> {
        let action = self.inner.coordinator.url_auth_action(instance_id)?;
        to_contract(&action).ok()
    }

    /// Instance ids whose pending sign-in changed (v1 driver.ts:756-765 republishes on each).
    pub fn url_auth_changes(&self) -> impl futures_util::Stream<Item = String> + Send + 'static {
        self.inner.coordinator.url_auth_changes()
    }

    /// The factory of registry agent `agent_id`, one per agent and kept for the host's life.
    pub fn factory(&self, agent_id: &str) -> Arc<RegistryAgentEngine> {
        let local = LocalPreset::find(agent_id).is_some();
        // Only a well-formed id gets a cached factory (v1 `agentId`, acpRegistry.ts): anything
        // else gets a throwaway one whose probe reports it, and never grows the cache.
        if !valid_agent_id(agent_id) {
            return RegistryAgentEngine::new(agent_id, local, Arc::downgrade(&self.inner));
        }
        lock(&self.inner.agents)
            .entry(agent_id.to_owned())
            .or_insert_with(|| {
                RegistryAgentEngine::new(agent_id, local, Arc::downgrade(&self.inner))
            })
            .clone()
    }

    /// Record or update an `acpRegistry` instance's effective [RegistrySettings].
    pub fn sync_instance_settings(
        &self,
        instance_id: &str,
        agent_id: Option<&str>,
        config: &BTreeMap<String, String>,
    ) -> RegistrySettings {
        let settings = registry_agent_settings_from_config(agent_id, config);
        let previous =
            lock(&self.inner.instance_settings).insert(instance_id.to_owned(), settings.clone());
        if previous.as_ref() != Some(&settings) {
            let key = engine_cache_key(instance_id, &settings);
            if let Some(engine) = lock(&self.inner.agents).get(&key).cloned() {
                engine.clear_instance_methods(instance_id);
            }
        }
        settings
    }

    /// The engine for one `acpRegistry` instance (registry agent, local preset, or custom local
    /// command). Local instances get their own engine keyed by `local:<instanceId>` so distinct
    /// local commands never collide.
    pub fn factory_for_instance(
        &self,
        instance_id: &str,
        agent_id: Option<&str>,
        config: &BTreeMap<String, String>,
    ) -> Option<Arc<RegistryAgentEngine>> {
        let settings = self.sync_instance_settings(instance_id, agent_id, config);
        if settings.source == Source::Local {
            let key = engine_cache_key(instance_id, &settings);
            let label = if !settings.agent_id.is_empty() {
                settings.agent_id.as_str()
            } else {
                settings.command_path.as_str()
            };
            return Some(
                lock(&self.inner.agents)
                    .entry(key)
                    .or_insert_with(|| {
                        RegistryAgentEngine::new(label, true, Arc::downgrade(&self.inner))
                    })
                    .clone(),
            );
        }
        let id = agent_id.filter(|a| !a.is_empty())?;
        Some(self.factory(id))
    }

    /// The setup flags of instance `instance_id` of agent `agent_id` from its latest probe.
    pub fn instance_setup(&self, agent_id: &str, instance_id: &str) -> ProviderSetup {
        self.factory(agent_id).instance_setup(instance_id)
    }
}

fn engine_cache_key(instance_id: &str, settings: &RegistrySettings) -> String {
    if settings.source == Source::Local {
        format!("local:{instance_id}")
    } else {
        settings.agent_id.clone()
    }
}

/// Convert MiniMax Code quota windows from `probe_minimax` into a wire-safe
/// [goat2_contracts::ProviderUsageSnapshot] for `ServerProviderEntry.usage`.
fn minimax_usage_snapshot(
    instance_id: &goat2_contracts::ProviderInstanceId,
    limits: UsageLimits,
) -> goat2_contracts::ProviderUsageSnapshot {
    use goat2_contracts::{ProviderUsageSnapshot, ProviderUsageWindow, UsageWindowKind};
    let windows = limits
        .windows
        .into_iter()
        .map(|w| ProviderUsageWindow {
            id: w.id,
            kind: match w.kind.as_str() {
                "session" => UsageWindowKind::Session,
                "weekly" => UsageWindowKind::Weekly,
                "monthly" => UsageWindowKind::Monthly,
                "other" => UsageWindowKind::Other,
                other => UsageWindowKind::Unknown(other.to_owned()),
            },
            label: w.label,
            model_ids: None,
            used_percent: w.used_percent,
            resets_at: w.resets_at,
            window_duration_mins: Some(u64::from(w.window_duration_mins)),
            exhausted: None,
            observed_at: Some(limits.checked_at.clone()),
        })
        .collect();
    ProviderUsageSnapshot {
        provider_instance_id: instance_id.clone(),
        account_id: None,
        checked_at: limits.checked_at,
        windows,
        status: None,
        status_detail: None,
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// v1 `AcpRegistryAgentId` (contracts acpRegistry.ts): lowercase letters, digits, `.`, `_`, `-`,
/// starting with a letter or digit, at most 128 characters, nothing to trim.
pub fn valid_agent_id(agent_id: &str) -> bool {
    let mut checked = agent_id.to_owned();
    goat2_engine_acp::registry::contracts::check_agent_id(&mut checked).is_ok()
        && checked == agent_id
}

impl crate::providers::RegistryAgents for RegistrySource {
    fn factory(&self, agent_id: &str) -> Arc<dyn EngineFactory> {
        RegistrySource::factory(self, agent_id)
    }
    fn valid_agent_id(&self, agent_id: &str) -> bool {
        valid_agent_id(agent_id)
    }
    fn url_auth_action(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::AcpRegistryUrlAuthAction> {
        RegistrySource::url_auth_action(self, instance_id)
    }
    fn setup(&self, agent_id: &str, instance_id: &str) -> ProviderSetup {
        RegistrySource::instance_setup(self, agent_id, instance_id)
    }
    fn clear_setup(&self, agent_id: &str, instance_id: &str) {
        RegistrySource::factory(self, agent_id).clear_instance_setup(instance_id);
    }
    fn factory_for_instance(
        &self,
        instance: &crate::providers::ProviderInstance,
    ) -> Option<Arc<dyn EngineFactory>> {
        RegistrySource::factory_for_instance(
            self,
            &instance.instance_id,
            instance.acp_agent_id.as_deref(),
            &instance.config,
        )
        .map(|engine| engine as Arc<dyn EngineFactory>)
    }
    fn sync_instance(&self, instance: &crate::providers::ProviderInstance) {
        self.sync_instance_settings(
            &instance.instance_id,
            instance.acp_agent_id.as_deref(),
            &instance.config,
        );
    }
    fn setup_for_instance(&self, instance: &crate::providers::ProviderInstance) -> ProviderSetup {
        self.factory_for_instance(
            &instance.instance_id,
            instance.acp_agent_id.as_deref(),
            &instance.config,
        )
        .map(|engine| engine.instance_setup(&instance.instance_id))
        .unwrap_or_else(not_set_up)
    }
    fn clear_setup_for_instance(&self, instance: &crate::providers::ProviderInstance) {
        if let Some(engine) = self.factory_for_instance(
            &instance.instance_id,
            instance.acp_agent_id.as_deref(),
            &instance.config,
        ) {
            engine.clear_instance_setup(&instance.instance_id);
        }
    }
    fn remove_instance(&self, instance: &crate::providers::ProviderInstance) {
        // Look up existing engine entries without calling `factory_for_instance`, which would
        // re-insert into `instance_settings` and `agents`.
        let local_key = format!("local:{}", instance.instance_id);
        let shared_key = instance
            .acp_agent_id
            .as_deref()
            .filter(|a| !a.is_empty())
            .map(str::to_owned);
        let engines: Vec<Arc<RegistryAgentEngine>> = {
            let mut agents = lock(&self.inner.agents);
            let mut found = Vec::new();
            if let Some(local) = agents.remove(&local_key) {
                found.push(local);
            }
            if let Some(ref key) = shared_key
                && let Some(shared) = agents.get(key)
            {
                found.push(Arc::clone(shared));
            }
            found
        };
        for engine in engines {
            engine.clear_deleted_instance(&instance.instance_id);
        }
        lock(&self.inner.instance_settings).remove(&instance.instance_id);
        lock(&self.inner.quota_readers).remove(&instance.instance_id);
    }
}

fn invalid(error: goat2_engine_acp::registry::schema::SchemaError) -> RegistryRefusal {
    RegistryRefusal::Invalid(if error.path.is_empty() {
        error.message
    } else {
        format!("{}: {}", error.path.join("."), error.message)
    })
}

/// The message of [RegistryRefusal::ShapeMismatch].
pub const REGISTRY_SHAPE_MISMATCH: &str = "The ACP Registry answer does not fit the GOAT 2 wire.";

/// The crate's v1 shapes as the wire's (same JSON).
fn to_contract<T: serde::Serialize, U: serde::de::DeserializeOwned>(
    value: &T,
) -> Result<U, RegistryRefusal> {
    serde_json::to_value(value)
        .and_then(serde_json::from_value)
        .map_err(|_| RegistryRefusal::ShapeMismatch)
}

impl SourceInner {
    /// v1 `invalidateCaches` -> `catalog.invalidateIndex()` (driver.ts:842-853), then the
    /// index refresh v1's probe path runs before inspecting (driver.ts:432-439): drop the
    /// index's freshness and fetch it again, so a model refresh sees a changed index (GOAT 2's
    /// probe has no periodic index refresh; without this the cached index would stay). The
    /// probes of one refresh (`refresh`, [goat2_engine_api::ProbeOptions::refresh]) share one
    /// reload, whether a probe waited behind it or came after it ended; a later refresh reloads
    /// again. Refreshes may overlap (A, B, A): every finished refresh is remembered
    /// ([IndexReloads]), so each one fetches once. (Comparing a reload count read before the
    /// lock could not tell them apart: when the first probe's reload ended without yielding, the
    /// next probe of the same refresh fetched again.) A failed fetch keeps the cached index (v1
    /// ignores it there). When the index changed, every agent's resolved launch is dropped, as
    /// after a prepare.
    ///
    /// The reload runs in its own task holding the reload lock, and marks its refresh finished
    /// only after the last invalidation: a probe cancelled while it waits leaves the reload
    /// running, and the next probe of that refresh waits for it instead of skipping the
    /// invalidations it had not reached.
    async fn reload_index(self: &Arc<Self>, refresh: Option<u64>) {
        let reloads = Arc::clone(&self.index_reload).lock_owned().await;
        if refresh.is_some_and(|refresh| reloads.finished(refresh)) {
            return;
        }
        let source = Arc::clone(self);
        let reload = tokio::spawn(async move {
            let mut reloads = reloads;
            source.catalog.invalidate_index().await;
            // A failed fetch is not shown, as in v1 at 916b5ccc1b2: the probe path drops the
            // error of its refreshIndex (driver.ts:433-438 Effect.ignore; :575-580 orElseSucceed
            // false), and the row keeps what the cached index says.
            let changed = source
                .catalog
                .refresh_index(None, None)
                .await
                .unwrap_or(false);
            if changed {
                let agents: Vec<_> = lock(&source.agents).values().cloned().collect();
                for agent in agents {
                    #[cfg(test)]
                    source.invalidation_gate.pass().await;
                    agent.forget_resolved().await;
                }
            }
            if let Some(refresh) = refresh {
                reloads.finish(refresh);
            }
        });
        if let Err(error) = reload.await
            && error.is_panic()
        {
            std::panic::resume_unwind(error.into_panic());
        }
    }
}

/// One registry agent as a provider driver (v1 `acpRegistry` driver with `agentId`). Its launch
/// is resolved through the catalog when it is first needed: a probe never installs (v1
/// driver.ts:458-460 `allowInstall: false`), a session installs what is missing (v1 adapter.ts:350-361).
pub struct RegistryAgentEngine {
    agent_id: String,
    /// This engine, for the sign-in flows it starts (they outlive the command).
    me: Weak<RegistryAgentEngine>,
    source: Weak<SourceInner>,
    capabilities: ProviderCapabilities,
    /// Resolved launches keyed by canonical [RegistrySettings] JSON so instances with distinct
    /// overrides (or updated settings) never share a stale launch. Every session, probe and
    /// sign-in holds an `Arc`, so replaced launches (and temp folder leases) live until done.
    resolved: tokio::sync::Mutex<HashMap<String, Arc<RegistryAgentFactory>>>,
    /// v1 setup flags from each instance's latest probe (driverSnapshots.ts:69-79; v1 has one
    /// driver per instance). The host reads them per instance ([Self::instance_setup]).
    setup: Mutex<SetupFlags>,
    /// Sign-in methods each instance's agent advertised, with the environment binding they were
    /// read under (v1 auth.ts `knownMethods`, keyed by version and spawn fingerprint).
    methods: Mutex<HashMap<String, (String, Vec<ProbeAuthMethod>)>>,
    /// Running sign-ins, one per instance (v1 ProviderAuthFlow): kept here, so a flow lives on
    /// between the commands that start, answer and cancel it.
    flows: Arc<SignInFlows>,
    /// Per instance: the sign-in GOAT confirmed (v1 authenticationState.ts).
    confirmed: Mutex<HashMap<String, Arc<ConfirmedSignIn>>>,
    /// Probes that went on waiting for the person's consent, per instance.
    detached: Arc<Mutex<HashMap<String, Detached>>>,
    /// One probe per instance at a time: a second waits until the first answered or went on
    /// detached (two would both ask the person, and the coordinator declines the older).
    probing: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Per instance: the launch binding its ACP session pages were listed under, and their
    /// continuation tokens. Another instance, or this one under other settings or environment,
    /// never reads them.
    session_pages: Mutex<HashMap<String, BoundSessionPages>>,
}

/// An instance's launch binding and the session pages listed under it.
type BoundSessionPages = (String, Arc<Mutex<SessionPageStore>>);

impl RegistryAgentEngine {
    fn new(agent_id: &str, local: bool, source: Weak<SourceInner>) -> Arc<Self> {
        // The agent's flavor flags (v1 adapter.ts:274-282 reads only the agent id / command).
        let capabilities = RegistryAgentFlavor::new(
            agent_id,
            LaunchCommand::new(agent_id, Vec::<String>::new()),
            local,
        )
        .capabilities();
        Arc::new_cyclic(|me| Self {
            agent_id: agent_id.to_owned(),
            me: me.clone(),
            source,
            capabilities,
            resolved: tokio::sync::Mutex::new(HashMap::new()),
            setup: Mutex::new(SetupFlags::default()),
            methods: Mutex::new(HashMap::new()),
            flows: Arc::default(),
            confirmed: Mutex::new(HashMap::new()),
            detached: Arc::default(),
            probing: Mutex::new(HashMap::new()),
            session_pages: Mutex::new(HashMap::new()),
        })
    }

    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    fn source(&self) -> Result<Arc<SourceInner>, EngineError> {
        self.source
            .upgrade()
            .ok_or_else(|| EngineError::Unavailable("the ACP registry has stopped".into()))
    }

    fn settings_for(&self, source: &SourceInner, instance_id: &str) -> RegistrySettings {
        lock(&source.instance_settings)
            .get(instance_id)
            .cloned()
            .unwrap_or_else(|| registry_agent_settings(&self.agent_id))
    }

    async fn resolve(
        &self,
        source: &SourceInner,
        settings: &RegistrySettings,
        allow_install: bool,
    ) -> Result<Arc<RegistryAgentFactory>, RegistryError> {
        let key = serde_json::to_string(settings).unwrap_or_default();
        let mut resolved = self.resolved.lock().await;
        if let Some(built) = resolved.get(&key) {
            return Ok(Arc::clone(built));
        }
        let built = registry_agent_factory(
            &source.catalog,
            &source.data_dir,
            settings,
            &source.data_dir,
            allow_install,
        )
        .await?;
        let built = Arc::new(built);
        resolved.insert(key, Arc::clone(&built));
        Ok(built)
    }

    /// The next session or probe resolves again; the old launch lives on only in what runs on it.
    async fn forget_resolved(&self) {
        self.resolved.lock().await.clear();
        // Another version may advertise other sign-in methods.
        lock(&self.methods).clear();
    }

    fn clear_instance_methods(&self, instance_id: &str) {
        lock(&self.methods).remove(instance_id);
    }

    /// v1 `bindingFor` for this agent: its settings, the instance environment and the host's.
    fn binding(
        &self,
        source: &SourceInner,
        settings: &RegistrySettings,
        env: &BTreeMap<String, String>,
    ) -> String {
        binding(settings, env, &source.host_environment)
    }

    fn confirmed(&self, source: &SourceInner, instance_id: &str) -> Arc<ConfirmedSignIn> {
        lock(&self.confirmed)
            .entry(instance_id.to_owned())
            .or_insert_with(|| {
                Arc::new(ConfirmedSignIn::open(
                    &source.data_dir.join("caches"),
                    instance_id,
                ))
            })
            .clone()
    }

    /// The instance's advertised sign-in methods: from its last probe under the same
    /// environment, else read from a fresh `initialize` (v1 auth.ts:135-180).
    async fn known_methods(
        &self,
        source: &SourceInner,
        target: &ProviderTarget,
    ) -> Result<Vec<ProbeAuthMethod>, String> {
        let instance = target.instance_id.as_str();
        let settings = self.settings_for(source, instance);
        let key = self.binding(source, &settings, &instance_env(target));
        if let Some((seen, methods)) = lock(&self.methods).get(instance)
            && *seen == key
        {
            return Ok(methods.clone());
        }
        let factory = self
            .resolve(source, &settings, false)
            .await
            .map_err(|_| PREPARE_FIRST.to_owned())?;
        let methods = sign_in::discover_methods(&factory.factory, target, &source.data_dir).await?;
        lock(&self.methods).insert(instance.to_owned(), (key, methods.clone()));
        Ok(methods)
    }

    /// v1 `acpSessionManagement.listSessions` (driverSessionManagement.ts:74-83): one page of the
    /// sessions the instance's agent keeps for `cwd`, from a `cursor` an earlier page returned.
    /// An agent that does not advertise `sessionCapabilities.list` answers
    /// [ListSessionsError::Unsupported] without being asked.
    pub async fn list_sessions(
        &self,
        target: &ProviderTarget,
        cwd: &Path,
        cursor: Option<&str>,
    ) -> Result<AcpRegistryListSessionsResult, ListSessionsError> {
        let source = self
            .source()
            .map_err(|error| ListSessionsError::Agent(error.to_string()))?;
        let instance = target.instance_id.as_str();
        let settings = self.settings_for(&source, instance);
        let key = self.binding(&source, &settings, &instance_env(target));
        let store = {
            let mut pages = lock(&self.session_pages);
            let entry = pages
                .entry(instance.to_owned())
                .or_insert_with(|| (key.clone(), Arc::default()));
            if entry.0 != key {
                *entry = (key, Arc::default());
            }
            Arc::clone(&entry.1)
        };
        let factory = self
            .resolve(&source, &settings, false)
            .await
            .map_err(|_| ListSessionsError::Agent(PREPARE_FIRST_TO_LIST.to_owned()))?;
        session_list::list_sessions(&factory.factory, target, cwd, cursor, &store).await
    }

    /// The instance's setup flags from its latest probe (none yet: it cannot sign in).
    pub fn instance_setup(&self, instance_id: &str) -> ProviderSetup {
        lock(&self.setup)
            .per_instance
            .get(instance_id)
            .cloned()
            .unwrap_or_else(not_set_up)
    }

    /// Forget the instance's setup flags (it reads as not set up until its next probe).
    pub fn clear_instance_setup(&self, instance_id: &str) {
        lock(&self.setup).per_instance.remove(instance_id);
    }

    /// Forget all cached per-instance setup, advertised methods, active flows, and detached probes.
    pub fn clear_deleted_instance(&self, instance_id: &str) {
        self.clear_instance_setup(instance_id);
        self.clear_instance_methods(instance_id);
        lock(&self.session_pages).remove(instance_id);
        self.flows.end(instance_id);
        if let Some(Detached::Running { abort, .. }) = lock(&self.detached).remove(instance_id) {
            abort.abort();
        }
    }
}

/// Setup flags per instance, and the ones noted last.
#[derive(Default)]
struct SetupFlags {
    per_instance: HashMap<String, ProviderSetup>,
    last: Option<ProviderSetup>,
}

fn not_set_up() -> ProviderSetup {
    ProviderSetup {
        can_authenticate: false,
        can_install: false,
        documentation_url: None,
    }
}

/// v1 auth.ts:145-146.
const PREPARE_FIRST: &str = "Prepare this ACP agent before signing in.";
const PREPARE_FIRST_TO_LIST: &str = "Prepare this ACP agent before listing its sessions.";

/// The instance's own environment variables (the host's secrets file), as its sessions get them.
fn instance_env(target: &ProviderTarget) -> BTreeMap<String, String> {
    target
        .launch
        .as_ref()
        .map(|l| l.env.clone())
        .unwrap_or_default()
}

/// v1 `AcpRegistryInspection` as the probe snapshot reads it (snapshotReadiness.ts).
fn probe_inspection(inspection: Inspection) -> Option<ProbeInspection> {
    Some(match inspection {
        Inspection::Ready { .. } => return None,
        Inspection::Unconfigured => ProbeInspection::Unconfigured,
        Inspection::NotFound { agent_id } => ProbeInspection::NotFound { agent_id },
        Inspection::Unsupported { agent_id, version } => ProbeInspection::Unsupported {
            agent_id,
            version: Some(version),
        },
        Inspection::MissingRunner {
            version,
            distribution,
            runner,
            ..
        } => ProbeInspection::MissingRunner {
            local: distribution == LaunchKind::Local,
            runner: runner.unwrap_or_default(),
            version,
        },
        Inspection::Unprepared {
            agent_id, version, ..
        } => ProbeInspection::Unprepared {
            agent_id,
            version: Some(version),
        },
    })
}

#[async_trait]
impl EngineFactory for RegistryAgentEngine {
    fn supports_plan_mode(&self, _: &ProviderProbeResult) -> bool {
        true
    }
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    /// P0-01.8: the registry agent's ACP factory passes the session's instructions through the
    /// gate ([goat2_engine_acp::AcpEngineFactory]); [OnLaunch] forwards the turn gates.
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let source = self.source()?;
        let instance_id = spec
            .instance
            .as_ref()
            .map(|t| t.instance_id.as_str())
            .unwrap_or_else(|| spec.engine.provider_instance_id.as_str());
        let settings = self.settings_for(&source, instance_id);
        let launch = self
            .resolve(&source, &settings, true)
            .await
            .map_err(|e| EngineError::StartFailed(e.detail))?;
        let mut handle = launch.factory.start_gated(spec, gate).await?;
        handle.session = Box::new(OnLaunch {
            session: handle.session,
            _launch: launch,
        });
        Ok(handle)
    }

    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: goat2_engine_api::TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        let source = self.source()?;
        let settings = self.settings_for(&source, target.instance_id.as_str());
        let launch = self
            .resolve(&source, &settings, false)
            .await
            .map_err(|e| EngineError::StartFailed(e.detail))?;
        launch.factory.generate_text(target, request).await
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    fn screen_approval_identity(&self) -> bool {
        true
    }

    /// A model refresh (`refresh_models`) first reloads the registry index
    /// ([SourceInner::reload_index], v1 `invalidateCaches`); otherwise as [Self::probe_instance].
    /// v1's other per-instance caches cleared there (learned models, the last accepted catalog,
    /// the enrichment cache, the coordinator's live configuration) have no GOAT 2 counterpart
    /// on this probe path yet.
    async fn probe_instance_with(
        &self,
        target: &ProviderTarget,
        options: &goat2_engine_api::ProbeOptions,
    ) -> Result<ProviderProbeResult, EngineError> {
        if options.refresh_models {
            self.source()?.reload_index(options.refresh()).await;
        }
        self.probe_instance(target).await
    }

    /// v1 `checkAcpRegistryProviderStatus` (driverSnapshots.ts:207-277): inspect without
    /// installing; only a ready agent is probed, with its URL sign-in held by the coordinator for
    /// this instance (probe.ts:466-487). The row's sign-in reads as v1's driver applies it: the
    /// sign-in GOAT confirmed turns `unknown` into `authenticated`, an `unauthenticated` probe
    /// clears it (driver.ts:257-269); the setup flags follow driverSnapshots.ts:69-79.
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let source = self.source()?;
        let settings = self.settings_for(&source, target.instance_id.as_str());
        let snapshot = |inspection: &ProbeInspection| {
            checked_registry_snapshot(
                true,
                &settings,
                crate::util::now_rfc3339(),
                inspection,
                None,
                None,
                None,
            )
        };
        let not_ready = |row: ProviderProbeResult| {
            self.note_setup(target.instance_id.as_str(), false, None);
            Ok(row)
        };
        let documentation_url = match source.catalog.inspect(&settings, None).await {
            Err(error) => {
                return not_ready(snapshot(&ProbeInspection::Failed {
                    message: format!("Could not inspect ACP Registry agent: {}", error.detail),
                }));
            }
            Ok(Inspection::Ready {
                documentation_url, ..
            }) => documentation_url,
            Ok(inspection) => {
                let inspection = probe_inspection(inspection).expect("not ready");
                return not_ready(snapshot(&inspection));
            }
        };
        let launch = match self.resolve(&source, &settings, false).await {
            Ok(launch) => launch,
            Err(error) => {
                return not_ready(snapshot(&ProbeInspection::Failed {
                    message: format!("Could not inspect ACP Registry agent: {}", error.detail),
                }));
            }
        };
        let factory = launch.factory.clone();
        let instance_id = target.instance_id.as_str().to_owned();
        let turn = lock(&self.probing)
            .entry(instance_id.clone())
            .or_default()
            .clone();
        let _turn = turn.lock().await;
        // A probe that went on waiting for consent: its result once it ended, else the row it
        // showed (one probe per instance at a time).
        {
            let mut detached = lock(&self.detached);
            match detached.remove(&instance_id) {
                Some(Detached::Done {
                    status,
                    usage_epoch,
                }) => {
                    drop(detached);
                    return Ok(self.checked_row(
                        &source,
                        &settings,
                        target,
                        (*status)?,
                        documentation_url,
                        usage_epoch,
                    ));
                }
                Some(Detached::Running { abort, row }) => {
                    let shown = (*row).clone();
                    detached.insert(instance_id, Detached::Running { abort, row });
                    return Ok(shown);
                }
                None => {}
            }
        }
        // Capture usage_epoch BEFORE launching the probe so a probe that races a credential
        // change, disable, or delete cannot publish stale quota into the new account.
        let usage_epoch = source
            .usage_sink
            .get()
            .map_or(0, |sink| sink.usage_epoch(instance_id.as_str()));
        let version = factory.probe_config().registry_version.clone();
        // v1 probe.ts:466-487: the agent's URL sign-in waits for consent through the coordinator,
        // open as long as the probe itself runs (its deadline from now), unless a provider
        // sign-in of the instance runs (v1 background probes yield to it).
        let timeout =
            resolve_provider_probe_timeout("acp_registry", PROBE_TIMEOUT_MS, &instance_env(target));
        let ends = tokio::time::Instant::now() + timeout;
        let (asked_tx, asked_rx) = tokio::sync::oneshot::channel::<()>();
        let factory = if self.flows.current(&instance_id).is_some() {
            factory
        } else {
            let waiting = Arc::downgrade(&source);
            let instance_id = instance_id.clone();
            let asked = Arc::new(Mutex::new(Some(asked_tx)));
            factory.with_url_auth(Arc::new(move |action| {
                let waiting = waiting.clone();
                let instance_id = instance_id.clone();
                let ttl = ends.saturating_duration_since(tokio::time::Instant::now());
                if let Some(asked) = lock(&asked).take() {
                    let _ = asked.send(());
                }
                Box::pin(async move {
                    match waiting.upgrade() {
                        Some(source) => {
                            source
                                .coordinator
                                .request_url_authentication_within(&instance_id, action, ttl)
                                .await
                        }
                        None => false,
                    }
                })
            }))
        };
        let quota_reader = if settings.read_mini_max_code_quota {
            source.quota_http.as_ref().map(|http| {
                lock(&source.quota_readers)
                    .entry(instance_id.clone())
                    .or_insert_with(|| Arc::new(MiniMaxCodeQuotaReader::new(Arc::clone(http))))
                    .clone()
            })
        } else {
            None
        };
        let probing = target.clone();
        let mut task = tokio::spawn(async move {
            let _launch = launch;
            goat2_engine_acp::probe::probe_registry_instance_with_quota(
                &factory,
                &probing,
                quota_reader.as_deref(),
            )
            .await
        });
        // Dropped with this future (the host's probe deadline): the probe ends with it.
        let mut abort = AbortOnDrop(Some(task.abort_handle()));
        let asked = async {
            if asked_rx.await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            joined = &mut task => {
                let status = joined.map_err(|_| stopped())??;
                Ok(self.checked_row(&source, &settings, target, status, documentation_url, usage_epoch))
            }
            () = asked => {
                // Consent requested: the list shows the sign-in now (v1 publishes it on its first
                // snapshot, driverSnapshots.ts:108-120, probe.ts:478-487) and the probe goes on
                // detached; when it ends the host refreshes the instance and gets its result here.
                let row = waiting_row(&settings, version);
                let handle = abort.0.take().expect("armed");
                lock(&self.detached).insert(
                    instance_id.clone(),
                    Detached::Running { abort: handle, row: Box::new(row.clone()) },
                );
                let detached = Arc::clone(&self.detached);
                let done = Arc::downgrade(&source);
                tokio::spawn(async move {
                    let status = task.await.unwrap_or_else(|_| Err(stopped()));
                    let mut entries = lock(&detached);
                    if matches!(entries.get(&instance_id), Some(Detached::Running { .. })) {
                        entries.insert(
                            instance_id.clone(),
                            Detached::Done {
                                status: Box::new(status),
                                usage_epoch,
                            },
                        );
                        drop(entries);
                        if let Some(source) = done.upgrade() {
                            let _ = source.probe_done.send(instance_id);
                        }
                    }
                });
                Ok(row)
            }
        }
    }

    /// Without an instance: the flags of the instance probed last (the host asks per instance,
    /// [crate::providers::RegistryAgents::setup]).
    fn setup(&self) -> ProviderSetup {
        lock(&self.setup).last.clone().unwrap_or_else(not_set_up)
    }

    /// v1 auth.ts:166-176 over the methods the instance's agent advertised.
    async fn auth_methods(
        &self,
        target: &ProviderTarget,
    ) -> Result<Vec<ProviderAuthMethod>, EngineError> {
        let source = self.source()?;
        Ok(sign_in::provider_auth_methods(
            &self
                .known_methods(&source, target)
                .await
                .map_err(EngineError::Unavailable)?,
        ))
    }

    /// v1 auth.ts:234-335 in v1's flow (providerAuthFlow.ts:264-396): `starting` at once with
    /// the methods known so far; the flow's work then reads the agent's methods (:301-303),
    /// runs the chosen one (else the configured one, else the first) on a fresh agent process,
    /// keeps an env_var method's values as the instance's environment variables once the agent
    /// opened a session with them, and remembers the sign-in for the probe (driver.ts:798-812).
    /// The host refuses a disabled instance first (v1 auth.ts:238-239).
    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: tokio::sync::mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        let source = self.source()?;
        let engine = self
            .me
            .upgrade()
            .ok_or_else(|| EngineError::Unavailable("the ACP registry has stopped".into()))?;
        // A probe waiting for this instance's URL consent ends: the sign-in replaces it (v1
        // interrupts background probes for a foreground start, AcpRegistryRuntimeCoordinator.ts);
        // the host checks the instance again when the flow ends.
        if let Some(Detached::Running { abort, .. }) =
            lock(&self.detached).remove(target.instance_id.as_str())
        {
            abort.abort();
        }
        let known = lock(&self.methods)
            .get(target.instance_id.as_str())
            .map(|(_, m)| sign_in::provider_auth_methods(m))
            .unwrap_or_default();
        let target = target.clone();
        let instance = target.instance_id.clone();
        Ok(self
            .flows
            .start(&instance, known, updates, move |flow| async move {
                let settings = engine.settings_for(&source, target.instance_id.as_str());
                let advertised = engine.known_methods(&source, &target).await?;
                let listed = sign_in::provider_auth_methods(&advertised);
                flow.methods(listed.clone());
                let configured = settings.auth_method_id.clone();
                let chosen = method_id
                    .or_else(|| (!configured.is_empty()).then_some(configured))
                    .or_else(|| listed.first().map(|m| m.id.clone()));
                let method = chosen
                    .filter(|id| listed.iter().any(|m| &m.id == id))
                    .and_then(|id| advertised.into_iter().find(|m| m.id == id));
                let Some(method) = method else {
                    return Err("The provider did not advertise this sign-in method.".to_owned());
                };
                let factory = engine
                    .resolve(&source, &settings, false)
                    .await
                    .map_err(|_| PREPARE_FIRST.to_owned())?;
                let values =
                    sign_in::sign_in(&factory.factory, &target, &source.data_dir, &method, &flow)
                        .await?;
                let mut env = instance_env(&target);
                if !values.is_empty() {
                    let store = source
                        .environment_store
                        .get()
                        .ok_or("This GOAT 2 host cannot keep sign-in values.")?;
                    store.store(target.instance_id.as_str(), values.clone())?;
                    env.extend(values);
                }
                engine
                    .confirmed(&source, target.instance_id.as_str())
                    .set(&engine.binding(&source, &settings, &env), true);
                Ok(())
            }))
    }

    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        self.flows.respond(
            target.instance_id.as_str(),
            flow_id,
            interaction_id,
            response,
        )
    }

    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        self.flows.cancel(target.instance_id.as_str(), flow_id)
    }

    /// v1 auth.ts:336-363 and providerAuthFlow.ts:488-530: a running sign-in ends, the values a
    /// credentials sign-in kept leave the instance's environment, the remembered sign-in is
    /// cleared, and then the agent signs out (ACP `logout`) when it advertises it. Signing out
    /// is always possible: the first three happen whatever the agent does (v1 refuses a sign-out
    /// of an agent without ACP logout and keeps the key). The agent's logout runs on `target`,
    /// so it still sees what it signed in with; its failure is the command's error.
    async fn auth_logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        let source = self.source()?;
        let instance = target.instance_id.as_str();
        self.flows.end(instance);
        // A probe waiting for URL consent runs on the agent as it was before the sign-out (with
        // the key being removed): it ends, as for a sign-in start, and the next check is fresh.
        if let Some(Detached::Running { abort, .. }) = lock(&self.detached).remove(instance) {
            abort.abort();
        }
        let forgotten = match source.environment_store.get() {
            Some(store) => store.forget(instance),
            None => Ok(Vec::new()),
        };
        let mut env = instance_env(target);
        for name in forgotten.as_deref().unwrap_or_default() {
            env.remove(name);
        }
        let settings = self.settings_for(&source, instance);
        self.confirmed(&source, instance)
            .set(&self.binding(&source, &settings, &env), false);
        forgotten.map_err(EngineError::Unavailable)?;
        // An agent that cannot be resolved now (not installed) runs no logout.
        if let Ok(factory) = self.resolve(&source, &settings, false).await {
            sign_in::sign_out(&factory.factory, target, &source.data_dir)
                .await
                .map_err(EngineError::Unavailable)?;
        }
        let methods = lock(&self.methods)
            .get(instance)
            .map(|(_, m)| sign_in::provider_auth_methods(m));
        Ok(ProviderAuthState {
            instance_id: target.instance_id.clone(),
            phase: ProviderAuthPhase::Idle,
            flow_id: None,
            authorization_url: None,
            expires_at: None,
            message: Some("Signed out.".into()),
            methods,
            interaction: None,
            credential_owner: None,
        })
    }
}

impl RegistryAgentEngine {
    /// v1's driver over a finished check (driver.ts:257-269, driverSnapshots.ts:69-79): the
    /// advertised sign-in methods kept, the setup flags, and the sign-in GOAT confirmed.
    fn checked_row(
        &self,
        source: &SourceInner,
        settings: &RegistrySettings,
        target: &ProviderTarget,
        status: RegistryStatus,
        documentation_url: Option<String>,
        usage_epoch: u64,
    ) -> ProviderProbeResult {
        let mut row = status.provider;
        let methods = match (&status.probe, &status.error) {
            (Some(probe), _) => Some(probe.auth_methods.clone()),
            (None, Some(error)) if !error.auth_methods.is_empty() => {
                Some(error.auth_methods.clone())
            }
            _ => None,
        };
        let env = instance_env(target);
        let binding = self.binding(source, settings, &env);
        if let Some(methods) = &methods {
            lock(&self.methods).insert(
                target.instance_id.as_str().to_owned(),
                (binding.clone(), methods.clone()),
            );
        }
        // v1 driverSnapshots.ts:72-78: a probe session needs advertised methods; a failed one
        // needs a configured agent id (or local command path).
        let configured = if settings.source == Source::Local {
            !settings.command_path.trim().is_empty()
        } else {
            !self.agent_id.is_empty()
        };
        self.note_setup(
            target.instance_id.as_str(),
            row.installed
                && match &status.probe {
                    Some(probe) => !probe.auth_methods.is_empty(),
                    None => configured,
                },
            documentation_url,
        );
        let confirmed = self.confirmed(source, target.instance_id.as_str());
        match row.auth.status {
            ServerProviderAuthStatus::Unauthenticated => confirmed.set(&binding, false),
            ServerProviderAuthStatus::Unknown
                if row.installed
                    && row.status != ServerProviderState::Disabled
                    && confirmed.get(&binding) =>
            {
                row.auth.status = ServerProviderAuthStatus::Authenticated;
            }
            _ => {}
        }
        if let Some(sink) = source.usage_sink.get() {
            match status.usage {
                Some(QuotaReading::Reading(limits)) => {
                    sink.record(
                        usage_epoch,
                        minimax_usage_snapshot(&target.instance_id, limits),
                    );
                }
                Some(QuotaReading::SignedOut) => {
                    sink.clear(target.instance_id.as_str(), usage_epoch);
                }
                Some(QuotaReading::KeepLast) | None => {}
            }
        }
        row
    }

    fn note_setup(
        &self,
        instance_id: &str,
        can_authenticate: bool,
        documentation_url: Option<String>,
    ) {
        let flags = ProviderSetup {
            can_authenticate,
            can_install: false,
            documentation_url,
        };
        let mut setup = lock(&self.setup);
        setup
            .per_instance
            .insert(instance_id.to_owned(), flags.clone());
        setup.last = Some(flags);
    }
}

/// A registry agent's session with the launch it started from: the launch (and its temp folder
/// lease) stays until the session is dropped.
struct OnLaunch {
    session: Box<dyn EngineSession>,
    _launch: Arc<RegistryAgentFactory>,
}

#[async_trait]
impl EngineSession for OnLaunch {
    fn live_capabilities(&self) -> Option<goat2_contracts::ProviderCapabilities> {
        self.session.live_capabilities()
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.session.start_turn(inputs, settings).await
    }
    fn send_gate_support(&self) -> bool {
        self.session.send_gate_support()
    }
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.session.start_turn_gated(inputs, settings, gate).await
    }
    async fn start_continuation_gated(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.session
            .start_continuation_gated(key, inputs, settings, gate)
            .await
    }
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        self.session.steer(turn_id, inputs).await
    }
    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.session.start_continuation(key, inputs, settings).await
    }
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.session.interrupt(turn_id).await
    }
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        self.session.answer_request(key, answer).await
    }
    async fn withdraw_memory(
        &self,
        replacement: Option<goat2_engine_api::Instructions>,
    ) -> Result<(), EngineError> {
        self.session.withdraw_memory(replacement).await
    }
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        self.session.set_config(settings).await
    }
    async fn read_item(&self, locator: &EngineItemLocator) -> Result<TurnItem, EngineError> {
        self.session.read_item(locator).await
    }
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        self.session.read_subagent_detail(item_id).await
    }
    fn group_rss_bytes(&self) -> Option<u64> {
        self.session.group_rss_bytes()
    }
    fn uses_os_group_rss(&self) -> bool {
        self.session.uses_os_group_rss()
    }
    fn process_group_id(&self) -> Option<i32> {
        self.session.process_group_id()
    }
    fn is_exited(&self) -> bool {
        self.session.is_exited()
    }
    async fn shutdown(&self) {
        self.session.shutdown().await
    }
}

/// A probe of one instance that went on after it asked for the person's consent.
enum Detached {
    Running {
        abort: tokio::task::AbortHandle,
        /// What the list shows meanwhile.
        row: Box<ProviderProbeResult>,
    },
    Done {
        status: Box<Result<RegistryStatus, EngineError>>,
        usage_epoch: u64,
    },
}

/// Aborts the task unless taken.
struct AbortOnDrop(Option<tokio::task::AbortHandle>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

fn stopped() -> EngineError {
    EngineError::Unavailable("The status check stopped.".into())
}

/// v1 probe.ts:72 `PROBE_TIMEOUT_MS`.
const PROBE_TIMEOUT_MS: u64 = 60_000;

/// The row of a ready agent whose probe waits for the person's sign-in consent: v1's
/// checking snapshot (driverSnapshots.ts:122-137), with the install it found. The host puts the
/// waiting sign-in on it as `auth.action`.
fn waiting_row(settings: &RegistrySettings, version: Option<String>) -> ProviderProbeResult {
    let mut row = checked_registry_snapshot(
        true,
        settings,
        crate::util::now_rfc3339(),
        &ProbeInspection::Ready { version },
        None,
        None,
        None,
    );
    row.status = ServerProviderState::Warning;
    row.message = Some("Checking ACP Registry agent readiness...".into());
    row
}

/// Every ACP factory the host builds: the flavor, its probe settings and the attachment lookup
/// (only saved `blobs/<name>` files of the thread). `AcpEngineFactory::new` locates the MCP bridge.
fn host_factory(
    data_dir: &Path,
    flavor: Arc<dyn AcpFlavor>,
    probe: ProbeConfig,
) -> AcpEngineFactory {
    AcpEngineFactory::new(flavor)
        .with_attachment_resolver(attachment_resolver(data_dir))
        .with_probe_config(probe)
}

fn attachment_resolver(data_dir: &Path) -> AttachmentResolver {
    let threads = data_dir.join("threads");
    Arc::new(move |thread_id, attachment| {
        super::codex::attachment_path(&threads, thread_id, attachment)
    })
}

/// The host's environment as the driver's lookups read it (names and values that are UTF-8).
fn host_environment() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// v1 suppresses Antigravity's browser during sign-in with a Node helper that prints the URL for
/// GOAT (antigravityAuthSupport.ts:382-396, there Electron-as-Node). GOAT 2's host is not Node:
/// `node` on the host's PATH runs the helper. Without it the variable is empty and the runtime opens
/// the sign-in page in the system browser itself.
fn sign_in_browser_command(env: &BTreeMap<String, String>) -> String {
    resolve_executable(Path::new("node"), None, env)
        .and_then(|node| browser_command(&node.to_string_lossy(), cfg!(windows)).ok())
        .unwrap_or_default()
}

/// Created private before a runtime writes credentials into it; a failure only loses the mode
/// here (the profile preparation reports a folder it cannot create).
fn private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir);
    }
    #[cfg(not(unix))]
    let _ = std::fs::create_dir_all(dir);
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    // Copy in a child so a concurrent fork cannot inherit a writable handle to the executable.
    fn write_test_script(path: &std::path::Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let source = path.with_extension("src");
        std::fs::write(&source, body).unwrap();
        let status = std::process::Command::new("cp")
            .arg(&source)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    use super::*;
    use goat2_contracts::{BlobRef, ChatAttachment, ChatAttachmentType, ThreadId};
    use goat2_engine_api::EngineFactory;

    /// P0-01.8: a registry agent's session wrapper passes the host's turn gate through to the ACP
    /// session and reports its support (otherwise the gate would be dropped, failing open).
    #[tokio::test]
    async fn on_launch_forwards_the_send_gate() {
        struct Open;
        #[async_trait]
        impl SendGate for Open {
            async fn acquire(
                &self,
            ) -> Result<goat2_engine_api::SendPermit, goat2_engine_api::SendRefused> {
                Ok(goat2_engine_api::SendPermit::new(()))
            }
        }
        struct Recording(Arc<Mutex<Vec<&'static str>>>);
        #[async_trait]
        impl EngineSession for Recording {
            async fn start_turn(&self, _: Vec<EngineInput>, _: &TurnSettings) -> TurnStartResult {
                self.0.lock().unwrap().push("start_turn");
                TurnStartResult::Declined {
                    reason: String::new(),
                }
            }
            fn send_gate_support(&self) -> bool {
                true
            }
            async fn start_turn_gated(
                &self,
                _: Vec<EngineInput>,
                _: &TurnSettings,
                gate: Option<Arc<dyn SendGate>>,
            ) -> TurnStartResult {
                self.0.lock().unwrap().push(if gate.is_some() {
                    "start_turn_gated with gate"
                } else {
                    "start_turn_gated without gate"
                });
                TurnStartResult::Declined {
                    reason: String::new(),
                }
            }
            async fn start_continuation_gated(
                &self,
                _: &str,
                _: Vec<EngineInput>,
                _: &TurnSettings,
                gate: Option<Arc<dyn SendGate>>,
            ) -> TurnStartResult {
                self.0.lock().unwrap().push(if gate.is_some() {
                    "continuation with gate"
                } else {
                    "continuation without gate"
                });
                TurnStartResult::Declined {
                    reason: String::new(),
                }
            }
            async fn steer(&self, _: &str, _: Vec<EngineInput>) -> SteerResult {
                SteerResult::Declined {
                    reason: String::new(),
                }
            }
            async fn interrupt(&self, _: &str) -> Result<(), EngineError> {
                Ok(())
            }
            async fn answer_request(&self, _: &str, _: RequestAnswer) -> Result<(), EngineError> {
                Ok(())
            }
            async fn shutdown(&self) {}
        }
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let session = OnLaunch {
            session: Box::new(Recording(Arc::clone(&calls))),
            _launch: Arc::new(RegistryAgentFactory {
                factory: grok_factory(dir.path(), None),
                runtime_temp: None,
            }),
        };
        assert!(session.send_gate_support());
        let settings = TurnSettings::new(
            goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::new("registry"),
                model: "m".into(),
                options: None,
            },
            goat2_contracts::RuntimeMode::FullAccess,
        );
        let gate: Arc<dyn SendGate> = Arc::new(Open);
        session
            .start_turn_gated(Vec::new(), &settings, Some(Arc::clone(&gate)))
            .await;
        session
            .start_continuation_gated("wake", Vec::new(), &settings, Some(gate))
            .await;
        assert_eq!(
            *calls.lock().unwrap(),
            vec!["start_turn_gated with gate", "continuation with gate"]
        );
    }

    fn attachment(path: &str) -> ChatAttachment {
        ChatAttachment {
            kind: ChatAttachmentType::Image,
            id: "a".into(),
            name: "a.png".into(),
            mime_type: "image/png".into(),
            size_bytes: 1,
            blob: Some(BlobRef {
                path: path.into(),
                size_bytes: 1,
            }),
        }
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// Only a GOAT 2 data dir directly in the person's home adopts that person's GOAT 1
    /// Antigravity sign-in: a test's or a custom data dir never reads the real GOAT 1 profile.
    #[test]
    fn goat1_sign_in_homes_are_only_for_a_goat2_home_in_the_persons_home() {
        let home = Path::new("/u/me");
        for adopting in ["/u/me/.goat2", "/u/me/.goat2-dev", "/u/me/.goat2/"] {
            assert_eq!(
                goat1_sign_in_homes(Path::new(adopting), Some(home), None).first(),
                Some(&home.join(".goat")),
                "{adopting}"
            );
        }
        assert_eq!(
            goat1_sign_in_homes(Path::new("/u/me/.goat2"), Some(home), Some("/srv/goat")).first(),
            Some(&PathBuf::from("/srv/goat"))
        );
        for other in [
            "/tmp/.tmpX/data",
            "/u/me/goat2",
            "/u/me/x/.goat2",
            "/u/other/.goat2",
            "/u/me/.goat",
        ] {
            assert_eq!(
                goat1_sign_in_homes(Path::new(other), Some(home), Some("/srv/goat")),
                Vec::<PathBuf>::new(),
                "{other}"
            );
        }
        assert!(goat1_sign_in_homes(Path::new("/u/me/.goat2"), None, None).is_empty());
    }

    #[test]
    fn antigravity_runs_in_goat2s_own_profile() {
        let dir = tempfile::tempdir().unwrap();
        let factory = antigravity_factory(dir.path(), Some(Path::new("/goat2-no/agy")));
        let profile = antigravity_profile(dir.path());
        assert!(profile.starts_with(dir.path().join("providers/antigravity")));
        let settings = std::fs::read_to_string(profile.join("antigravity-acp/settings.json"))
            .expect("the profile names the sign-in method");
        assert!(settings.contains("oauth-personal"), "{settings}");
        #[cfg(unix)]
        assert_eq!(mode(&profile), 0o700);
        // The configured program reaches the probe as the instance's binary.
        assert_eq!(
            factory
                .probe_config()
                .launch
                .as_ref()
                .and_then(|l| l.binary.clone()),
            Some(PathBuf::from("/goat2-no/agy"))
        );
        assert!(
            antigravity_factory(dir.path(), None)
                .probe_config()
                .launch
                .is_none()
        );
    }

    #[tokio::test]
    async fn the_configured_programs_reach_the_probes() {
        let dir = tempfile::tempdir().unwrap();
        let missing = |driver: &str| PathBuf::from(format!("/goat2-no/{driver}"));
        for (driver, factory) in acp_factories(
            dir.path(),
            Some(&missing(GROK)),
            Some(&missing(FX)),
            Some(&missing("agy")),
        ) {
            let result = factory.probe().await.unwrap();
            assert!(!result.installed, "{driver}: {result:?}");
        }
    }

    /// An Antigravity catalog check that ended reaches the host's probe changes, which refresh
    /// that instance (the same stream as registry probes that waited for consent).
    #[cfg(unix)]
    #[tokio::test]
    async fn an_antigravity_row_change_reaches_the_probe_changes() {
        use futures_util::StreamExt;
        use goat2_engine_acp::wire::SessionSetup;
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("agy");
        write_test_script(&agent, "#!/bin/sh\nexit 0\n");
        let source = RegistrySource::new(dir.path()).unwrap();
        let mut changes = std::pin::pin!(source.probe_changes());
        let factory = antigravity_factory(dir.path(), Some(&agent));
        let accounts = factory.flavor().antigravity_accounts().unwrap();
        let profile = factory.flavor().account_profile();
        accounts.session_started(&profile, &SessionSetup::default(), false, Some("1.6.0"));
        accounts.set_commands(
            &profile,
            "antigravity-work",
            &[serde_json::json!({"name":"compact"})],
        );
        let id = tokio::time::timeout(std::time::Duration::from_secs(5), changes.next())
            .await
            .unwrap();
        assert_eq!(id.as_deref(), Some("antigravity-work"));
        assert_eq!(accounts.commands(&profile)[0].name, "compact");
        assert_eq!(
            factory.probe().await.unwrap().slash_commands.unwrap()[0].name,
            "compact"
        );
        accounts.set_commands(&profile, "antigravity-work", &[]);
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(5), changes.next())
                .await
                .unwrap()
                .as_deref(),
            Some("antigravity-work")
        );
        assert!(accounts.commands(&profile).is_empty());
        assert!(
            factory
                .probe()
                .await
                .unwrap()
                .slash_commands
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            factory.probe_config().antigravity_managed,
            Some(managed_directory(dir.path()))
        );
    }

    #[test]
    fn attachments_resolve_only_to_saved_blobs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("threads/t1/blobs")).unwrap();
        std::fs::write(dir.path().join("threads/t1/blobs/a.png"), b"png").unwrap();
        let resolve = attachment_resolver(dir.path());
        let t1 = ThreadId::new("t1");
        assert_eq!(
            resolve(&t1, &attachment("blobs/a.png")),
            Some(dir.path().join("threads/t1/blobs/a.png"))
        );
        assert_eq!(resolve(&t1, &attachment("../secret")), None);
    }

    /// A local registry agent resolves through the catalog without the network.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_registry_agent_factory_is_built_from_the_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("my-agent");
        write_test_script(&agent, "#!/bin/sh\nexit 0\n");
        let catalog = registry_catalog(dir.path()).unwrap();
        let settings = RegistrySettings {
            source: goat2_engine_acp::registry::settings::Source::Local,
            command_path: agent.to_string_lossy().into_owned(),
            ..RegistrySettings::default()
        };
        let built = registry_agent_factory(&catalog, dir.path(), &settings, dir.path(), false)
            .await
            .unwrap();
        assert_eq!(built.factory.flavor().driver(), "acpRegistry");
        assert_eq!(
            built.factory.capabilities(),
            built.factory.flavor().capabilities()
        );
        assert_eq!(
            built.factory.probe_config().registry.as_ref(),
            Some(&settings)
        );
        assert_eq!(registry_agent_settings("devin").agent_id, "devin");
    }

    /// The registry index served from memory: swappable, counting fetches.
    struct CountingIndex {
        body: Mutex<String>,
        fetches: std::sync::atomic::AtomicUsize,
    }
    struct SharedIndex(Arc<CountingIndex>);
    #[async_trait]
    impl RegistryFetch for SharedIndex {
        async fn fetch(&self, _url: &str) -> Result<Vec<u8>, String> {
            self.0
                .fetches
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(lock(&self.0.body).clone().into_bytes())
        }
    }
    struct Offline;
    #[async_trait]
    impl ArchiveDownload for Offline {
        async fn open(
            &self,
            _url: &str,
        ) -> Result<goat2_engine_acp::registry::install::ByteStream, String> {
            Err("offline".into())
        }
    }

    /// Review of b4bc3af362 (LOW 4), v1 driver.ts:842-853 `invalidateCaches` ->
    /// `catalog.invalidateIndex()`: a probe with `refresh_models` reloads the registry index, so
    /// Refresh shows a changed index; a default probe keeps the cached one; the probes of one
    /// refresh share one reload, also when one starts after another's reload ended (the flake
    /// a pool reviewer saw under load: the first probe's reload ended without yielding, and the
    /// second fetched again, 4 fetches for 3); a later refresh reloads again.
    #[tokio::test]
    async fn a_model_refresh_reloads_the_registry_index_once() {
        use goat2_engine_api::ProbeOptions;
        use std::sync::atomic::Ordering::SeqCst;
        let dir = tempfile::tempdir().unwrap();
        let agent = |version: &str| {
            serde_json::json!({"version": "1.0.0", "agents": [{"id": "example-agent", "name": "Example",
                "version": version, "description": "test", "authors": ["Example"],
                "distribution": {"npx": {"package": format!("@example/acp@{version}")}}}]})
            .to_string()
        };
        let index = Arc::new(CountingIndex {
            body: Mutex::new(agent("1.0.0")),
            fetches: Default::default(),
        });
        let source = RegistrySource::with_transports(
            dir.path(),
            CatalogOptions {
                registry_url: Some("https://registry.test/registry.json".into()),
                ..CatalogOptions::under(dir.path())
            },
            Arc::new(SharedIndex(Arc::clone(&index))),
            Arc::new(Offline),
            HostContext {
                environment: BTreeMap::new(),
                ..HostContext::current()
            },
        );
        let engine = source.factory("example-agent");
        let target = |id: &str| ProviderTarget {
            instance_id: id.into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let plain = ProbeOptions::default();
        // Each `refresh()` is one refresh request, as one `refresh_providers` command.
        let refresh = || ProbeOptions::default().with_refresh_models(true);
        let first = engine
            .probe_instance_with(&target("a"), &plain)
            .await
            .unwrap();
        assert_eq!(index.fetches.load(SeqCst), 1);
        *lock(&index.body) = serde_json::json!({"version": "1.0.0", "agents": []}).to_string();
        let cached = engine
            .probe_instance_with(&target("a"), &plain)
            .await
            .unwrap();
        assert_eq!(
            index.fetches.load(SeqCst),
            1,
            "a default probe keeps the cached index"
        );
        assert_eq!(cached.message, first.message);
        let refreshed = engine
            .probe_instance_with(&target("a"), &refresh())
            .await
            .unwrap();
        assert_eq!(index.fetches.load(SeqCst), 2, "a refresh reloads the index");
        assert_ne!(refreshed.message, first.message, "{refreshed:?}");
        // Instances probed by one refresh share one reload: two at once, and one that starts
        // after that reload ended (the order the flake hit by chance).
        *lock(&index.body) = agent("1.0.0");
        let reload = refresh();
        let (ta, tb) = (target("a"), target("b"));
        let (a, b) = tokio::join!(
            engine.probe_instance_with(&ta, &reload),
            engine.probe_instance_with(&tb, &reload),
        );
        assert_eq!(index.fetches.load(SeqCst), 3);
        assert_eq!(a.unwrap().message, first.message);
        assert_eq!(b.unwrap().message, first.message);
        let c = engine
            .probe_instance_with(&target("c"), &reload.clone())
            .await
            .unwrap();
        assert_eq!(
            index.fetches.load(SeqCst),
            3,
            "a probe of the same refresh after its reload ended shares it"
        );
        assert_eq!(c.message, first.message);
        // A later refresh reloads again.
        *lock(&index.body) = serde_json::json!({"version": "1.0.0", "agents": []}).to_string();
        let later = engine
            .probe_instance_with(&target("a"), &refresh())
            .await
            .unwrap();
        assert_eq!(
            index.fetches.load(SeqCst),
            4,
            "a later refresh reloads the index"
        );
        assert_eq!(later.message, refreshed.message);
    }

    /// A registry source on the in-memory index, its agent list as served.
    fn counting_source(
        dir: &Path,
        agents: serde_json::Value,
    ) -> (RegistrySource, Arc<CountingIndex>) {
        let index = Arc::new(CountingIndex {
            body: Mutex::new(serde_json::json!({"version": "1.0.0", "agents": agents}).to_string()),
            fetches: Default::default(),
        });
        let source = RegistrySource::with_transports(
            dir,
            CatalogOptions {
                registry_url: Some("https://registry.test/registry.json".into()),
                ..CatalogOptions::under(dir)
            },
            Arc::new(SharedIndex(Arc::clone(&index))),
            Arc::new(Offline),
            HostContext {
                environment: BTreeMap::new(),
                ..HostContext::current()
            },
        );
        (source, index)
    }

    fn listed_agent(id: &str, version: &str) -> serde_json::Value {
        serde_json::json!({"id": id, "name": id, "version": version, "description": "test",
            "authors": ["Example"], "distribution": {"npx": {"package": format!("@example/{id}@{version}")}}})
    }

    /// Review P2 of b445d5ca361 (pool lanes cc-01 and cc-02): refreshes may overlap, so a probe
    /// of refresh A that runs after refresh B reloaded (order A, B, A) shares A's reload instead
    /// of fetching again; a new refresh still fetches.
    #[tokio::test]
    async fn overlapping_refreshes_each_reload_the_index_once() {
        use goat2_engine_api::ProbeOptions;
        use std::sync::atomic::Ordering::SeqCst;
        let dir = tempfile::tempdir().unwrap();
        let (source, index) = counting_source(
            dir.path(),
            serde_json::json!([listed_agent("example-agent", "1.0.0")]),
        );
        let refresh_a = ProbeOptions::default().with_refresh_models(true);
        let refresh_b = ProbeOptions::default().with_refresh_models(true);
        assert_ne!(refresh_a.refresh(), refresh_b.refresh());
        source.inner.reload_index(refresh_a.refresh()).await;
        assert_eq!(index.fetches.load(SeqCst), 1);
        source.inner.reload_index(refresh_b.refresh()).await;
        assert_eq!(index.fetches.load(SeqCst), 2);
        source.inner.reload_index(refresh_a.refresh()).await;
        assert_eq!(
            index.fetches.load(SeqCst),
            2,
            "refresh A already reloaded the index"
        );
        source.inner.reload_index(refresh_b.refresh()).await;
        assert_eq!(index.fetches.load(SeqCst), 2);
        let refresh_c = ProbeOptions::default().with_refresh_models(true);
        source.inner.reload_index(refresh_c.refresh()).await;
        assert_eq!(index.fetches.load(SeqCst), 3, "a new refresh reloads");
    }

    /// Review P2 of b445d5ca361: a probe cancelled while its reload drops the agents' resolved
    /// launches does not leave the rest stale; a probe of the same refresh finishes them.
    #[tokio::test]
    async fn a_cancelled_reload_still_invalidates_every_agent() {
        use goat2_engine_api::ProbeOptions;
        use std::sync::atomic::Ordering::SeqCst;
        let dir = tempfile::tempdir().unwrap();
        let (source, index) = counting_source(
            dir.path(),
            serde_json::json!([
                listed_agent("agent-one", "1.0.0"),
                listed_agent("agent-two", "1.0.0")
            ]),
        );
        let engines = [source.factory("agent-one"), source.factory("agent-two")];
        let plain = ProbeOptions::default();
        let target = ProviderTarget {
            instance_id: "a".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        engines[0]
            .probe_instance_with(&target, &plain)
            .await
            .unwrap();
        assert_eq!(index.fetches.load(SeqCst), 1);
        // Each agent holds state an index change drops (its advertised sign-in methods).
        for engine in &engines {
            lock(&engine.methods).insert("a".into(), ("binding".into(), Vec::new()));
        }
        *lock(&index.body) = serde_json::json!({"version": "1.0.0", "agents": [
            listed_agent("agent-one", "2.0.0"), listed_agent("agent-two", "2.0.0")]})
        .to_string();
        let refresh = ProbeOptions::default().with_refresh_models(true);
        let gate = &source.inner.invalidation_gate;
        let held = gate.gate.lock().await;
        {
            let mut first = std::pin::pin!(source.inner.reload_index(refresh.refresh()));
            tokio::select! {
                biased;
                () = gate.entered.notified() => {}
                () = &mut first => panic!("the reload passed the held gate"),
            }
            // The probe is cancelled inside the first invalidation.
        }
        drop(held);
        source.inner.reload_index(refresh.refresh()).await;
        assert_eq!(index.fetches.load(SeqCst), 2, "one fetch for the refresh");
        for engine in &engines {
            assert!(
                lock(&engine.methods).is_empty(),
                "{} kept what the old index resolved",
                engine.agent_id()
            );
        }
    }

    #[tokio::test]
    async fn grok_factory_enables_in_app_api_key_auth() {
        let dir = tempfile::tempdir().unwrap();
        let factory = grok_factory(dir.path(), Some(Path::new("/goat2-no/grok")));
        assert!(factory.setup().can_authenticate);
        let target = ProviderTarget {
            instance_id: "grok".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let methods = factory.auth_methods(&target).await.unwrap();
        assert_eq!(methods.len(), 3);
        assert_eq!(methods[0].id, "api-key");
        assert_eq!(methods[1].id, "grok-unified-oauth");
        assert_eq!(methods[2].id, "grok-legacy-sub-oauth");

        // Per-instance stored key isolation: saving a key for "grok" must not leak into "grok-2".
        let auth = factory.flavor().grok_auth().expect("grok auth");
        auth.save_key("grok", "xai-key-default").unwrap();
        auth.save_key("grok-2", "xai-key-second").unwrap();
        let make_spec = |id: &str| SessionSpec {
            host_generation: 0,
            process_generation: 0,
            ..SessionSpec::new(
                "t".into(),
                goat2_contracts::EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: id.into(),
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: id.into(),
                        model: "default".into(),
                        options: None,
                    },
                    runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
                    cwd: dir.path().display().to_string(),
                },
                goat2_engine_api::McpEndpoint {
                    url: String::new(),
                    bearer_token: String::new(),
                },
            )
        };
        let target_2 = ProviderTarget {
            instance_id: "grok-2".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let target_3 = ProviderTarget {
            instance_id: "grok-3".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let cmd_default = factory
            .for_target(Some(&target))
            .unwrap()
            .flavor()
            .launch(&make_spec("grok"))
            .unwrap();
        let cmd_second = factory
            .for_target(Some(&target_2))
            .unwrap()
            .flavor()
            .launch(&make_spec("grok-2"))
            .unwrap();
        let cmd_third = factory
            .for_target(Some(&target_3))
            .unwrap()
            .flavor()
            .launch(&make_spec("grok-3"))
            .unwrap();
        fn key_in(cmd: &LaunchCommand) -> Option<&str> {
            cmd.env
                .iter()
                .rev()
                .find(|(k, _)| k == "XAI_API_KEY")
                .map(|(_, v)| v.as_str())
        }
        assert_eq!(key_in(&cmd_default), Some("xai-key-default"));
        assert_eq!(key_in(&cmd_second), Some("xai-key-second"));
        assert_eq!(key_in(&cmd_third), None);
    }

    #[tokio::test]
    async fn antigravity_factory_wires_all_four_auth_modes_and_dynamic_updates() {
        let dir = tempfile::tempdir().unwrap();
        let auth = AntigravityAuthConfig {
            auth_method: AntigravityAuthMethod::OauthBusiness,
            api_key: String::new(),
            gcp_project: "corp-proj".into(),
            gcp_location: "us-central1".into(),
        };
        let _explicit =
            antigravity_factory_with_auth(dir.path(), Some(Path::new("/goat2-no/agy")), auth);
        let profile = antigravity_profile(dir.path());
        let settings =
            std::fs::read_to_string(profile.join("antigravity-acp/settings.json")).unwrap();
        assert!(settings.contains("oauth-business"), "{settings}");
        assert!(settings.contains("corp-proj"), "{settings}");
        assert!(settings.contains("us-central1"), "{settings}");

        // Dynamic config updates reach an already-built antigravity_factory via for_target.
        let dir2 = tempfile::tempdir().unwrap();
        let factory = antigravity_factory(dir2.path(), Some(Path::new("/goat2-no/agy")));
        let config = BTreeMap::from([
            ("authMethod".to_owned(), "gemini-api-key".to_owned()),
            ("apiKey".to_owned(), "AIza-dynamic-key".to_owned()),
        ]);
        update_antigravity_auth(dir2.path(), ANTIGRAVITY, &config);
        let target = ProviderTarget {
            instance_id: ANTIGRAVITY.into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let methods = factory.auth_methods(&target).await.unwrap();
        assert_eq!(methods[0].id, "gemini-api-key");
        let dynamic_settings = std::fs::read_to_string(
            antigravity_profile(dir2.path()).join("antigravity-acp/settings.json"),
        )
        .unwrap();
        assert!(
            dynamic_settings.contains("gemini-api-key"),
            "{dynamic_settings}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn local_presets_and_custom_local_acp_commands_wire_end_to_end() {
        // 1. Built-in presets map cleanly via registry_agent_settings and *_from_config.
        let omp = registry_agent_settings("omp");
        assert_eq!(omp.source, Source::Local);
        assert_eq!(omp.command_path, "omp");
        assert_eq!(omp.command_args, ["acp", "--approval-mode", "always-ask"]);

        let minimax = registry_agent_settings_from_config(
            Some("minimax-code"),
            &BTreeMap::from([("readMiniMaxCodeQuota".to_owned(), "true".to_owned())]),
        );
        assert_eq!(minimax.source, Source::Local);
        assert_eq!(minimax.command_path, "mcode");
        assert_eq!(minimax.command_args, ["acp"]);
        assert!(minimax.is_minimax_code());
        assert!(minimax.read_mini_max_code_quota);

        // 2. Custom local ACP command (no acpAgentId) resolves and probes end-to-end without network.
        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("custom-local-acp");
        write_test_script(
            &agent,
            r#"#!/usr/bin/env python3
import json, sys

if sys.argv[1:] != ["acp", "--mode", "fast"]:
    sys.exit(2)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if req_id is None:
        continue
    if method == "initialize":
        result = {
            "protocolVersion": 1,
            "agentCapabilities": {},
            "agentInfo": {"name": "custom", "version": "0.1.0"},
            "authMethods": [],
        }
    elif method == "session/new":
        result = {"sessionId": "local-s1"}
    elif method == "session/delete":
        result = {}
    else:
        continue
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": result}) + "\n")
    sys.stdout.flush()
"#,
        );

        let (source, _index) = counting_source(dir.path(), serde_json::json!([]));
        let config = BTreeMap::from([
            ("source".to_owned(), "local".to_owned()),
            (
                "commandPath".to_owned(),
                agent.to_string_lossy().into_owned(),
            ),
            ("commandArgs".to_owned(), "acp --mode fast".to_owned()),
            ("authMethodId".to_owned(), "local-auth".to_owned()),
            ("distribution".to_owned(), "binary".to_owned()),
        ]);
        let parsed = registry_agent_settings_from_config(None, &config);
        assert_eq!(parsed.source, Source::Local);
        assert_eq!(parsed.command_args, ["acp", "--mode", "fast"]);
        assert_eq!(parsed.auth_method_id, "local-auth");
        assert_eq!(parsed.distribution, DistributionPreference::Binary);

        let engine = source
            .factory_for_instance("my-local", None, &config)
            .expect("local engine");
        let target = ProviderTarget {
            instance_id: "my-local".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let probed = engine.probe_instance(&target).await.unwrap();
        assert!(probed.installed, "{probed:?}");
        assert_eq!(probed.status, ServerProviderState::Ready, "{probed:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn listed_session_pages_stay_with_their_instance_and_launch() {
        let dir = tempfile::tempdir().unwrap();
        let python = std::process::Command::new("sh")
            .args(["-c", "command -v python3"])
            .output()
            .unwrap();
        let python = String::from_utf8(python.stdout).unwrap();
        let agent = dir.path().join("listing-acp");
        // Lists 300 sessions named after its --name; any cursor it did not hand out is an error.
        write_test_script(
            &agent,
            &format!(
                r#"#!{python}
import json, sys
name = sys.argv[sys.argv.index("--name") + 1]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if req_id is None:
        continue
    reply = {{"jsonrpc": "2.0", "id": req_id}}
    if method == "initialize":
        reply["result"] = {{"protocolVersion": 1, "agentCapabilities": {{"sessionCapabilities": {{"list": {{}}}}}}, "authMethods": []}}
    elif method == "session/list":
        if (msg.get("params") or {{}}).get("cursor") is None:
            reply["result"] = {{"sessions": [{{"sessionId": "%s-%d" % (name, i), "cwd": msg["params"]["cwd"]}} for i in range(300)]}}
        else:
            reply["error"] = {{"code": -32602, "message": "unknown cursor"}}
    else:
        reply["result"] = {{}}
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()
"#,
                python = python.trim()
            ),
        );
        let config = |name: &str| {
            BTreeMap::from([
                ("source".to_owned(), "local".to_owned()),
                (
                    "commandPath".to_owned(),
                    agent.to_string_lossy().into_owned(),
                ),
                ("commandArgs".to_owned(), format!("acp --name {name}")),
            ])
        };
        let target = |id: &str| ProviderTarget {
            instance_id: id.into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let (source, _index) = counting_source(dir.path(), serde_json::json!([]));
        let engine = source
            .factory_for_instance("inst-a", None, &config("a"))
            .expect("local engine");
        source.factory_for_instance("inst-b", None, &config("b"));
        let cwd = dir.path();

        let page = engine
            .list_sessions(&target("inst-a"), cwd, None)
            .await
            .unwrap();
        assert_eq!(page.sessions.len(), 256);
        assert_eq!(page.sessions[0].session_id, "a-0");
        let token = page.next_cursor.unwrap();
        let rest = engine
            .list_sessions(&target("inst-a"), cwd, Some(&token))
            .await
            .unwrap();
        assert_eq!(rest.sessions[0].session_id, "a-256");

        // The same engine serving another instance never reads instance A's pages, even once B
        // holds pages of its own: the token reaches B's agent as a cursor it does not know.
        let first_b = engine
            .list_sessions(&target("inst-b"), cwd, None)
            .await
            .unwrap();
        assert_eq!(first_b.sessions[0].session_id, "b-0");
        assert_ne!(first_b.next_cursor.as_deref(), Some(token.as_str()));
        let other = engine
            .list_sessions(&target("inst-b"), cwd, Some(&token))
            .await;
        assert!(
            matches!(&other, Err(ListSessionsError::Agent(detail)) if detail.contains("unknown cursor")),
            "{other:?}"
        );

        // Instance A under other settings starts over: its old token is not served, even once
        // the new store holds pages.
        source.factory_for_instance("inst-a", None, &config("a2"));
        let restarted = engine
            .list_sessions(&target("inst-a"), cwd, None)
            .await
            .unwrap();
        assert_eq!(restarted.sessions[0].session_id, "a2-0");
        let changed = engine
            .list_sessions(&target("inst-a"), cwd, Some(&token))
            .await;
        assert!(
            matches!(&changed, Err(ListSessionsError::Agent(detail)) if detail.contains("unknown cursor")),
            "{changed:?}"
        );

        // A deleted instance's pages are forgotten.
        let page = engine
            .list_sessions(&target("inst-b"), cwd, None)
            .await
            .unwrap();
        engine.clear_deleted_instance("inst-b");
        let gone = engine
            .list_sessions(&target("inst-b"), cwd, page.next_cursor.as_deref())
            .await;
        assert!(matches!(gone, Err(ListSessionsError::Agent(_))), "{gone:?}");
    }

    #[test]
    fn checked_row_forwards_minimax_usage_to_sink_and_clears_on_sign_out() {
        use goat2_engine_acp::probe::minimax::UsageWindow;

        #[derive(Default)]
        struct RecordingSink {
            epoch: u64,
            recorded: Mutex<Vec<(u64, goat2_contracts::ProviderUsageSnapshot)>>,
            cleared: Mutex<Vec<(String, u64)>>,
        }
        impl RegistryUsageSink for RecordingSink {
            fn usage_epoch(&self, _instance_id: &str) -> u64 {
                self.epoch
            }
            fn record(&self, epoch: u64, usage: goat2_contracts::ProviderUsageSnapshot) {
                self.recorded.lock().unwrap().push((epoch, usage));
            }
            fn clear(&self, instance_id: &str, epoch: u64) {
                self.cleared
                    .lock()
                    .unwrap()
                    .push((instance_id.to_owned(), epoch));
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let (source, _index) = counting_source(dir.path(), serde_json::json!([]));
        let sink = Arc::new(RecordingSink {
            epoch: 7,
            ..Default::default()
        });
        source.set_usage_sink(sink.clone());

        let engine = source.factory("minimax-code");
        let settings = RegistrySettings {
            source: Source::Local,
            command_path: "mcode".into(),
            command_args: vec!["acp".into()],
            read_mini_max_code_quota: true,
            ..RegistrySettings::default()
        };
        let target = ProviderTarget {
            instance_id: "acpRegistry_minimax_code".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let base_provider = ProviderProbeResult {
            slash_commands: None,
            skills: None,
            installed: true,
            version: Some("1.0.0".into()),
            installed_version: None,
            cli: None,
            binary_path: Some("/usr/local/bin/mcode".into()),
            status: ServerProviderState::Ready,
            auth: goat2_contracts::ServerProviderAuth {
                status: ServerProviderAuthStatus::Authenticated,
                auth_type: None,
                label: None,
                email: None,
                action: None,
                can_logout: Some(false),
                subscription_sharing: None,
                profile_id: None,
                workspace_id: None,
                endpoint: None,
            },
            models: Vec::new(),
            checked_at: "2026-11-30T00:00:00Z".into(),
            message: None,
        };

        // 1. Reading forwards snapshot with converted windows to the usage sink.
        let reading = RegistryStatus {
            provider: base_provider.clone(),
            inspection: ProbeInspection::Ready {
                version: Some("1.0.0".into()),
            },
            probe: None,
            error: None,
            usage: Some(QuotaReading::Reading(UsageLimits {
                checked_at: "2026-11-30T00:00:01Z".into(),
                windows: vec![
                    UsageWindow {
                        id: "5h".into(),
                        kind: "session".into(),
                        label: "5h window".into(),
                        used_percent: 42.5,
                        window_duration_mins: 300,
                        resets_at: Some("2026-11-30T05:00:00Z".into()),
                    },
                    UsageWindow {
                        id: "weekly".into(),
                        kind: "weekly".into(),
                        label: "Weekly".into(),
                        used_percent: 12.0,
                        window_duration_mins: 10080,
                        resets_at: None,
                    },
                ],
            })),
        };
        let _ = engine.checked_row(&source.inner, &settings, &target, reading, None, 7);
        {
            let recorded = sink.recorded.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert_eq!(recorded[0].0, 7);
            assert_eq!(
                recorded[0].1.provider_instance_id.as_str(),
                "acpRegistry_minimax_code"
            );
            assert_eq!(recorded[0].1.checked_at, "2026-11-30T00:00:01Z");
            assert_eq!(recorded[0].1.windows.len(), 2);
            assert_eq!(
                recorded[0].1.windows[0].kind,
                goat2_contracts::UsageWindowKind::Session
            );
            assert_eq!(recorded[0].1.windows[0].used_percent, 42.5);
            assert_eq!(recorded[0].1.windows[0].window_duration_mins, Some(300));
            assert_eq!(
                recorded[0].1.windows[1].kind,
                goat2_contracts::UsageWindowKind::Weekly
            );
        }

        // 2. KeepLast neither records nor clears.
        let keep_last = RegistryStatus {
            provider: base_provider.clone(),
            inspection: ProbeInspection::Ready {
                version: Some("1.0.0".into()),
            },
            probe: None,
            error: None,
            usage: Some(QuotaReading::KeepLast),
        };
        let _ = engine.checked_row(&source.inner, &settings, &target, keep_last, None, 7);
        assert_eq!(sink.recorded.lock().unwrap().len(), 1);
        assert!(sink.cleared.lock().unwrap().is_empty());

        // 3. SignedOut clears usage for that instance with the captured epoch.
        let signed_out = RegistryStatus {
            provider: base_provider,
            inspection: ProbeInspection::Ready {
                version: Some("1.0.0".into()),
            },
            probe: None,
            error: None,
            usage: Some(QuotaReading::SignedOut),
        };
        let _ = engine.checked_row(&source.inner, &settings, &target, signed_out, None, 7);
        assert_eq!(
            sink.cleared.lock().unwrap().as_slice(),
            [("acpRegistry_minimax_code".to_owned(), 7)]
        );
    }

    #[test]
    fn grok_factory_dual_slot_toggle_persists_both_slots_and_marks_idle_stale() {
        use goat2_engine_api::ProgramStatus;

        let dir = tempfile::tempdir().unwrap();
        let factory = grok_factory(dir.path(), Some(Path::new("/opt/grok-unified/grok")));
        let auth = factory.flavor().grok_auth().expect("grok auth");

        // Persist independent credentials in both isolated slots.
        auth.slots()
            .save_slot_record(
                GrokAuthSlot::Unified,
                "grok",
                Some("Unified Plan".into()),
                Some("u@example.com".into()),
            )
            .unwrap();
        auth.slots()
            .save_slot_record(
                GrokAuthSlot::LegacySub,
                "grok",
                Some("Legacy Grok Sub".into()),
                Some("l@example.com".into()),
            )
            .unwrap();

        let target = ProviderTarget {
            instance_id: "grok".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let spec = SessionSpec {
            host_generation: 0,
            process_generation: 0,
            instance: Some(target.clone()),
            ..SessionSpec::new(
                "thr-grok-host".into(),
                goat2_contracts::EngineConfig {
                    interaction_mode: None,
                    provider_instance_id: "grok".into(),
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: "grok".into(),
                        model: "grok-build".into(),
                        options: None,
                    },
                    runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                goat2_engine_api::McpEndpoint {
                    url: String::new(),
                    bearer_token: String::new(),
                },
            )
        };

        // Initial config: Slot A (Unified), Private Inference off.
        update_grok_config(dir.path(), "grok", &BTreeMap::new());
        let scoped_a = factory.for_target(Some(&target)).unwrap();
        let cmd_a = scoped_a.flavor().launch(&spec).unwrap();
        assert_eq!(cmd_a.program, PathBuf::from("/opt/grok-unified/grok"));
        assert!(
            cmd_a.env.contains(&(
                "GROK_HOME".to_owned(),
                dir.path()
                    .join("auth")
                    .join("grok-unified")
                    .to_string_lossy()
                    .into_owned()
            ))
        );
        assert!(!scoped_a.flavor().is_private_inference());
        let monitor_a = scoped_a
            .flavor()
            .session_program_status_check(&spec)
            .expect("slot staleness monitor");
        assert_eq!(monitor_a(), ProgramStatus::Current);

        // Toggle ON legacy Grok subscription + custom legacy binary + Private Inference.
        let legacy_cfg = BTreeMap::from([
            (
                crate::providers::settings::GROK_LEGACY_SUB.to_owned(),
                "true".to_owned(),
            ),
            (
                crate::providers::settings::GROK_LEGACY_BINARY_PATH.to_owned(),
                "/opt/grok-legacy/grok".to_owned(),
            ),
            (
                crate::providers::settings::GROK_PRIVATE_INFERENCE.to_owned(),
                "true".to_owned(),
            ),
        ]);
        update_grok_config(dir.path(), "grok", &legacy_cfg);

        // Existing Slot A session is marked Stale for idle recycling while in-flight turns stay pinned.
        assert_eq!(monitor_a(), ProgramStatus::Stale);

        let scoped_b = factory.for_target(Some(&target)).unwrap();
        let cmd_b = scoped_b.flavor().launch(&spec).unwrap();
        assert_eq!(cmd_b.program, PathBuf::from("/opt/grok-legacy/grok"));
        assert!(
            cmd_b.env.contains(&(
                "GROK_HOME".to_owned(),
                dir.path()
                    .join("auth")
                    .join("grok-legacy-sub")
                    .to_string_lossy()
                    .into_owned()
            ))
        );
        assert!(scoped_b.flavor().is_private_inference());

        // Switching back to Unified preserves BOTH slots with zero re-login.
        update_grok_config(dir.path(), "grok", &BTreeMap::new());
        let dual = auth.dual_slot_status("grok");
        assert!(dual.unified.signed_in);
        assert!(dual.legacy_sub.signed_in);
        remove_grok_config(dir.path(), "grok");
    }
}
