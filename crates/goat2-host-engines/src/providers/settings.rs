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
/// Comma-separated models Devin goes on with when a provider's policy refuses a request.
pub const REFUSAL_FALLBACK_MODELS: &str = "refusalFallbackModels";
/// An agent's own computer use while GOAT controls the desktop: `"warn"` (default), `"deny"` or `"off"`.
pub const COMPUTER_USE_ARBITRATION: &str = "computerUseArbitration";
/// Per-provider Universal Code Mode preference (`"auto"` or `"off"`, D-2026-12-01-R).
pub const CODE_MODE: &str = "codeMode";
/// Per-host, per-provider automatic account switching opt-out (`"false"` opts out; `"true"` or
/// absent inherits `HostSettings.automatic_account_switching`, Spec L4-P2-04).
pub const AUTO_SWITCH_ACCOUNT: &str = "autoSwitchAccount";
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
// Aside ACP settings (Remote Control token stored in 0600 provider-secrets.json).
pub const ASIDE_API_TOKEN: &str = "apiToken";
pub const ASIDE_API_URL: &str = "apiUrl";
pub const ASIDE_ACCOUNT: &str = "asideAccount";
pub const ASIDE_PROFILE: &str = "asideProfile";
pub const ASIDE_HOST: &str = "asideHost";
/// Lets Aside's one registered goat2 MCP server act as the running Aside thread. On by default unless set to
/// `"false"` (fail closed on malformed stored values). While the Vault fence is on only the person's own device
/// changes it (it is not among the settings open to all).
pub const ASIDE_SHARE_ACTIVE_THREAD_MCP: &str = "shareActiveThreadMcp";
/// Namespace prefix inside `provider-secrets.json` (0600) for secret config values so they are
/// never stored in `provider-instances.json` and never passed to child process environments.
pub const SECRET_CONFIG_PREFIX: &str = "__config__:";
/// Environment variables per instance.
const MAX_VARIABLES: usize = 32;

/// Whether another value of a config key can mean another sign-in, or other limits than the ones held. A key nobody
/// listed here can.
pub fn may_change_sign_in(key: &str) -> bool {
    !matches!(key, CODE_MODE | AUTO_COMPACT_WINDOW | AUTO_SWITCH_ACCOUNT)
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
        ("opencode", SERVER_PASSWORD) | ("antigravity", API_KEY) | ("aside", ASIDE_API_TOKEN)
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
            AUTO_SWITCH_ACCOUNT,
        ],
        "claudeAgent" => &[
            BINARY_PATH,
            HOME_PATH,
            LAUNCH_ARGS,
            AUTO_COMPACT_WINDOW,
            CODE_MODE,
            AUTO_SWITCH_ACCOUNT,
        ],
        "opencode" => &[
            BINARY_PATH,
            LAUNCH_ARGS,
            SERVER_URL,
            SERVER_PASSWORD,
            CODE_MODE,
            AUTO_SWITCH_ACCOUNT,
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
            AUTO_SWITCH_ACCOUNT,
        ],
        "grok" => &[
            BINARY_PATH,
            LAUNCH_ARGS,
            CODE_MODE,
            AUTO_SWITCH_ACCOUNT,
            GROK_LEGACY_SUB,
            GROK_LEGACY_BINARY_PATH,
            GROK_PRIVATE_INFERENCE,
            GROK_PRIVATE_ENDPOINT,
            GROK_OCX_PASSTHROUGH,
        ],
        "aside" => &[
            BINARY_PATH,
            LAUNCH_ARGS,
            ASIDE_API_TOKEN,
            ASIDE_API_URL,
            ASIDE_ACCOUNT,
            ASIDE_PROFILE,
            ASIDE_HOST,
            ASIDE_SHARE_ACTIVE_THREAD_MCP,
            CODE_MODE,
            AUTO_SWITCH_ACCOUNT,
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
            REFUSAL_FALLBACK_MODELS,
            COMPUTER_USE_ARBITRATION,
            CODE_MODE,
            AUTO_SWITCH_ACCOUNT,
        ],
        _ => &[BINARY_PATH, LAUNCH_ARGS, CODE_MODE, AUTO_SWITCH_ACCOUNT],
    }
}

/// Resolve the stored per-provider `autoSwitchAccount` override (`Some(false)` when explicitly
/// opted out, `Some(true)` when explicitly opted in, `None` when inheriting host default).
pub fn auto_switch_account_of(config: &BTreeMap<String, String>) -> Option<bool> {
    let raw = config.get(AUTO_SWITCH_ACCOUNT)?.trim();
    if raw.eq_ignore_ascii_case("false") {
        Some(false)
    } else if raw.eq_ignore_ascii_case("true") {
        Some(true)
    } else {
        None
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

/// Whether an account lets Aside's goat2 MCP server act as its running thread. Only Aside has the setting:
/// on by default when unset or set to `"true"` (case-insensitive trimmed), and off when set to `"false"` (or
/// any other invalid value).
pub fn shares_active_thread_mcp(driver: &str, config: &BTreeMap<String, String>) -> bool {
    driver == "aside"
        && match config.get(ASIDE_SHARE_ACTIVE_THREAD_MCP) {
            None => true,
            Some(value) => value.trim().eq_ignore_ascii_case("true"),
        }
}

fn is_path_key(key: &str) -> bool {
    matches!(
        key,
        BINARY_PATH | HOME_PATH | SHADOW_HOME_PATH | GROK_LEGACY_BINARY_PATH
    )
}

/// The instance's config after `patch` (null removes a key, an empty value clears it as v1's
/// form does — except for Aside's `shareActiveThreadMcp`, which defaults ON when unset so legacy
/// null/empty toggle-off persists `"false"`), checked for this driver. `default_instance`: the
/// instance whose id is the driver kind, which always uses the provider's own home (no
/// `shadowHomePath`).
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
            if driver == "aside" && key == ASIDE_SHARE_ACTIVE_THREAD_MCP {
                next.insert(key.clone(), "false".to_owned());
            } else {
                next.remove(key);
            }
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
        ("acpRegistry", REFUSAL_FALLBACK_MODELS) => {
            use goat2_engine_acp::registry::settings::{MAX_FALLBACK_MODELS, is_model_id};
            let models: Vec<&str> = value
                .split(',')
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .collect();
            if models.len() > MAX_FALLBACK_MODELS || !models.iter().all(|model| is_model_id(model))
            {
                return Err(format!(
                    "config key {key}: must be at most {MAX_FALLBACK_MODELS} comma-separated model ids"
                ));
            }
            Ok(models.join(","))
        }
        ("acpRegistry", COMPUTER_USE_ARBITRATION) => {
            goat2_engine_acp::computer_use::ComputerUseArbitration::parse(value)
                .map(|_| value.to_owned())
                .ok_or_else(|| format!("config key {key}: must be warn, deny or off"))
        }
        ("acpRegistry", READ_MINIMAX_CODE_QUOTA) => {
            if value.eq_ignore_ascii_case("true") {
                Ok("true".to_owned())
            } else if value.eq_ignore_ascii_case("false") {
                Ok("false".to_owned())
            } else {
                Err(format!("config key {key}: must be true or false"))
            }
        }
        ("grok", GROK_LEGACY_SUB | GROK_PRIVATE_INFERENCE | GROK_OCX_PASSTHROUGH)
        | ("aside", ASIDE_SHARE_ACTIVE_THREAD_MCP) => {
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
        ("aside", ASIDE_API_URL) => {
            validate_opencode_server_url(value)
                .map_err(|why| format!("config key {key}: {why}"))?;
            Ok(value.to_owned())
        }
        ("aside", ASIDE_API_TOKEN) => {
            if value.contains(['\r', '\n']) {
                return Err(format!("config key {key}: must be a single line"));
            }
            if value.len() < 6 {
                return Err(format!("config key {key}: must be at least 6 characters"));
            }
            Ok(value.to_owned())
        }
        ("aside", ASIDE_ACCOUNT | ASIDE_PROFILE | ASIDE_HOST) => {
            if value.contains(['\r', '\n']) {
                return Err(format!("config key {key}: must be a single line"));
            }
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
        (_, AUTO_SWITCH_ACCOUNT) => {
            if value.eq_ignore_ascii_case("true") {
                Ok("true".to_owned())
            } else if value.eq_ignore_ascii_case("false") {
                Ok("false".to_owned())
            } else {
                Err(format!("config key {key}: must be true or false"))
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

pub use goat2_engine_api::home::expand_home;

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

/// Write `value` as JSON to `path`, readable by this user only (0600 on Unix, owner-only DACL on
/// Windows): a unique exclusively created temporary file, synced, renamed over the old one, then
/// the folder synced.
pub fn save_private(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    let body = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    save_private_bytes(path, &body)
}

/// Write pre-serialized `body` bytes to `path`, readable by this user only (0600 on Unix,
/// owner-only DACL on Windows): a unique exclusively created temporary file, synced, renamed over
/// the old one, then the folder synced (propagating folder-sync errors for WAL durability).
pub fn save_private_bytes(path: &Path, body: &[u8]) -> std::io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    save_hook::run(path);
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    goat2_engine_api::private_fs::write_private_atomic(path, body)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Atomically save a private JSON file (0600 on Unix, owner-only DACL on Windows) only if `path`
/// does not already exist. Returns `Ok(true)` if written, `Ok(false)` if `path` already existed.
pub fn save_private_if_absent(path: &Path, value: &impl serde::Serialize) -> std::io::Result<bool> {
    if std::fs::symlink_metadata(path).is_ok() {
        return Ok(false);
    }
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    let wrote = goat2_engine_api::private_fs::write_private_new(path, &body)?;
    #[cfg(unix)]
    if wrote
        && let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty())
        && let Err(error) = std::fs::File::open(dir).and_then(|d| d.sync_all())
    {
        tracing::warn!(%error, "private JSON imported, but the folder sync failed");
    }
    Ok(wrote)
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
mod tests;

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
