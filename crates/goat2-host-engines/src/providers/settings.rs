//! Per-instance provider settings: v1 provider instance `config` (settings.ts per driver) and
//! environment variables (v1 EnvironmentPatch). Which keys each driver honours and their
//! checks, the launch-argument tokenizer (v1 cliArgs.ts), and private files.
//!
//! Paths and environment values never reach the providers frame, goat.jsonl or tracing: the
//! frame lists key and variable names only, and errors name keys, never values. Two settings that
//! hold no path or secret are also sent by value: `codeMode` and Claude's `autoCompactWindow`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use goat2_contracts::{ProviderConfigPatch, ProviderEnvironmentPatch};

use super::ProviderInstance;
use super::cloud_accounts::{DEVIN_DATA_HOME, runs_devin};

pub const BINARY_PATH: &str = "binaryPath";
pub const HOME_PATH: &str = "homePath";
pub const SHADOW_HOME_PATH: &str = "shadowHomePath";
pub const LAUNCH_ARGS: &str = "launchArgs";
pub const AUTO_COMPACT_WINDOW: &str = "autoCompactWindow";
// OpenCode external-server settings (v1 OpenCodeSettings, provider-opencode/src/settings.ts:31-52).
pub const SERVER_URL: &str = "serverUrl";
pub const SERVER_PASSWORD: &str = "serverPassword";
// Antigravity auth settings (v1 AntigravitySettings, AntigravityDriver.ts:167-173).
pub const AUTH_METHOD: &str = "authMethod";
pub const API_KEY: &str = "apiKey";
pub const GCP_PROJECT: &str = "gcpProject";
pub const GCP_LOCATION: &str = "gcpLocation";
/// Default Antigravity instance preference (`"true"` = share system `agy` CLI login, `"false"` =
/// keep credentials isolated inside GOAT's provider profile).
pub const USE_SYSTEM_LOGIN: &str = "useSystemLogin";
// ACP Registry and local ACP settings (v1 AcpRegistrySettings).
pub const SOURCE: &str = "source";
pub const COMMAND_PATH: &str = "commandPath";
pub const COMMAND_ARGS: &str = "commandArgs";
pub const AUTH_METHOD_ID: &str = "authMethodId";
pub const DISTRIBUTION: &str = "distribution";
pub const READ_MINIMAX_CODE_QUOTA: &str = "readMiniMaxCodeQuota";
/// Per-provider Universal Code Mode preference (`"auto"` or `"off"`, D-2026-12-01-R).
pub const CODE_MODE: &str = "codeMode";
// Grok Build × Cursor dual-slot auth & Private Inference settings (Q1=A-1, Q2-Q6=A).
/// Toggle Slot B (`"true"` = `grok-legacy-sub`, `"false"`/absent = `grok-unified`).
pub const GROK_LEGACY_SUB: &str = goat2_engine_acp::agents::grok_slots::GROK_LEGACY_SUB_CONFIG_KEY;
/// Optional binary pin override for Slot B (e.g. `grok 1.0.96 [stable]`).
pub const GROK_LEGACY_BINARY_PATH: &str =
    goat2_engine_acp::agents::grok_slots::GROK_LEGACY_BINARY_PATH_CONFIG_KEY;
/// Toggle Private Inference / AWS Bedrock mode (`"true"` enforces fail-closed MCP guard).
pub const GROK_PRIVATE_INFERENCE: &str =
    goat2_engine_acp::agents::grok_slots::GROK_PRIVATE_INFERENCE_CONFIG_KEY;
/// Optional Private Inference / AWS Bedrock base URL.
pub const GROK_PRIVATE_ENDPOINT: &str =
    goat2_engine_acp::agents::grok_slots::GROK_PRIVATE_ENDPOINT_CONFIG_KEY;
/// Optional read-only OpenCodex (`ocx`) loopback passthrough opt-in (`"true"` | `"false"`).
pub const GROK_OCX_PASSTHROUGH: &str =
    goat2_engine_acp::agents::grok_slots::GROK_OCX_PASSTHROUGH_CONFIG_KEY;
/// Namespace prefix inside `provider-secrets.json` (0600) for secret config values so they are
/// never stored in `provider-instances.json` and never passed to child process environments.
pub const SECRET_CONFIG_PREFIX: &str = "__config__:";
/// Environment variables per instance.
const MAX_VARIABLES: usize = 32;

/// Whether another value of a config key can mean another sign-in, or other limits than the ones held. A key nobody
/// listed here can.
pub fn may_change_sign_in(key: &str) -> bool {
    !matches!(key, CODE_MODE | AUTO_COMPACT_WINDOW)
}

/// Whether a provider config patch touches an Antigravity authentication key (mode, storage, or
/// credentials), requiring live Antigravity sessions to recycle onto the updated configuration.
pub fn is_antigravity_auth_patch(driver: &str, patch: &ProviderConfigPatch) -> bool {
    driver == "antigravity"
        && patch.0.keys().any(|k| {
            matches!(
                k.as_str(),
                AUTH_METHOD | USE_SYSTEM_LOGIN | API_KEY | GCP_PROJECT | GCP_LOCATION
            )
        })
}

/// Config keys whose values are write-only secrets stored in `provider-secrets.json` (0600)
/// rather than `provider-instances.json`, and always digested in command dedupe caches
/// (v1 `providerConfigSecrets.ts:9-15`).
pub fn is_secret_config_key(driver: &str, key: &str) -> bool {
    matches!(
        (driver, key),
        ("opencode", SERVER_PASSWORD) | ("antigravity", API_KEY)
    )
}

/// Config keys a GOAT 2 driver honours today (v1 settings.ts per driver). Others are refused
/// until a driver reads them.
fn allowed_keys(driver: &str) -> &'static [&'static str] {
    match driver {
        "codex" => &[
            BINARY_PATH,
            HOME_PATH,
            SHADOW_HOME_PATH,
            LAUNCH_ARGS,
            CODE_MODE,
        ],
        "claudeAgent" => &[
            BINARY_PATH,
            HOME_PATH,
            LAUNCH_ARGS,
            AUTO_COMPACT_WINDOW,
            CODE_MODE,
        ],
        "opencode" => &[
            BINARY_PATH,
            LAUNCH_ARGS,
            SERVER_URL,
            SERVER_PASSWORD,
            CODE_MODE,
        ],
        "antigravity" => &[
            BINARY_PATH,
            LAUNCH_ARGS,
            AUTH_METHOD,
            API_KEY,
            GCP_PROJECT,
            GCP_LOCATION,
            USE_SYSTEM_LOGIN,
            CODE_MODE,
        ],
        "grok" => &[
            BINARY_PATH,
            LAUNCH_ARGS,
            CODE_MODE,
            GROK_LEGACY_SUB,
            GROK_LEGACY_BINARY_PATH,
            GROK_PRIVATE_INFERENCE,
            GROK_PRIVATE_ENDPOINT,
            GROK_OCX_PASSTHROUGH,
        ],
        "acpRegistry" => &[
            BINARY_PATH,
            LAUNCH_ARGS,
            SOURCE,
            COMMAND_PATH,
            COMMAND_ARGS,
            AUTH_METHOD_ID,
            DISTRIBUTION,
            READ_MINIMAX_CODE_QUOTA,
            CODE_MODE,
        ],
        _ => &[BINARY_PATH, LAUNCH_ARGS, CODE_MODE],
    }
}

/// Resolve the stored `codeMode` preference for a provider instance config (defaults to `Auto`).
pub fn code_mode_of(config: &BTreeMap<String, String>) -> goat2_contracts::ProviderCodeMode {
    if config
        .get(CODE_MODE)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("off"))
    {
        goat2_contracts::ProviderCodeMode::Off
    } else {
        goat2_contracts::ProviderCodeMode::Auto
    }
}

/// The saved Claude `autoCompactWindow` in tokens; None when unset, invalid or for another driver.
pub fn auto_compact_window_of(driver: &str, config: &BTreeMap<String, String>) -> Option<u32> {
    if driver != "claudeAgent" {
        return None;
    }
    config
        .get(AUTO_COMPACT_WINDOW)
        .map(|value| value.trim())
        .filter(|value| is_valid_auto_compact_window(value))
        .and_then(|value| value.parse().ok())
}

fn is_path_key(key: &str) -> bool {
    matches!(
        key,
        BINARY_PATH | HOME_PATH | SHADOW_HOME_PATH | GROK_LEGACY_BINARY_PATH
    )
}

/// The instance's config after `patch` (null removes a key, an empty value clears it as v1's
/// form does), checked for this driver. `default_instance`: the instance whose id is the
/// driver kind, which always uses the provider's own home (no `shadowHomePath`).
pub fn apply_config(
    driver: &str,
    default_instance: bool,
    current: &BTreeMap<String, String>,
    patch: &ProviderConfigPatch,
) -> Result<BTreeMap<String, String>, String> {
    let mut next = current.clone();
    for (key, value) in &patch.0 {
        let value = value.as_deref().map(str::trim).filter(|v| !v.is_empty());
        let Some(value) = value else {
            next.remove(key);
            continue;
        };
        if is_path_key(key) {
            let path = normalized_path(value).map_err(|why| format!("config key {key}: {why}"))?;
            next.insert(key.clone(), path);
            continue;
        }
        let checked = validate_value(driver, key, value)?;
        next.insert(key.clone(), checked);
    }
    // Every stored key must fit the (possibly changed) driver, not only the patched ones.
    for key in next.keys() {
        if !allowed_keys(driver).contains(&key.as_str()) {
            return Err(format!(
                "config key {key} is not supported for the {driver} provider"
            ));
        }
        if key == SHADOW_HOME_PATH && default_instance {
            return Err(format!(
                "config key {key} is only for an added instance: the default instance uses the provider's own home"
            ));
        }
        if key == USE_SYSTEM_LOGIN && !default_instance {
            return Err(format!(
                "config key {key} is only for the default antigravity instance: added instances keep isolated profiles"
            ));
        }
    }
    Ok(next)
}

/// Validate driver-specific non-path config values. Errors name keys only, never values.
fn validate_value(driver: &str, key: &str, value: &str) -> Result<String, String> {
    if value.contains('\0') {
        return Err(format!("config key {key}: contains a NUL character"));
    }
    match (driver, key) {
        ("claudeAgent", AUTO_COMPACT_WINDOW) => {
            if !is_valid_auto_compact_window(value) {
                return Err(format!(
                    "config key {key}: must be an integer between 100000 and 1000000"
                ));
            }
            Ok(value.to_owned())
        }
        ("opencode", SERVER_URL) => {
            validate_opencode_server_url(value)
                .map_err(|why| format!("config key {key}: {why}"))?;
            Ok(value.to_owned())
        }
        ("opencode", SERVER_PASSWORD) => {
            if value.contains(['\r', '\n']) {
                return Err(format!("config key {key}: must be a single line"));
            }
            Ok(value.to_owned())
        }
        ("antigravity", AUTH_METHOD) => {
            if goat2_engine_acp::agents::antigravity_auth::AntigravityAuthMethod::from_id(value)
                .is_none()
            {
                return Err(format!(
                    "config key {key}: must be oauth-personal, oauth-business, gemini-api-key, or agent-platform"
                ));
            }
            Ok(value.to_owned())
        }
        ("antigravity", API_KEY | GCP_PROJECT | GCP_LOCATION) => {
            if value.contains(['\r', '\n']) {
                return Err(format!("config key {key}: must be a single line"));
            }
            Ok(value.to_owned())
        }
        ("antigravity", USE_SYSTEM_LOGIN) => {
            if value.eq_ignore_ascii_case("true") {
                Ok("true".to_owned())
            } else if value.eq_ignore_ascii_case("false") {
                Ok("false".to_owned())
            } else {
                Err(format!("config key {key}: must be true or false"))
            }
        }
        ("acpRegistry", SOURCE) => match value {
            "registry" | "local" => Ok(value.to_owned()),
            _ => Err(format!("config key {key}: must be registry or local")),
        },
        ("acpRegistry", COMMAND_PATH) => {
            if value.contains(['\r', '\n']) {
                return Err(format!("config key {key}: must be a single line"));
            }
            if Path::new(value)
                .components()
                .any(|c| c == std::path::Component::ParentDir)
            {
                return Err(format!("config key {key}: must not contain .."));
            }
            Ok(value.to_owned())
        }
        ("acpRegistry", COMMAND_ARGS) => {
            if value.starts_with('[')
                && let Ok(serde_json::Value::Array(_)) =
                    serde_json::from_str::<serde_json::Value>(value)
                && serde_json::from_str::<Vec<String>>(value).is_err()
            {
                return Err(format!(
                    "config key {key}: JSON array must contain only strings"
                ));
            }
            Ok(value.to_owned())
        }
        ("acpRegistry", AUTH_METHOD_ID) => {
            if value.chars().count() > 128 || value.chars().any(char::is_control) {
                return Err(format!(
                    "config key {key}: must be at most 128 printable characters"
                ));
            }
            Ok(value.to_owned())
        }
        ("acpRegistry", DISTRIBUTION) => match value {
            "auto" | "binary" | "npx" | "uvx" => Ok(value.to_owned()),
            _ => Err(format!(
                "config key {key}: must be auto, binary, npx, or uvx"
            )),
        },
        ("acpRegistry", READ_MINIMAX_CODE_QUOTA) => {
            if value.eq_ignore_ascii_case("true") {
                Ok("true".to_owned())
            } else if value.eq_ignore_ascii_case("false") {
                Ok("false".to_owned())
            } else {
                Err(format!("config key {key}: must be true or false"))
            }
        }
        ("grok", GROK_LEGACY_SUB | GROK_PRIVATE_INFERENCE | GROK_OCX_PASSTHROUGH) => {
            if value.eq_ignore_ascii_case("true") {
                Ok("true".to_owned())
            } else if value.eq_ignore_ascii_case("false") {
                Ok("false".to_owned())
            } else {
                Err(format!("config key {key}: must be true or false"))
            }
        }
        ("grok", GROK_PRIVATE_ENDPOINT) => {
            validate_opencode_server_url(value)
                .map_err(|why| format!("config key {key}: {why}"))?;
            Ok(value.to_owned())
        }
        (_, CODE_MODE) => {
            if value.eq_ignore_ascii_case("auto") {
                Ok("auto".to_owned())
            } else if value.eq_ignore_ascii_case("off") {
                Ok("off".to_owned())
            } else {
                Err(format!("config key {key}: must be auto or off"))
            }
        }
        _ => Ok(value.to_owned()),
    }
}

/// Validate OpenCode external `serverUrl` (v1 `versionProbe.ts:107-113`): trimmed non-empty
/// `http://` or `https://` URL with a host, no whitespace/control characters, and no embedded
/// userinfo credentials (credentials belong in `serverPassword` stored in 0600 secrets).
pub fn validate_opencode_server_url(value: &str) -> Result<(), &'static str> {
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("must be a valid http:// or https:// URL");
    }
    let parsed = url::Url::parse(value).map_err(|_| "must be a valid http:// or https:// URL")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return Err("must be a valid http:// or https:// URL");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("must not contain embedded credentials; use serverPassword instead");
    }
    Ok(())
}

/// Validate Claude `autoCompactWindow` (v1 `CLAUDE_AUTO_COMPACT_WINDOW_PATTERN` in
/// `packages/contracts/src/settings.ts:615,675-686`): base-10 integer in `100_000..=1_000_000`
/// with no leading zeros, signs, or decimals.
pub fn is_valid_auto_compact_window(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('0')
        && value.bytes().all(|b| b.is_ascii_digit())
        && value
            .parse::<u64>()
            .ok()
            .is_some_and(|n| (100_000..=1_000_000).contains(&n))
}

/// Parse ACP `commandArgs`: accepts either a JSON array of strings (v1 wire format) or a
/// shell-tokenized CLI argument string (like `launchArgs`).
pub fn parse_command_args(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(args) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return args;
    }
    tokenize_launch_args(trimmed)
}

/// A checked path setting in normal form: absolute or under ~/, no NUL, no "..", and no
/// trailing "/" or "." (with one the system follows a final symlink, which would get past the
/// real-folder check on a private home).
fn normalized_path(value: &str) -> Result<String, &'static str> {
    use std::path::Component;
    if value.contains('\0') {
        return Err("the path contains a NUL character");
    }
    let path = Path::new(value);
    if path.components().any(|c| c == Component::ParentDir) {
        return Err("the path must not contain ..");
    }
    let normal: PathBuf = path.components().collect();
    let normal = normal
        .to_str()
        .ok_or("the path is not valid UTF-8")?
        .to_owned();
    match expand_home(&normal) {
        Some(path) if path.is_absolute() => Ok(normal),
        Some(_) => Err("the path must be absolute or start with ~/"),
        None => Err("~ cannot be expanded: HOME is not set"),
    }
}

/// `~` or `~/...` under the person's home (v1's settings accept both); other values as is.
pub fn expand_home(value: &str) -> Option<PathBuf> {
    if value == "~" || value.starts_with("~/") {
        let mut path = goat2_engine_api::home::home_dir()?;
        let rest = value[1..].trim_start_matches('/');
        if !rest.is_empty() {
            path.push(rest);
        }
        Some(path)
    } else {
        Some(PathBuf::from(value))
    }
}

/// Names the host or a driver sets itself: never overridden by a person.
fn reserved(name: &str) -> bool {
    name.starts_with("GOAT2_")
        || name.starts_with(SECRET_CONFIG_PREFIX)
        || matches!(
            name,
            "CODEX_HOME"
                | "CLAUDE_CONFIG_DIR"
                | "GEMINI_HOME"
                | "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"
                | "AGY_ACP_FORCE_FILE_STORAGE"
                | "GROK_HOME"
                | "GROK_AUTH_PATH"
                | "PATH"
        )
}

/// The instance's variables after `patch` (null removes one).
pub fn apply_environment(
    instance: &ProviderInstance,
    current: &BTreeMap<String, String>,
    patch: &[ProviderEnvironmentPatch],
) -> Result<BTreeMap<String, String>, String> {
    let mut next = current.clone();
    for change in patch {
        if change.value.is_some()
            && (reserved(&change.name) || (change.name == DEVIN_DATA_HOME && runs_devin(instance)))
        {
            return Err(format!(
                "environment variable {} is set by GOAT 2 and cannot be changed",
                change.name
            ));
        }
        match &change.value {
            Some(value) => {
                next.insert(change.name.clone(), value.clone());
            }
            None => {
                next.remove(&change.name);
            }
        }
    }
    if next.len() > MAX_VARIABLES {
        return Err(format!(
            "at most {MAX_VARIABLES} environment variables per provider instance"
        ));
    }
    Ok(next)
}

/// The characters JS \s matches (what v1's tokenizer splits on); slightly different from
/// char::is_whitespace.
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// v1 `tokenizeCliArgs` (packages/shared/src/cliArgs.ts): words split on whitespace, single
/// and double quotes group; outside quotes a backslash escapes whitespace or a quote, inside
/// double quotes it escapes a double quote, a backslash, a dollar sign or a backtick.
pub fn tokenize_launch_args(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut quoted = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == q {
                quote = None;
                quoted = true;
            } else if c == '\\' && q == '"' {
                match chars.get(i + 1) {
                    Some(&next) if matches!(next, '"' | '\\' | '$' | '`') => {
                        current.push(next);
                        i += 1;
                    }
                    _ => current.push(c),
                }
            } else {
                current.push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            quoted = true;
        } else if is_js_whitespace(c) {
            if !current.is_empty() || quoted {
                tokens.push(std::mem::take(&mut current));
                quoted = false;
            }
        } else if c == '\\' {
            match chars.get(i + 1) {
                Some(&next) if is_js_whitespace(next) || next == '\'' || next == '"' => {
                    current.push(next);
                    i += 1;
                }
                _ => current.push(c),
            }
        } else {
            current.push(c);
        }
        i += 1;
    }
    if !current.is_empty() || quoted {
        tokens.push(current);
    }
    tokens
}

fn write_private_new(dest: &Path, body: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(dest)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    if let Err(err) = file.write_all(body).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(dest);
        return Err(err);
    }
    Ok(())
}

/// Write `value` as JSON to `path`, readable by this user only (0600): a unique exclusively
/// created temporary file, synced, renamed over the old one, then the folder synced.
pub fn save_private(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    let body = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    save_private_bytes(path, &body)
}

/// Write pre-serialized `body` bytes to `path`, readable by this user only (0600): a unique
/// exclusively created temporary file, synced, renamed over the old one, then the folder synced.
pub fn save_private_bytes(path: &Path, body: &[u8]) -> std::io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    save_hook::run(path);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!(
        "json.tmp-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    write_private_new(&tmp, body)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Atomically save a private JSON file (0600 on Unix) only if `path` does not already exist.
/// Returns `Ok(true)` if written, `Ok(false)` if `path` already existed on disk.
pub fn save_private_if_absent(path: &Path, value: &impl serde::Serialize) -> std::io::Result<bool> {
    if std::fs::symlink_metadata(path).is_ok() {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!(
        "json.tmp-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let body = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    write_private_new(&tmp, &body)?;
    match std::fs::hard_link(&tmp, path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp);
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&tmp);
            return Ok(false);
        }
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
    }
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Err(error) = std::fs::File::open(dir).and_then(|d| d.sync_all())
    {
        tracing::warn!(%error, "private JSON imported, but the folder sync failed");
    }
    Ok(true)
}

/// Create or check a person-chosen private home (`shadowHomePath`): the last component must be
/// a real folder (never a symlink or Windows junction), created with its parents if missing, and
/// ends up owner-only (0700 on Unix; owner-only DACL on Windows). Errors name no path.
pub fn prepare_custom_home(home: &Path) -> std::io::Result<()> {
    let plain = |dir: &Path| match std::fs::symlink_metadata(dir) {
        Ok(meta)
            if goat2_engine_api::private_fs::is_link_or_reparse_point(&meta) || !meta.is_dir() =>
        {
            Err(std::io::Error::other(
                "a provider home folder is a link or not a folder",
            ))
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    };
    plain(home)?;
    goat2_engine_api::private_fs::create_private_dir_all(home)?;
    plain(home)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_args_split_like_v1() {
        assert_eq!(
            tokenize_launch_args(r#"--enable foo -c 'a b' "x\"y" z\ w """#),
            vec!["--enable", "foo", "-c", "a b", "x\"y", "z w", ""]
        );
        assert!(tokenize_launch_args("   ").is_empty());
        // JS whitespace, not Rust's: U+FEFF splits, U+0085 does not.
        assert_eq!(tokenize_launch_args("a\u{feff}b"), vec!["a", "b"]);
        assert_eq!(tokenize_launch_args("a\u{85}b"), vec!["a\u{85}b"]);
    }

    #[test]
    fn path_settings_are_stored_in_normal_form() {
        assert_eq!(normalized_path("/a/link/").unwrap(), "/a/link");
        assert_eq!(normalized_path("/a/link/.").unwrap(), "/a/link");
        assert_eq!(normalized_path("~/x/").unwrap(), "~/x");
        assert!(normalized_path("/a/../b").is_err());
        assert!(normalized_path("relative/x").is_err());
    }

    #[test]
    fn antigravity_auth_settings_validate_four_modes_without_echoing_keys() {
        let patch = |pairs: &[(&str, &str)]| {
            ProviderConfigPatch(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
                    .collect(),
            )
        };
        for mode in [
            "oauth-personal",
            "oauth-business",
            "gemini-api-key",
            "agent-platform",
        ] {
            let applied = apply_config(
                "antigravity",
                true,
                &BTreeMap::new(),
                &patch(&[
                    (AUTH_METHOD, mode),
                    (API_KEY, "AIza-secret-value"),
                    (GCP_PROJECT, "my-proj"),
                    (GCP_LOCATION, "us-central1"),
                ]),
            )
            .unwrap();
            assert_eq!(applied.get(AUTH_METHOD).map(String::as_str), Some(mode));
            assert_eq!(
                applied.get(API_KEY).map(String::as_str),
                Some("AIza-secret-value")
            );
            assert_eq!(
                applied.get(GCP_PROJECT).map(String::as_str),
                Some("my-proj")
            );
            assert_eq!(
                applied.get(GCP_LOCATION).map(String::as_str),
                Some("us-central1")
            );
        }
        let err = apply_config(
            "antigravity",
            true,
            &BTreeMap::new(),
            &patch(&[(AUTH_METHOD, "invalid-mode")]),
        )
        .unwrap_err();
        assert!(err.contains(AUTH_METHOD), "{err}");
        assert!(!err.contains("invalid-mode"), "{err}");

        let multiline = apply_config(
            "antigravity",
            true,
            &BTreeMap::new(),
            &patch(&[(API_KEY, "secret-line1\nsecret-line2")]),
        )
        .unwrap_err();
        assert!(multiline.contains(API_KEY), "{multiline}");
        assert!(!multiline.contains("secret-line"), "{multiline}");
    }

    #[test]
    fn acp_registry_settings_accept_local_presets_and_validate_fields() {
        let patch = |pairs: &[(&str, &str)]| {
            ProviderConfigPatch(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
                    .collect(),
            )
        };
        let applied = apply_config(
            "acpRegistry",
            false,
            &BTreeMap::new(),
            &patch(&[
                (SOURCE, "local"),
                (COMMAND_PATH, "mcode"),
                (COMMAND_ARGS, r#"["acp"]"#),
                (AUTH_METHOD_ID, "oauth"),
                (DISTRIBUTION, "npx"),
                (READ_MINIMAX_CODE_QUOTA, "TRUE"),
            ]),
        )
        .unwrap();
        assert_eq!(applied.get(SOURCE).map(String::as_str), Some("local"));
        assert_eq!(applied.get(COMMAND_PATH).map(String::as_str), Some("mcode"));
        assert_eq!(
            applied.get(READ_MINIMAX_CODE_QUOTA).map(String::as_str),
            Some("true")
        );
        assert_eq!(
            parse_command_args(r#"["acp", "--flag"]"#),
            ["acp", "--flag"]
        );
        assert_eq!(
            parse_command_args("acp --approval-mode always-ask"),
            ["acp", "--approval-mode", "always-ask"]
        );

        assert!(
            apply_config(
                "acpRegistry",
                false,
                &BTreeMap::new(),
                &patch(&[(SOURCE, "cloud")])
            )
            .is_err()
        );
        assert!(
            apply_config(
                "acpRegistry",
                false,
                &BTreeMap::new(),
                &patch(&[(DISTRIBUTION, "pip")])
            )
            .is_err()
        );
        assert!(
            apply_config(
                "acpRegistry",
                false,
                &BTreeMap::new(),
                &patch(&[(READ_MINIMAX_CODE_QUOTA, "yes")])
            )
            .is_err()
        );
        assert!(
            apply_config(
                "acpRegistry",
                false,
                &BTreeMap::new(),
                &patch(&[(COMMAND_PATH, "/usr/../bin/mcode")])
            )
            .is_err()
        );
        assert!(
            apply_config(
                "acpRegistry",
                false,
                &BTreeMap::new(),
                &patch(&[(COMMAND_ARGS, "[1, 2]")])
            )
            .is_err()
        );
    }

    #[test]
    fn claude_auto_compact_window_validates_range_and_format() {
        let patch = |value: Option<&str>| {
            ProviderConfigPatch(BTreeMap::from([(
                AUTO_COMPACT_WINDOW.to_owned(),
                value.map(str::to_owned),
            )]))
        };

        for valid in ["100000", "300000", "1000000", " 250000 "] {
            let applied =
                apply_config("claudeAgent", true, &BTreeMap::new(), &patch(Some(valid))).unwrap();
            assert_eq!(
                applied.get(AUTO_COMPACT_WINDOW).map(String::as_str),
                Some(valid.trim()),
                "{valid}"
            );
        }

        // Clearing via null or whitespace-only removes the key.
        let seeded = BTreeMap::from([(AUTO_COMPACT_WINDOW.to_owned(), "300000".to_owned())]);
        assert!(
            apply_config("claudeAgent", true, &seeded, &patch(None))
                .unwrap()
                .is_empty()
        );
        assert!(
            apply_config("claudeAgent", true, &seeded, &patch(Some("   ")))
                .unwrap()
                .is_empty()
        );

        for invalid in [
            "99999", "1000001", "0100000", "-200000", "+200000", "200000.5", "300k", "abc",
        ] {
            let err = apply_config("claudeAgent", true, &BTreeMap::new(), &patch(Some(invalid)))
                .unwrap_err();
            assert!(err.contains(AUTO_COMPACT_WINDOW), "{invalid}: {err}");
            assert!(!err.contains(invalid), "error must not echo value: {err}");
        }

        // Non-Claude drivers reject autoCompactWindow.
        let err =
            apply_config("codex", true, &BTreeMap::new(), &patch(Some("300000"))).unwrap_err();
        assert!(err.contains(AUTO_COMPACT_WINDOW), "{err}");
    }

    #[test]
    fn saved_auto_compact_window_is_read_for_claude_only() {
        let saved = |value: &str| BTreeMap::from([(AUTO_COMPACT_WINDOW.to_owned(), value.into())]);
        assert_eq!(
            auto_compact_window_of("claudeAgent", &saved("300000")),
            Some(300_000)
        );
        assert_eq!(
            auto_compact_window_of("claudeAgent", &BTreeMap::new()),
            None
        );
        // A value edited into the settings file by hand that the launch would ignore is not shown as set.
        assert_eq!(auto_compact_window_of("claudeAgent", &saved("300k")), None);
        assert_eq!(auto_compact_window_of("codex", &saved("300000")), None);
    }

    #[test]
    fn grok_dual_slot_and_private_inference_settings_validate_and_reserve_grok_home() {
        let patch = |pairs: &[(&str, Option<&str>)]| {
            ProviderConfigPatch(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
                    .collect(),
            )
        };
        let applied = apply_config(
            "grok",
            true,
            &BTreeMap::new(),
            &patch(&[
                (GROK_LEGACY_SUB, Some("TRUE")),
                (GROK_LEGACY_BINARY_PATH, Some("/opt/grok-legacy/grok")),
                (GROK_PRIVATE_INFERENCE, Some("true")),
                (
                    GROK_PRIVATE_ENDPOINT,
                    Some("https://bedrock-proxy.internal/v1"),
                ),
                (GROK_OCX_PASSTHROUGH, Some("false")),
            ]),
        )
        .unwrap();
        assert_eq!(
            applied.get(GROK_LEGACY_SUB).map(String::as_str),
            Some("true")
        );
        assert_eq!(
            applied.get(GROK_LEGACY_BINARY_PATH).map(String::as_str),
            Some("/opt/grok-legacy/grok")
        );
        assert_eq!(
            applied.get(GROK_PRIVATE_INFERENCE).map(String::as_str),
            Some("true")
        );
        assert_eq!(
            applied.get(GROK_PRIVATE_ENDPOINT).map(String::as_str),
            Some("https://bedrock-proxy.internal/v1")
        );
        assert_eq!(
            applied.get(GROK_OCX_PASSTHROUGH).map(String::as_str),
            Some("false")
        );

        // Path traversal in grokLegacyBinaryPath and embedded credentials in endpoint are refused.
        assert!(
            apply_config(
                "grok",
                true,
                &BTreeMap::new(),
                &patch(&[(GROK_LEGACY_BINARY_PATH, Some("/opt/../bin/grok"))])
            )
            .is_err()
        );
        assert!(
            apply_config(
                "grok",
                true,
                &BTreeMap::new(),
                &patch(&[(
                    GROK_PRIVATE_ENDPOINT,
                    Some("https://user:pass@bedrock.internal/v1")
                )])
            )
            .is_err()
        );

        // Reserved host/driver auth-isolation env vars (Grok + Antigravity) cannot be overridden.
        for name in [
            "GEMINI_HOME",
            "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
            "AGY_ACP_FORCE_FILE_STORAGE",
            "GROK_HOME",
            "GROK_AUTH_PATH",
        ] {
            let err = apply_environment(
                &ProviderInstance::default_slot("grok"),
                &BTreeMap::new(),
                &[ProviderEnvironmentPatch {
                    name: name.to_owned(),
                    value: Some("/tmp/hijack".to_owned()),
                    sensitive: None,
                }],
            )
            .unwrap_err();
            assert!(err.contains(name), "{err}");
        }
    }

    #[test]
    fn opencode_server_settings_validate_without_echoing_values() {
        let patch = |pairs: &[(&str, Option<&str>)]| {
            ProviderConfigPatch(
                pairs
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
                    .collect(),
            )
        };

        assert!(is_secret_config_key("opencode", SERVER_PASSWORD));
        assert!(is_secret_config_key("antigravity", API_KEY));
        assert!(!is_secret_config_key("opencode", SERVER_URL));
        assert!(!is_secret_config_key("codex", SERVER_PASSWORD));

        for valid_url in [
            "http://127.0.0.1:4096",
            "https://opencode.internal:8443/prefix",
            "  http://[::1]:4096/  ",
        ] {
            let applied = apply_config(
                "opencode",
                true,
                &BTreeMap::new(),
                &patch(&[
                    (SERVER_URL, Some(valid_url)),
                    (SERVER_PASSWORD, Some("s3cr3t-pw-value")),
                ]),
            )
            .unwrap();
            assert_eq!(
                applied.get(SERVER_URL).map(String::as_str),
                Some(valid_url.trim())
            );
            assert_eq!(
                applied.get(SERVER_PASSWORD).map(String::as_str),
                Some("s3cr3t-pw-value")
            );
        }

        // Clearing via null or whitespace removes the keys.
        let seeded = BTreeMap::from([
            (SERVER_URL.to_owned(), "http://127.0.0.1:4096".to_owned()),
            (SERVER_PASSWORD.to_owned(), "pw-12345678".to_owned()),
        ]);
        assert!(
            apply_config(
                "opencode",
                true,
                &seeded,
                &patch(&[(SERVER_URL, None), (SERVER_PASSWORD, Some("   "))]),
            )
            .unwrap()
            .is_empty()
        );

        for invalid_url in [
            "ftp://127.0.0.1:4096",
            "ws://127.0.0.1:4096",
            "not-a-url",
            "http://127.0.0.1:4096/a b",
            "http://127.0.0.1:4096\nInjected: 1",
            "http://user:embedded-pw@127.0.0.1:4096",
            "https://token-only@opencode.example",
            "http://127.0.0.1:4096\0x",
        ] {
            let err = apply_config(
                "opencode",
                true,
                &BTreeMap::new(),
                &patch(&[(SERVER_URL, Some(invalid_url))]),
            )
            .unwrap_err();
            assert!(err.contains(SERVER_URL), "{invalid_url}: {err}");
            assert!(!err.contains("embedded-pw"), "{err}");
            assert!(!err.contains("token-only"), "{err}");
            assert!(!err.contains("Injected"), "{err}");
            assert!(!err.contains("127.0.0.1"), "{err}");
        }

        for invalid_pw in ["line1\nline2-secret", "line1\rline2-secret", "nul\0secret"] {
            let err = apply_config(
                "opencode",
                true,
                &BTreeMap::new(),
                &patch(&[(SERVER_PASSWORD, Some(invalid_pw))]),
            )
            .unwrap_err();
            assert!(err.contains(SERVER_PASSWORD), "{err}");
            assert!(!err.contains("line1"), "{err}");
            assert!(!err.contains("line2-secret"), "{err}");
            assert!(!err.contains("nul"), "{err}");
        }

        // Non-opencode drivers reject serverUrl and serverPassword.
        assert!(
            apply_config(
                "codex",
                true,
                &BTreeMap::new(),
                &patch(&[(SERVER_URL, Some("http://127.0.0.1:4096"))]),
            )
            .is_err()
        );
        assert!(
            apply_config(
                "codex",
                true,
                &BTreeMap::new(),
                &patch(&[(SERVER_PASSWORD, Some("pw-12345678"))]),
            )
            .is_err()
        );

        // Reserved prefix prevents user env vars from colliding with secret config storage.
        assert!(
            apply_environment(
                &ProviderInstance::default_slot("opencode"),
                &BTreeMap::new(),
                &[ProviderEnvironmentPatch {
                    name: format!("{SECRET_CONFIG_PREFIX}{SERVER_PASSWORD}"),
                    value: Some("spoofed".to_owned()),
                    sensitive: Some(true),
                }],
            )
            .is_err()
        );
    }

    #[test]
    fn code_mode_setting_validates_on_all_drivers_without_echoing_invalid_values() {
        let patch = |val: Option<&str>| {
            ProviderConfigPatch(BTreeMap::from([(
                CODE_MODE.to_owned(),
                val.map(str::to_owned),
            )]))
        };
        for driver in [
            "codex",
            "claudeAgent",
            "opencode",
            "antigravity",
            "acpRegistry",
            "grok",
        ] {
            let off = apply_config(driver, true, &BTreeMap::new(), &patch(Some("OFF"))).unwrap();
            assert_eq!(off.get(CODE_MODE).map(String::as_str), Some("off"));
            assert_eq!(code_mode_of(&off), goat2_contracts::ProviderCodeMode::Off);

            let auto = apply_config(driver, true, &off, &patch(Some("Auto"))).unwrap();
            assert_eq!(auto.get(CODE_MODE).map(String::as_str), Some("auto"));
            assert_eq!(code_mode_of(&auto), goat2_contracts::ProviderCodeMode::Auto);

            let err = apply_config(
                driver,
                true,
                &BTreeMap::new(),
                &patch(Some("secret-bad-mode")),
            )
            .unwrap_err();
            assert!(err.contains(CODE_MODE), "{err}");
            assert!(!err.contains("secret-bad-mode"), "{err}");
        }
    }

    #[test]
    fn antigravity_use_system_login_validates_and_rejects_added_instances() {
        let patch = |val: Option<&str>| {
            ProviderConfigPatch(BTreeMap::from([(
                USE_SYSTEM_LOGIN.to_owned(),
                val.map(str::to_owned),
            )]))
        };
        let on = apply_config("antigravity", true, &BTreeMap::new(), &patch(Some("TRUE"))).unwrap();
        assert_eq!(on.get(USE_SYSTEM_LOGIN).map(String::as_str), Some("true"));

        let off = apply_config("antigravity", true, &on, &patch(Some("False"))).unwrap();
        assert_eq!(off.get(USE_SYSTEM_LOGIN).map(String::as_str), Some("false"));

        let cleared = apply_config("antigravity", true, &off, &patch(None)).unwrap();
        assert!(!cleared.contains_key(USE_SYSTEM_LOGIN));

        let bad = apply_config(
            "antigravity",
            true,
            &BTreeMap::new(),
            &patch(Some("secret-bad-bool")),
        )
        .unwrap_err();
        assert!(bad.contains(USE_SYSTEM_LOGIN), "{bad}");
        assert!(!bad.contains("secret-bad-bool"), "{bad}");

        let added_err =
            apply_config("antigravity", false, &BTreeMap::new(), &patch(Some("true"))).unwrap_err();
        assert!(added_err.contains(USE_SYSTEM_LOGIN), "{added_err}");
    }
}

/// Tests park a save here (as a disk stalled in fsync would) to check what may run meanwhile.
/// The hook gets the path, so a test parks only saves under its own data dir.
#[cfg(any(test, feature = "test-support"))]
pub mod save_hook {
    use std::path::Path;
    use std::sync::Arc;

    type Hook = Arc<dyn Fn(&Path) + Send + Sync>;
    static HOOK: std::sync::Mutex<Option<Hook>> = std::sync::Mutex::new(None);

    pub fn set(hook: Option<Hook>) {
        *HOOK.lock().unwrap() = hook;
    }

    pub(super) fn run(path: &Path) {
        // Called without holding the slot, so a test can clear it while a save is parked.
        let hook = HOOK.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(path);
        }
    }
}
