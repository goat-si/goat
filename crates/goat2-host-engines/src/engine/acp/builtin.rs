//! The built-in ACP drivers (Grok, fx and Antigravity): their factories and the live
//! per-instance Grok slot and Antigravity auth configs the providers module keeps in sync.

use super::*;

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

const DEFAULT_CREDENTIAL_STORAGE_MARKER: &str = ".default-credential-storage";

fn read_default_storage_marker(marker: &Path) -> Option<bool> {
    use std::io::Read;
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(marker).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > 64 {
        return None;
    }
    let mut text = String::new();
    file.take(65).read_to_string(&mut text).ok()?;
    match text.trim() {
        "system" => Some(true),
        "isolated" => Some(false),
        _ => None,
    }
}

fn persist_default_storage_marker(marker: &Path, use_system: bool) -> bool {
    use std::io::Write;
    let Some(parent) = marker.parent() else {
        return use_system;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return use_system;
    }
    let body = if use_system {
        b"system\n".as_slice()
    } else {
        b"isolated\n".as_slice()
    };
    let tmp = parent.join(format!(
        ".default-credential-storage.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let written = options
        .open(&tmp)
        .and_then(|mut file| file.write_all(body).and_then(|()| file.sync_all()));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return use_system;
    }
    let linked = std::fs::hard_link(&tmp, marker);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => use_system,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            read_default_storage_marker(marker).unwrap_or(use_system)
        }
        Err(_) => use_system,
    }
}

/// Whether the default `antigravity` instance should share the user's system `agy` CLI login when
/// `useSystemLogin` is unset. True only for a real GOAT 2 data dir directly in `user_home`
/// (`~/.goat2`, `~/.goat2-dev`, ...) that did not already hold an isolated GOAT OAuth token file on
/// first resolution. The one-time choice is persisted in
/// `<data_dir>/providers/antigravity/.default-credential-storage` independent of the runtime token
/// file so copying a file-backed system token into the profile on launch never flips a `SystemCli`
/// install back to `IsolatedProfile` on a later resolution or restart.
pub fn default_antigravity_uses_system_login(data_dir: &Path, user_home: Option<&Path>) -> bool {
    let Some(home) = user_home else {
        return false;
    };
    let in_home = data_dir.parent() == Some(home)
        && data_dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(".goat2"));
    if !in_home {
        return false;
    }
    let marker = data_dir
        .join("providers")
        .join(ANTIGRAVITY)
        .join(DEFAULT_CREDENTIAL_STORAGE_MARKER);
    if let Some(persisted) = read_default_storage_marker(&marker) {
        return persisted;
    }
    let isolated_acp = instance_directories(data_dir, ANTIGRAVITY)
        .profile
        .join("antigravity-acp");
    let has_isolated_token = [
        goat2_engine_acp::agents::antigravity_auth::UNIFIED_OAUTH_TOKEN_FILE,
        goat2_engine_acp::agents::antigravity_auth::LEGACY_OAUTH_TOKEN_FILE,
    ]
    .iter()
    .any(|name| {
        std::fs::symlink_metadata(isolated_acp.join(name))
            .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file())
    });
    let use_system = !has_isolated_token;
    if data_dir.is_dir() {
        return persist_default_storage_marker(&marker, use_system);
    }
    use_system
}

/// Resolve whether `antigravity` should use `SystemCli` credential storage for `data_dir`.
pub fn antigravity_uses_system_login_with_home(
    data_dir: &Path,
    user_home: Option<&Path>,
    config: &BTreeMap<String, String>,
) -> bool {
    if let Some(raw) = config.get(crate::providers::settings::USE_SYSTEM_LOGIN) {
        return raw.trim().eq_ignore_ascii_case("true");
    }
    default_antigravity_uses_system_login(data_dir, user_home)
}

/// Resolve whether the default `antigravity` instance uses system `agy` CLI login on this host.
pub fn antigravity_uses_system_login(data_dir: &Path, config: &BTreeMap<String, String>) -> bool {
    let env = host_environment();
    let user_home = goat2_engine_acp::agents::antigravity_user_files::user_home(
        |name| env.get(name).cloned(),
        cfg!(windows),
    );
    antigravity_uses_system_login_with_home(data_dir, user_home.as_deref(), config)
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
    let credential_storage = if config
        .get(crate::providers::settings::USE_SYSTEM_LOGIN)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
    {
        goat2_engine_acp::agents::antigravity_auth::AntigravityCredentialStorage::SystemCli
    } else {
        goat2_engine_acp::agents::antigravity_auth::AntigravityCredentialStorage::IsolatedProfile
    };
    AntigravityAuthConfig {
        auth_method,
        api_key,
        gcp_project,
        gcp_location,
        credential_storage,
    }
}

/// [antigravity_auth_config] with host default resolution for `useSystemLogin` on the default
/// `antigravity` instance. Added instances always stay `IsolatedProfile`.
pub fn antigravity_auth_config_for(
    data_dir: &Path,
    instance_id: &str,
    config: &BTreeMap<String, String>,
) -> AntigravityAuthConfig {
    let mut auth = antigravity_auth_config(config);
    if instance_id == ANTIGRAVITY && antigravity_uses_system_login(data_dir, config) {
        auth.credential_storage =
            goat2_engine_acp::agents::antigravity_auth::AntigravityCredentialStorage::SystemCli;
    } else {
        auth.credential_storage =
            goat2_engine_acp::agents::antigravity_auth::AntigravityCredentialStorage::IsolatedProfile;
    }
    auth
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
    let auth = antigravity_auth_config_for(data_dir, instance_id, config);
    lock(&ANTIGRAVITY_AUTH_CONFIGS).insert(
        (data_dir.to_path_buf(), instance_id.to_owned()),
        auth.clone(),
    );
    let dirs = instance_directories(data_dir, instance_id);
    if let Some(accounts) = lock(&ANTIGRAVITY_ACCOUNTS).get(data_dir).cloned() {
        accounts.sync_auth_config(&dirs.profile, &auth);
    }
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
            antigravity_auth_config_for(data_dir, instance_id, &config)
        })
}

/// Antigravity: the runtime resolved as the driver's own probe resolves it (`GOAT2_ANTIGRAVITY_BIN`,
/// else the ACP runtime and then `agy` on the host's PATH; v1 `AntigravityInstallation.resolve`
/// without managed releases), configured with the instance's `AntigravityAuthConfig` (any of v1's
/// 4 auth modes: `oauth-personal`, `oauth-business`, `gemini-api-key`, `agent-platform`) through
/// GOAT 2's own profile. When nothing resolves at host start the probe reports why, and a session
/// tries `agy` (or the configured program) with the same profile; it never runs without it.
pub fn antigravity_factory(data_dir: &Path, antigravity_bin: Option<&Path>) -> AcpEngineFactory {
    let auth = lookup_antigravity_auth(data_dir, ANTIGRAVITY)
        .unwrap_or_else(|| antigravity_auth_config_for(data_dir, ANTIGRAVITY, &BTreeMap::new()));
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
pub(super) fn goat1_sign_in_homes(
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
    flavor
        .accounts
        .sync_auth_config(&dirs.profile, &flavor.auth);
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
pub(super) static ANTIGRAVITY_CHANGES: std::sync::LazyLock<tokio::sync::broadcast::Sender<String>> =
    std::sync::LazyLock::new(|| tokio::sync::broadcast::channel(64).0);
