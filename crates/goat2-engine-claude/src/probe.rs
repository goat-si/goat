//! Provider probe without a session: is `claude` installed, which version, signed in, which
//! models.
//!
//! v1 probes by opening an SDK query (`provider/ClaudeProvider.ts`); GOAT 2 asks the CLI directly:
//! `claude --version` and `claude auth status` (JSON). Messages follow v1
//! (`ClaudeProvider.ts:861-885`). Models are v1's bundled manifest entry for `claudeAgent`
//! (`apps/server/src/provider/model-manifest.json`, copied verbatim into
//! `data/model-manifest.claudeAgent.json`), filtered by each model's `claudeCode.minVersion`.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ModelCapabilities, ProviderInstanceId, ProviderProbeResult, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderCli, ServerProviderModel, ServerProviderSlashCommand,
    ServerProviderSlashCommandInput, ServerProviderState,
};
use goat2_engine_api::ProbeUsageUpdate;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::launch::LaunchOptions;
use crate::models::{merge_reported_models, parse_reported_models};
use crate::protocol::{self, Inbound};
use crate::usage::{
    ClaudeScopedLimitNames, ClaudeUsageProbeOutcome, claude_usage_response_to_outcome,
    unavailable_usage_snapshot,
};
use crate::util;

pub(crate) const MANIFEST: &str = include_str!("../data/model-manifest.claudeAgent.json");
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Total envelope for `probe_instance_full` (leaving >= 6 s margin under host `PROBE_DEADLINE = 42s`).
const PROBE_FULL_ENVELOPE: Duration = Duration::from_secs(30);
/// Minimum remaining budget to attempt the optional stdio control probe (`initialize` + `get_usage`).
const MIN_CONTROL_BUDGET: Duration = Duration::from_secs(1);
/// Maximum budget for the combined stdio `initialize` (+ optional `get_usage`) exchange.
const MAX_CONTROL_BUDGET: Duration = Duration::from_secs(15);
/// Maximum single stdout line length and total stdout bytes read during `get_usage` probe.
const MAX_PROBE_LINE_BYTES: usize = 1024 * 1024;
const MAX_PROBE_TOTAL_BYTES: usize = 2 * 1024 * 1024;
/// Maximum stdout/stderr bytes retained by short-lived CLI probes (`--version`, `auth status`).
const MAX_PROBE_OUTPUT_BYTES: usize = 64 * 1024;

/// Isolated argv for the short-lived control probe (v1 `ClaudeProvider.ts:293-296`): disables
/// hooks, session persistence, tools, and user/project MCP servers. Omits `--strict-mcp-config`
/// when enterprise `managed-mcp.json` exists (which already excludes user MCP servers and rejects
/// the flag).
pub(crate) fn probe_args(managed_mcp_config: bool) -> Vec<&'static str> {
    let mut args = vec![
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
        "--no-session-persistence",
        "--mcp-config",
        "{\"mcpServers\":{}}",
    ];
    if !managed_mcp_config {
        args.push("--strict-mcp-config");
    }
    args.extend([
        "--allowed-tools",
        "",
        "--settings",
        "{\"disableAllHooks\":true}",
    ]);
    args
}

/// The environment changes every CLI command the driver runs gets, as a session's launch does:
/// host session variables, GOAT's own identity, host runtime wiring, and the host's UI token are
/// removed, then the instance environment is set.
pub(crate) fn cli_env(options: &LaunchOptions) -> (Vec<std::ffi::OsString>, Vec<(String, String)>) {
    let mut removed: Vec<std::ffi::OsString> = crate::launch::REMOVED_ENV
        .iter()
        .chain(crate::launch::REMOVED_HOST_IDENTITY.iter())
        .chain(goat2_engine_api::process::HOST_RUNTIME_ENV_KEYS.iter())
        .map(std::ffi::OsString::from)
        .collect();
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if crate::launch::REMOVED_ENV_PREFIXES
            .iter()
            .any(|prefix| text.starts_with(prefix))
            || goat2_engine_api::process::is_host_runtime_env_key(&text)
            || text.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
        {
            removed.push(name);
        }
    }
    (removed, options.env.clone())
}

/// Read a probe child's stdout keeping at most `max_bytes` in memory while draining any excess
/// bytes until EOF so finite noisy wrappers do not fail spuriously with `SIGPIPE`.
async fn read_bounded_stdout(
    stdout: Option<tokio::process::ChildStdout>,
    max_bytes: usize,
) -> String {
    let Some(mut stdout) = stdout else {
        return String::new();
    };
    let mut kept = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stdout.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(kept.len());
                if remaining > 0 {
                    kept.extend_from_slice(&buf[..n.min(remaining)]);
                }
            }
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

#[derive(Debug, Clone)]
enum ProbeRunError {
    NotFound(String),
    PermissionDenied(String),
    TimedOut(String),
    SpawnFailed(String),
}

impl ProbeRunError {
    fn into_message(self) -> String {
        match self {
            Self::NotFound(m)
            | Self::PermissionDenied(m)
            | Self::TimedOut(m)
            | Self::SpawnFailed(m) => m,
        }
    }
}

/// Runs `claude <args>` with the instance's environment; (success, stdout, stderr).
pub(crate) async fn run_output(
    options: &LaunchOptions,
    args: &[&str],
) -> Result<(bool, String, String), String> {
    run_output_with_timeout(options, args, PROBE_TIMEOUT).await
}

async fn run_output_with_timeout(
    options: &LaunchOptions,
    args: &[&str],
    timeout: Duration,
) -> Result<(bool, String, String), String> {
    run_output_detailed(options, args, timeout)
        .await
        .map_err(ProbeRunError::into_message)
}

async fn run_output_detailed(
    options: &LaunchOptions,
    args: &[&str],
    timeout: Duration,
) -> Result<(bool, String, String), ProbeRunError> {
    let mut launch = crate::process::Launch::new(&options.binary);
    launch.args = args.iter().map(std::ffi::OsString::from).collect();
    launch.nice = options.nice;
    launch.kill_grace = Duration::from_secs(1);
    let (removed, set) = cli_env(options);
    launch.env_remove = removed;
    launch.env_remove_prefixes = crate::launch::REMOVED_ENV_PREFIXES
        .map(String::from)
        .to_vec();
    launch.env_set = set
        .into_iter()
        .map(|(k, v)| (std::ffi::OsString::from(k), std::ffi::OsString::from(v)))
        .collect();

    let mut child = crate::process::ChildProcess::spawn(&launch).map_err(|error| {
        let msg = error.to_string();
        match error.kind() {
            std::io::ErrorKind::NotFound => ProbeRunError::NotFound(msg),
            std::io::ErrorKind::PermissionDenied => ProbeRunError::PermissionDenied(msg),
            _ => ProbeRunError::SpawnFailed(msg),
        }
    })?;
    // Close stdin immediately so a child reading stdin sees EOF (matching Stdio::null).
    drop(child.take_stdin());
    let stdout_pipe = child.take_stdout();
    let mut stderr_closed = child.stderr_closed();

    let read_and_wait = async {
        let stdout = read_bounded_stdout(stdout_pipe, MAX_PROBE_OUTPUT_BYTES).await;
        let status = child.wait().await;
        (stdout, status)
    };

    match tokio::time::timeout(timeout, read_and_wait).await {
        Ok((stdout, status)) => {
            child.terminate_group().await;
            let _ = tokio::time::timeout(
                Duration::from_millis(250),
                stderr_closed.wait_for(|closed| *closed),
            )
            .await;
            let stderr = child.stderr_tail();
            Ok((status.is_some_and(|s| s.success()), stdout, stderr))
        }
        Err(_) => {
            child.terminate_group().await;
            Err(ProbeRunError::TimedOut(format!(
                "{} {} timed out",
                options.binary.display(),
                args.join(" ")
            )))
        }
    }
}

/// Runs `claude <args>` with the instance's environment; (success, stdout).
pub(crate) async fn run(options: &LaunchOptions, args: &[&str]) -> Result<(bool, String), String> {
    let (ok, stdout, _stderr) = run_output(options, args).await?;
    Ok((ok, stdout))
}

const MAX_VERSION_SCAN_BYTES: usize = 64 * 1024;
const MAX_VERSION_LEN: usize = 64;

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// Extract a bounded semver token (`2.1.332 (Claude Code)` -> `2.1.332`), ignoring leading
/// timestamps or diagnostics on stderr.
pub(crate) fn parse_version(text: &str) -> Option<String> {
    let bounded = match text
        .char_indices()
        .take_while(|(i, _)| *i < MAX_VERSION_SCAN_BYTES)
        .last()
    {
        Some((i, c)) => &text[..i + c.len_utf8()],
        None => return None,
    };
    let clean = strip_ansi(bounded);
    let bytes = clean.as_bytes();
    let is_before_edge =
        |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-');
    let is_after_edge = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-');
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'-';

    let mut i = 0;
    while i < bytes.len() {
        if i > 0 && is_before_edge(bytes[i - 1]) {
            i += 1;
            continue;
        }
        let mut cursor = i;
        if matches!(bytes.get(cursor), Some(b'v' | b'V')) {
            cursor += 1;
        }
        let ver_start = cursor;
        let mut ok = true;
        for part in 0..3 {
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor == start {
                ok = false;
                break;
            }
            if part < 2 {
                if bytes.get(cursor) != Some(&b'.') {
                    ok = false;
                    break;
                }
                cursor += 1;
            }
        }
        if !ok {
            i += 1;
            continue;
        }
        if bytes.get(cursor) == Some(&b'-') {
            let mut sub = cursor + 1;
            let valid = loop {
                let seg_start = sub;
                while sub < bytes.len() && is_ident(bytes[sub]) {
                    sub += 1;
                }
                if sub == seg_start {
                    break false;
                }
                if bytes.get(sub) == Some(&b'.') && bytes.get(sub + 1).is_some_and(|&b| is_ident(b))
                {
                    sub += 1;
                } else {
                    break true;
                }
            };
            if valid {
                cursor = sub;
            }
        }
        if bytes.get(cursor) == Some(&b'+') {
            let mut sub = cursor + 1;
            let valid = loop {
                let seg_start = sub;
                while sub < bytes.len() && is_ident(bytes[sub]) {
                    sub += 1;
                }
                if sub == seg_start {
                    break false;
                }
                if bytes.get(sub) == Some(&b'.') && bytes.get(sub + 1).is_some_and(|&b| is_ident(b))
                {
                    sub += 1;
                } else {
                    break true;
                }
            };
            if valid {
                cursor = sub;
            }
        }
        let after_blocked = bytes.get(cursor).is_some_and(|&b| is_after_edge(b));
        let dotted_word = bytes.get(cursor) == Some(&b'.')
            && bytes
                .get(cursor + 1)
                .is_some_and(|&b| b.is_ascii_alphanumeric());
        if !after_blocked && !dotted_word {
            let candidate = &clean[ver_start..cursor];
            if !candidate.is_empty() && candidate.len() <= MAX_VERSION_LEN {
                return Some(candidate.to_owned());
            }
        }
        i += 1;
    }
    None
}

fn version_parts(version: &str) -> Vec<u64> {
    version
        .split(['.', '-'])
        .take(3)
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

/// Models for this CLI version from the bundled manifest.
pub fn manifest_models(version: Option<&str>) -> Vec<ServerProviderModel> {
    let manifest: Value = serde_json::from_str(MANIFEST).unwrap_or(Value::Null);
    let default = manifest
        .pointer("/defaults/chat")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let installed = version.map(version_parts);
    let Some(models) = manifest.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter(|model| {
            let min = model
                .pointer("/adapter/claudeCode/minVersion")
                .and_then(Value::as_str);
            match (min, &installed) {
                (Some(min), Some(installed)) => version_parts(min) <= *installed,
                _ => true,
            }
        })
        .filter_map(|model| {
            let slug = model.get("slug")?.as_str()?.to_string();
            let capabilities = model
                .get("profile")
                .and_then(Value::as_str)
                .and_then(|profile| manifest.pointer(&format!("/profiles/{profile}/capabilities")))
                .and_then(|value| serde_json::from_value::<ModelCapabilities>(value.clone()).ok());
            Some(ServerProviderModel {
                name: model
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&slug)
                    .to_string(),
                short_name: None,
                sub_provider: None,
                aliases: model
                    .get("aliases")
                    .and_then(|a| serde_json::from_value::<Vec<String>>(a.clone()).ok()),
                badge: None,
                is_custom: false,
                is_default: (slug == default).then_some(true),
                is_legacy: (model.get("status").and_then(Value::as_str) == Some("legacy"))
                    .then_some(true),
                supports_text_generation: None,
                capabilities,
                slug,
            })
        })
        .collect()
}

fn auth(status: ServerProviderAuthStatus) -> ServerProviderAuth {
    ServerProviderAuth {
        status,
        auth_type: None,
        label: None,
        email: None,
        action: None,
        can_logout: None,
        subscription_sharing: None,
        profile_id: None,
        workspace_id: None,
        endpoint: None,
    }
}

struct AuthProbeStatus {
    auth: ServerProviderAuth,
    supports_rate_limits: bool,
}

fn is_first_party_api_provider(api_provider: &str) -> bool {
    let trimmed = api_provider.trim();
    trimmed.eq_ignore_ascii_case("firstparty") || trimmed.eq_ignore_ascii_case("first_party")
}

/// Canonical `(auth_type, label)` for cloud backends (v1 `apiProviderAuthMetadata`,
/// `ClaudeProvider.ts:212-233`, extended for Vertex and Foundry).
fn cloud_api_provider_metadata(api_provider: &str) -> Option<(&'static str, &'static str)> {
    match api_provider.trim().to_ascii_lowercase().as_str() {
        "bedrock" => Some(("bedrock", "Amazon Bedrock")),
        "vertex" => Some(("vertex", "Google Vertex AI")),
        "foundry" => Some(("foundry", "Microsoft Foundry")),
        _ => None,
    }
}

/// Apply cloud/third-party `apiProvider` metadata (`status = Authenticated`, `can_logout = false`,
/// and canonical `auth_type` / `label` for Bedrock, Vertex, and Foundry). Returns `true` when
/// `api_provider` identifies a non-first-party provider.
fn apply_cloud_api_provider(auth: &mut ServerProviderAuth, api_provider: &str) -> bool {
    let trimmed = api_provider.trim();
    if trimmed.is_empty() || is_first_party_api_provider(trimmed) {
        return false;
    }
    auth.status = ServerProviderAuthStatus::Authenticated;
    auth.can_logout = Some(false);
    if let Some((auth_type, label)) = cloud_api_provider_metadata(trimmed) {
        auth.auth_type = Some(auth_type.to_owned());
        auth.label = Some(label.to_owned());
    }
    true
}

/// Parse `claude auth status` JSON.
pub fn parse_auth_status(text: &str) -> ServerProviderAuth {
    parse_auth_status_with_meta(text).auth
}

fn parse_auth_status_with_meta(text: &str) -> AuthProbeStatus {
    let Ok(value) = serde_json::from_str::<Value>(text.trim()) else {
        return AuthProbeStatus {
            auth: auth(ServerProviderAuthStatus::Unknown),
            supports_rate_limits: false,
        };
    };
    let status = match value.get("loggedIn").and_then(Value::as_bool) {
        Some(true) => ServerProviderAuthStatus::Authenticated,
        Some(false) => ServerProviderAuthStatus::Unauthenticated,
        None => ServerProviderAuthStatus::Unknown,
    };
    let mut result = auth(status);
    let non_empty = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let method = non_empty("authMethod").filter(|method| *method != "none");
    result.auth_type = method.map(str::to_owned);
    result.email = non_empty("email").map(str::to_owned);
    // The organization the login works in (lane goat2_p6_fleet_usage): with the email it names the
    // account whose limits these are, so one email in two organizations stays two accounts (v1
    // read the same id from the Claude config, ClaudeDriver.ts:270).
    result.workspace_id = non_empty("orgId").map(str::to_owned);
    result.label = non_empty("subscriptionType")
        .or_else(|| non_empty("orgName"))
        .map(str::to_owned);
    let api_provider = non_empty("apiProvider");
    let first_party_provider = api_provider.is_none_or(is_first_party_api_provider);
    let external_key_source = value
        .get("apiKeySource")
        .and_then(Value::as_str)
        .is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "env"
                    | "env_var"
                    | "anthropic_api_key"
                    | "anthropic_auth_token"
                    | "apikeyhelper"
                    | "api_key_helper"
            )
        });
    let third_party_or_key_method = method.is_some_and(|m| {
        matches!(
            m.to_ascii_lowercase().as_str(),
            "api_key"
                | "third_party"
                | "bedrock"
                | "vertex"
                | "foundry"
                | "apikeyhelper"
                | "api_key_helper"
        )
    });
    // Allowlist of stored OAuth methods that `claude auth logout` can actually sign out.
    // Excludes third_party/bedrock/vertex/foundry, oauth_token (CLAUDE_CODE_OAUTH_TOKEN),
    // apiKeyHelper, and env API key overrides.
    let logoutable_method = method.is_some_and(|m| {
        matches!(
            m.to_ascii_lowercase().as_str(),
            "claude.ai" | "claude_ai" | "oauth"
        )
    });
    result.can_logout = match result.status {
        ServerProviderAuthStatus::Authenticated => {
            Some(logoutable_method && first_party_provider && !external_key_source)
        }
        ServerProviderAuthStatus::Unauthenticated => Some(false),
        ServerProviderAuthStatus::Unknown => None,
    };
    if let Some(provider) = api_provider {
        apply_cloud_api_provider(&mut result, provider);
    } else if result.status == ServerProviderAuthStatus::Authenticated
        && let Some(method_name) = method
        && cloud_api_provider_metadata(method_name).is_some()
    {
        apply_cloud_api_provider(&mut result, method_name);
    }
    let supports_rate_limits = result.status == ServerProviderAuthStatus::Authenticated
        && first_party_provider
        && !external_key_source
        && !third_party_or_key_method;
    AuthProbeStatus {
        auth: result,
        supports_rate_limits,
    }
}

fn env_value(options: &LaunchOptions, key: &str) -> Option<String> {
    let (removed, set) = cli_env(options);
    if let Some((_, val)) = set.iter().rev().find(|(k, _)| {
        if cfg!(windows) {
            k.eq_ignore_ascii_case(key)
        } else {
            k == key
        }
    }) {
        return Some(val.clone());
    }
    if removed.iter().any(|k| k == key) {
        return None;
    }
    std::env::var(key).ok()
}

fn selected_home(home: Option<String>, user_profile: Option<String>) -> Option<std::path::PathBuf> {
    home.filter(|v| !v.is_empty())
        .or_else(|| user_profile.filter(|v| !v.is_empty()))
        .map(Into::into)
}

/// Discover using the same selected instance environment as the CLI. Keep private config
/// paths out of the catalog, including paths named in skill metadata.
pub(crate) fn skill_discovery_options(
    options: &LaunchOptions,
    cwd: Option<&std::path::Path>,
) -> Option<crate::skills::DiscoveryOptions> {
    let home = selected_home(
        env_value(options, "HOME"),
        env_value(options, "USERPROFILE"),
    )?;
    let config_override =
        env_value(options, "CLAUDE_CONFIG_DIR").filter(|value| !value.trim().is_empty());
    let base = cwd
        .map(std::path::Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())?;
    let config = config_override
        .as_ref()
        .map(|v| {
            let path = std::path::PathBuf::from(v.trim());
            if path.is_absolute() {
                path
            } else {
                base.join(path)
            }
        })
        .unwrap_or_else(|| home.join(".claude"));
    let mut discovery = crate::skills::DiscoveryOptions::new(home, config.clone());
    discovery.private_config = config_override.is_some();
    discovery.cwd = cwd.map(std::path::Path::to_path_buf);
    discovery.launch_args = options.launch_args.clone();
    for key in [
        "CLAUDE_CODE_PLUGIN_DIRS",
        "CLAUDE_CODE_PLUGIN_CACHE_DIR",
        "CLAUDE_CODE_ORGANIZATION_UUID",
        "CLAUDE_CODE_ACCOUNT_UUID",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "ProgramFiles",
        "ProgramData",
    ] {
        if let Some(value) = env_value(options, key) {
            discovery.environment.insert(key.to_owned(), value);
        }
    }
    if cfg!(windows) {
        discovery.set_windows_managed_paths();
    }
    Some(discovery)
}

async fn discover_skills(
    options: &LaunchOptions,
    cwd: Option<&std::path::Path>,
) -> Option<Vec<goat2_contracts::ServerProviderSkill>> {
    let discovery = skill_discovery_options(options, cwd)?;
    let config = discovery.config_dir.clone();
    tokio::task::spawn_blocking(move || {
        let mut private = Vec::new();
        if discovery.private_config {
            private.push(config.to_string_lossy().into_owned());
            if let Ok(real) = std::fs::canonicalize(&config) {
                private.push(real.to_string_lossy().into_owned());
            }
        }
        crate::skills::discover(&discovery)
            .into_iter()
            .filter_map(|skill| {
                if private
                    .iter()
                    .any(|p| !p.is_empty() && skill.name.contains(p))
                {
                    return None;
                }
                let path = skill.path.to_string_lossy().into_owned();
                let canonical = std::fs::canonicalize(&skill.path).ok();
                let hidden = private.iter().any(|p| {
                    !p.is_empty()
                        && (path.contains(p)
                            || canonical
                                .as_ref()
                                .is_some_and(|v| v.to_string_lossy().contains(p)))
                });
                let path = if hidden {
                    let encoded: String = skill
                        .name
                        .as_bytes()
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    format!("claude://skill/{encoded}")
                } else {
                    path
                };
                let description = skill.description.map(|mut value| {
                    for p in &private {
                        if !p.is_empty() {
                            value = value.replace(p, "[redacted]");
                        }
                    }
                    value
                });
                Some(goat2_contracts::ServerProviderSkill {
                    name: skill.name,
                    path,
                    description,
                    scope: Some(
                        match skill.scope {
                            crate::skills::Scope::User => "user",
                            crate::skills::Scope::Project => "project",
                        }
                        .into(),
                    ),
                    enabled: skill.enabled,
                    display_name: None,
                    short_description: None,
                    user_invocation_only: skill.user_invocation_only.then_some(true),
                    user_invocable: (!skill.user_invocable).then_some(false),
                })
            })
            .collect()
    })
    .await
    .ok()
}

fn has_env_keys(options: &LaunchOptions, keys: &[&str]) -> bool {
    keys.iter()
        .any(|key| env_value(options, key).is_some_and(|v| !v.trim().is_empty()))
}

fn is_truthy_env(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Detect cloud backend env flags (`CLAUDE_CODE_USE_BEDROCK=1`, `CLAUDE_CODE_USE_VERTEX=1`,
/// `CLAUDE_CODE_USE_FOUNDRY=1`).
fn configured_cloud_api_provider(options: &LaunchOptions) -> Option<&'static str> {
    for (env_key, provider) in [
        ("CLAUDE_CODE_USE_BEDROCK", "bedrock"),
        ("CLAUDE_CODE_USE_VERTEX", "vertex"),
        ("CLAUDE_CODE_USE_FOUNDRY", "foundry"),
    ] {
        if env_value(options, env_key).is_some_and(|v| is_truthy_env(&v)) {
            return Some(provider);
        }
    }
    None
}

/// Whether the launch environment supplies `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, or
/// `CLAUDE_CODE_OAUTH_TOKEN` (env credentials that `claude auth logout` cannot clear).
fn has_env_anthropic_override(options: &LaunchOptions) -> bool {
    has_env_keys(
        options,
        &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ],
    )
}

/// Whether the launch environment supplies a direct API key (`ANTHROPIC_API_KEY` or
/// `ANTHROPIC_AUTH_TOKEN`), which has no Claude.ai subscription rate limits.
fn has_env_api_key(options: &LaunchOptions) -> bool {
    has_env_keys(options, &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"])
}

/// The Claude home the instance environment sets (the host's `<dataDir>/claude-home` or an
/// instance's own home); a `CLAUDE_CONFIG_DIR` the host merely inherited is not GOAT's home.
fn instance_config_dir(options: &LaunchOptions) -> Option<&str> {
    options
        .env
        .iter()
        .rev()
        .find(|(k, _)| {
            if cfg!(windows) {
                k.eq_ignore_ascii_case("CLAUDE_CONFIG_DIR")
            } else {
                k == "CLAUDE_CONFIG_DIR"
            }
        })
        .map(|(_, v)| v.as_str())
}

/// The signed-out message without an instance Claude home: GOAT's own sign-in.
const SIGNED_OUT_MESSAGE: &str =
    "Claude Code is not signed in for GOAT. Sign in from Settings > Providers > Claude.";

/// The probe's signed-out message. GOAT runs Claude with its own home (`CLAUDE_CONFIG_DIR`; the
/// default instance's is `<dataDir>/claude-home`), so a plain `claude auth login` in a terminal
/// signs in to `~/.claude` and the probe keeps reporting signed out. The message points at GOAT's
/// sign-in first (Settings > Providers > Claude, on every OS). When the home is a path under the
/// person's home that ends in `claude-home`, it also names the terminal command with that
/// home-relative path; any other home gets a path-free hint. Probe output never carries an absolute
/// path, user name or instance folder (probe results are relayed to other machines).
fn signed_out_probe_message(
    config_dir: Option<&str>,
    user_home: Option<&str>,
    windows: bool,
) -> String {
    let Some(dir) = config_dir.map(str::trim).filter(|dir| !dir.is_empty()) else {
        return SIGNED_OUT_MESSAGE.to_string();
    };
    let normalize = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/');
        if windows {
            path.to_ascii_lowercase()
        } else {
            path.to_owned()
        }
    };
    let relative = user_home
        .map(str::trim)
        .filter(|home| !home.is_empty())
        .and_then(|home| {
            let (dir_key, home_key) = (normalize(dir), normalize(home));
            let rest = dir_key.strip_prefix(&home_key)?.strip_prefix('/')?;
            // Keep the original spelling of the part under home.
            let original = dir.replace('\\', "/");
            let original = original.trim_end_matches('/');
            Some(original[original.len() - rest.len()..].to_owned())
        })
        .map(|rest| rest.split('/').map(str::to_owned).collect::<Vec<_>>())
        .filter(|parts| {
            parts.last().is_some_and(|last| last == "claude-home")
                && parts.iter().all(|part| {
                    !part.is_empty()
                        && part != ".."
                        && part
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                })
        });
    let Some(parts) = relative else {
        return format!(
            "{SIGNED_OUT_MESSAGE} GOAT keeps this sign-in in this instance's Claude home (CLAUDE_CONFIG_DIR), separate from the `claude` command in your own terminal."
        );
    };
    let command = if windows {
        format!(
            "$env:CLAUDE_CONFIG_DIR = \"$env:USERPROFILE\\{}\"; claude auth login",
            parts.join("\\")
        )
    } else {
        format!(
            "CLAUDE_CONFIG_DIR=\"$HOME/{}\" claude auth login",
            parts.join("/")
        )
    };
    format!(
        "{SIGNED_OUT_MESSAGE} Or run `{command}` in a terminal on this machine, then check again; a plain `claude auth login` signs in to ~/.claude instead."
    )
}

async fn probe_core(options: &LaunchOptions) -> (ProviderProbeResult, bool) {
    let checked_at = util::now_rfc3339();
    let binary_path = {
        let display = options.binary.display().to_string();
        let trimmed = display.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    };
    let version = match run_output_detailed(options, &["--version"], PROBE_TIMEOUT).await {
        Ok((true, stdout, stderr)) => parse_version(&stdout).or_else(|| parse_version(&stderr)),
        Err(ProbeRunError::NotFound(_)) => {
            return (
                ProviderProbeResult {
                    slash_commands: None,
                    skills: None,
                    installed: false,
                    version: None,
                    installed_version: None,
                    cli: Some(ServerProviderCli::Missing),
                    binary_path,
                    status: ServerProviderState::Error,
                    auth: auth(ServerProviderAuthStatus::Unknown),
                    models: Vec::new(),
                    checked_at,
                    message: Some(format!(
                        "Claude Code CLI was not found at {}. Install it or set the binary path.",
                        options.binary.display()
                    )),
                },
                false,
            );
        }
        other => {
            let detail = match other {
                Ok((false, stdout, stderr)) => {
                    let snippet = stderr.trim();
                    let snippet = if snippet.is_empty() {
                        stdout.trim()
                    } else {
                        snippet
                    };
                    let first = snippet.lines().next().unwrap_or("").trim();
                    let bounded: String = first.chars().take(180).collect();
                    if bounded.is_empty() {
                        format!(
                            "Claude Code CLI at {} failed to run `--version`. Check its permissions and runtime PATH.",
                            options.binary.display()
                        )
                    } else {
                        format!(
                            "Claude Code CLI at {} failed to run: {}",
                            options.binary.display(),
                            goat2_secret_redaction::redact_diagnostic(&bounded)
                        )
                    }
                }
                Err(ProbeRunError::PermissionDenied(_)) => format!(
                    "Claude Code CLI at {} could not be executed (permission denied). Check file permissions.",
                    options.binary.display()
                ),
                Err(ProbeRunError::TimedOut(_)) => format!(
                    "Claude Code CLI at {} timed out while checking its version.",
                    options.binary.display()
                ),
                Err(ProbeRunError::SpawnFailed(msg)) => format!(
                    "Claude Code CLI at {} failed to start: {}",
                    options.binary.display(),
                    goat2_secret_redaction::redact_diagnostic(&msg)
                ),
                Ok((true, _, _)) | Err(ProbeRunError::NotFound(_)) => unreachable!(),
            };
            return (
                ProviderProbeResult {
                    slash_commands: None,
                    skills: None,
                    installed: true,
                    version: None,
                    installed_version: None,
                    cli: Some(ServerProviderCli::Present),
                    binary_path,
                    status: ServerProviderState::Error,
                    auth: auth(ServerProviderAuthStatus::Unknown),
                    models: Vec::new(),
                    checked_at,
                    message: Some(detail),
                },
                false,
            );
        }
    };
    let meta = match run(options, &["auth", "status"]).await {
        Ok((_, stdout)) => parse_auth_status_with_meta(&stdout),
        Err(_) => AuthProbeStatus {
            auth: auth(ServerProviderAuthStatus::Unknown),
            supports_rate_limits: false,
        },
    };
    let mut auth = meta.auth;
    let mut supports_rate_limits = meta.supports_rate_limits && !has_env_api_key(options);
    if let Some(cloud_provider) = configured_cloud_api_provider(options) {
        if auth
            .auth_type
            .as_deref()
            .and_then(cloud_api_provider_metadata)
            .is_none()
        {
            apply_cloud_api_provider(&mut auth, cloud_provider);
        }
        supports_rate_limits = false;
    }
    if auth.status == ServerProviderAuthStatus::Authenticated
        && auth.can_logout == Some(true)
        && has_env_anthropic_override(options)
    {
        auth.can_logout = Some(false);
    }
    let (status, message) = match auth.status {
        ServerProviderAuthStatus::Authenticated => (ServerProviderState::Ready, None),
        ServerProviderAuthStatus::Unauthenticated => (
            ServerProviderState::Error,
            Some(signed_out_probe_message(
                instance_config_dir(options),
                env_value(options, if cfg!(windows) { "USERPROFILE" } else { "HOME" }).as_deref(),
                cfg!(windows),
            )),
        ),
        ServerProviderAuthStatus::Unknown => (
            ServerProviderState::Warning,
            Some("Could not verify Claude authentication status.".to_string()),
        ),
    };
    (
        ProviderProbeResult {
            slash_commands: Some(parse_initialization_commands(&Value::Null)),
            skills: discover_skills(options, None).await,
            installed: true,
            models: manifest_models(version.as_deref()),
            version,
            installed_version: None,
            cli: Some(ServerProviderCli::Present),
            binary_path,
            status,
            auth,
            checked_at,
            message,
        },
        supports_rate_limits,
    )
}

/// Probe the CLI (`--version` + `auth status`).
pub async fn probe(options: &LaunchOptions) -> ProviderProbeResult {
    probe_core(options).await.0
}

/// RAII guard that kills the probe child's entire process group on drop (including timeout or
/// cancelled futures) so a `get_usage` probe can never orphan child processes.
struct ProbeChildGuard {
    child: tokio::process::Child,
    #[cfg(unix)]
    pgid: Option<u32>,
}

impl ProbeChildGuard {
    fn new(child: tokio::process::Child) -> Self {
        #[cfg(unix)]
        let pgid = child.id();
        Self {
            child,
            #[cfg(unix)]
            pgid,
        }
    }

    fn kill_now(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            // SAFETY: plain syscall on our own child's process group id (created via process_group(0)).
            unsafe {
                let _ = libc::kill(-(pgid as libc::pid_t), libc::SIGKILL);
            }
        }
        let _ = self.child.start_kill();
    }

    async fn cleanup(mut self) {
        self.kill_now();
        let _ = self.child.wait().await;
        #[cfg(unix)]
        {
            self.pgid = None;
        }
    }
}

impl Drop for ProbeChildGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

/// Read one `\n`-delimited line from `reader` with strict per-line and total byte caps so noisy
/// or malformed probe stdout cannot cause unbounded allocation.
async fn read_capped_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    total_read: &mut usize,
    max_line: usize,
    max_total: usize,
) -> Result<Option<String>, String> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|e| format!("read probe stdout: {e}"))?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let take = newline_pos.map_or(available.len(), |idx| idx + 1);
        *total_read = total_read.saturating_add(take);
        if *total_read > max_total {
            return Err("claude probe stdout exceeded total byte cap".to_string());
        }
        let slice = &available[..take];
        let content_len = if newline_pos.is_some() {
            take - 1
        } else {
            take
        };
        if buf.len().saturating_add(content_len) > max_line {
            return Err("claude probe stdout line exceeded maximum size".to_string());
        }
        buf.extend_from_slice(&slice[..content_len]);
        reader.consume(take);
        if newline_pos.is_some() {
            break;
        }
    }
    if buf.ends_with(b"\r") {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| "claude probe stdout was not UTF-8".to_string())
}

enum UsageProbeError {
    TimedOut,
    Failed,
}

struct ControlProbeResult {
    init: Option<Value>,
    usage: Option<Result<Value, UsageProbeError>>,
}

fn parse_initialization_commands(init: &Value) -> Vec<ServerProviderSlashCommand> {
    let mut commands = vec![ServerProviderSlashCommand {
        name: "compact".into(),
        description: Some("Summarize the conversation and reduce context usage".into()),
        input: None,
    }];
    for value in init
        .get("commands")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(name) = value
            .get("name")
            .and_then(Value::as_str)
            .map(|value| value.trim_matches(goat2_contracts::is_ecmascript_whitespace))
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        let description = value
            .get("description")
            .and_then(Value::as_str)
            .map(|value| value.trim_matches(goat2_contracts::is_ecmascript_whitespace))
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        let input = value
            .get("argumentHint")
            .and_then(Value::as_str)
            .map(|value| value.trim_matches(goat2_contracts::is_ecmascript_whitespace))
            .filter(|v| !v.is_empty())
            .map(|hint| ServerProviderSlashCommandInput {
                hint: hint.to_owned(),
            });
        if let Some(existing) = commands
            .iter_mut()
            .find(|item| item.name.to_lowercase() == name.to_lowercase())
        {
            if existing.description.is_none() {
                existing.description = description;
            }
            if existing.input.is_none() {
                existing.input = input;
            }
        } else {
            commands.push(ServerProviderSlashCommand {
                name: name.to_owned(),
                description,
                input,
            });
        }
    }
    commands
}

pub async fn probe_workspace(
    options: &LaunchOptions,
    cwd: &str,
) -> goat2_engine_api::WorkspaceProbeResult {
    let path = std::path::Path::new(cwd);
    let missing = matches!(path.try_exists(), Ok(false));
    let init = if missing {
        None
    } else {
        probe_control_initialize_and_usage(options, false, MAX_CONTROL_BUDGET, Some(path))
            .await
            .init
    };
    goat2_engine_api::WorkspaceProbeResult {
        slash_commands: Some(parse_initialization_commands(
            init.as_ref().unwrap_or(&Value::Null),
        )),
        slash_commands_pending: !missing && init.is_none(),
        skills: if missing {
            None
        } else {
            discover_skills(options, Some(path)).await
        },
        checked_at: util::now_rfc3339(),
    }
}

/// Short-lived stdio control probe: `initialize` (to read live `models` and `account`) and, when
/// `include_usage` is true, `get_usage { skip_behaviors: true }` over the SAME isolated child
/// (v1 `probeClaudeCapabilities`, `ClaudeProvider.ts:539-610`). Runs isolated in `temp_dir`, in
/// its own process group with RAII kill-on-drop, and reads stdout with strict byte caps.
async fn probe_control_initialize_and_usage(
    options: &LaunchOptions,
    include_usage: bool,
    timeout: Duration,
    cwd: Option<&std::path::Path>,
) -> ControlProbeResult {
    let mut command = Command::new(&options.binary);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    command
        .args(probe_args(crate::text_generation::has_managed_mcp_config()))
        .current_dir(
            cwd.map(std::path::Path::to_path_buf)
                .unwrap_or_else(std::env::temp_dir),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    goat2_engine_api::process::scrub_host_runtime_env(command.as_std_mut());
    let (removed, set) = cli_env(options);
    for name in removed {
        command.env_remove(name);
    }
    for (key, value) in set {
        command.env(key, value);
    }
    // Applied after instance env so probe isolation cannot be defeated by instance variables.
    command.env("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
    command.env("CLAUDE_CODE_AUTO_CONNECT_IDE", "0");
    command.env("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1");
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);

    let child = match goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()) {
        Ok(child) => child,
        Err(_) => {
            return ControlProbeResult {
                init: None,
                usage: include_usage.then_some(Err(UsageProbeError::Failed)),
            };
        }
    };
    let mut guard = ProbeChildGuard::new(child);
    let Some(mut stdin) = guard.child.stdin.take() else {
        guard.cleanup().await;
        return ControlProbeResult {
            init: None,
            usage: include_usage.then_some(Err(UsageProbeError::Failed)),
        };
    };
    let Some(stdout) = guard.child.stdout.take() else {
        drop(stdin);
        guard.cleanup().await;
        return ControlProbeResult {
            init: None,
            usage: include_usage.then_some(Err(UsageProbeError::Failed)),
        };
    };

    // Kept outside the timeout future so a successful `initialize` payload is preserved even if a
    // subsequent `get_usage` request fails or times out.
    let mut init_response: Option<Value> = None;
    let outcome = {
        let init_slot = &mut init_response;
        let exchange = async {
            let mut reader = BufReader::new(stdout);
            let mut total_read = 0usize;

            let init_req =
                protocol::control_request("probe_init", json!({"subtype": "initialize"}));
            stdin
                .write_all(format!("{init_req}\n").as_bytes())
                .await
                .map_err(|e| format!("write initialize: {e}"))?;
            stdin
                .flush()
                .await
                .map_err(|e| format!("flush initialize: {e}"))?;

            loop {
                let Some(line) = read_capped_line(
                    &mut reader,
                    &mut total_read,
                    MAX_PROBE_LINE_BYTES,
                    MAX_PROBE_TOTAL_BYTES,
                )
                .await?
                else {
                    return Err("claude probe exited before initialize".to_string());
                };
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(Inbound::ControlResponse { request_id, result }) =
                    protocol::parse_line(&line)
                    && request_id == "probe_init"
                {
                    let init_val = result?;
                    *init_slot = Some(init_val);
                    break;
                }
            }

            if !include_usage {
                return Ok(None);
            }

            let usage_req = protocol::control_request(
                "probe_usage",
                json!({"subtype": "get_usage", "skip_behaviors": true}),
            );
            stdin
                .write_all(format!("{usage_req}\n").as_bytes())
                .await
                .map_err(|e| format!("write get_usage: {e}"))?;
            stdin
                .flush()
                .await
                .map_err(|e| format!("flush get_usage: {e}"))?;

            loop {
                let Some(line) = read_capped_line(
                    &mut reader,
                    &mut total_read,
                    MAX_PROBE_LINE_BYTES,
                    MAX_PROBE_TOTAL_BYTES,
                )
                .await?
                else {
                    return Err("claude probe exited before get_usage".to_string());
                };
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(Inbound::ControlResponse { request_id, result }) =
                    protocol::parse_line(&line)
                    && request_id == "probe_usage"
                {
                    return result.map(Some);
                }
            }
        };

        match tokio::time::timeout(timeout, exchange).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) => Err(UsageProbeError::Failed),
            Err(_) => Err(UsageProbeError::TimedOut),
        }
    };
    drop(stdin);
    guard.cleanup().await;

    let usage = if include_usage {
        match outcome {
            Ok(Some(value)) => Some(Ok(value)),
            Ok(None) => Some(Err(UsageProbeError::Failed)),
            Err(err) => Some(Err(err)),
        }
    } else {
        None
    };

    ControlProbeResult {
        init: init_response,
        usage,
    }
}

/// Apply `init.account` fields reported by Claude Code's `initialize` control response.
/// Returns `true` when `init.account.apiProvider` identifies a non-first-party cloud backend.
fn apply_init_account(probe: &mut ProviderProbeResult, init_response: &Value) -> bool {
    let Some(account) = init_response.get("account").and_then(Value::as_object) else {
        return false;
    };
    if probe.auth.email.is_none()
        && let Some(email) = account
            .get("email")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        probe.auth.email = Some(email.to_owned());
    }
    if probe.auth.label.is_none()
        && let Some(sub) = account
            .get("subscriptionType")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        probe.auth.label = Some(sub.to_owned());
    }
    if let Some(api_provider) = account
        .get("apiProvider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && apply_cloud_api_provider(&mut probe.auth, api_provider)
    {
        probe.status = ServerProviderState::Ready;
        probe.message = None;
        return true;
    }
    false
}

/// Combined outcome of `probe_with_usage`: provider probe result (with merged live models and
/// cloud auth metadata), usage update, probed scoped limit names, and optional authoritative
/// canonical->wire model routes (`Some(map)` replaces/clears cached routes; `None` preserves
/// cached routes across transient failures/timeouts/unknown auth).
pub struct ClaudeFullProbe {
    pub probe: ProviderProbeResult,
    pub usage: ProbeUsageUpdate,
    pub scoped_limit_names: Option<ClaudeScopedLimitNames>,
    pub model_routes: Option<BTreeMap<String, String>>,
}

/// Probe the CLI and, when authenticated and time budget remains, run a single isolated stdio
/// `initialize` (+ `get_usage` for first-party subscription accounts) control probe
/// (`ClaudeEngineFactory::probe_instance_full`).
pub async fn probe_with_usage(
    options: &LaunchOptions,
    instance_id: &ProviderInstanceId,
) -> ClaudeFullProbe {
    probe_with_usage_budget(
        options,
        instance_id,
        PROBE_FULL_ENVELOPE,
        MAX_CONTROL_BUDGET,
    )
    .await
}

pub(crate) async fn probe_with_usage_budget(
    options: &LaunchOptions,
    instance_id: &ProviderInstanceId,
    envelope: Duration,
    max_control_budget: Duration,
) -> ClaudeFullProbe {
    let started = Instant::now();
    let (mut probe, mut supports_rate_limits) = probe_core(options).await;
    if !probe.installed || probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
        return ClaudeFullProbe {
            probe,
            usage: ProbeUsageUpdate::Clear,
            scoped_limit_names: Some(ClaudeScopedLimitNames::default()),
            model_routes: Some(BTreeMap::new()),
        };
    }
    if probe.auth.status != ServerProviderAuthStatus::Authenticated {
        return ClaudeFullProbe {
            probe,
            usage: ProbeUsageUpdate::Unchanged,
            scoped_limit_names: None,
            model_routes: None,
        };
    }
    let remaining = envelope.saturating_sub(started.elapsed());
    if remaining < MIN_CONTROL_BUDGET {
        return ClaudeFullProbe {
            probe,
            usage: if supports_rate_limits {
                ProbeUsageUpdate::Unchanged
            } else {
                ProbeUsageUpdate::Clear
            },
            scoped_limit_names: (!supports_rate_limits).then(ClaudeScopedLimitNames::default),
            model_routes: None,
        };
    }
    let control_budget = remaining.min(max_control_budget);
    let control =
        probe_control_initialize_and_usage(options, supports_rate_limits, control_budget, None)
            .await;
    probe.slash_commands = Some(parse_initialization_commands(
        control.init.as_ref().unwrap_or(&Value::Null),
    ));
    let model_routes = if let Some(init_response) = &control.init {
        if apply_init_account(&mut probe, init_response) {
            supports_rate_limits = false;
        }
        let reported = parse_reported_models(init_response);
        if !reported.is_empty() {
            let base = std::mem::take(&mut probe.models);
            let (merged, routes) = merge_reported_models(base, &reported);
            probe.models = merged;
            Some(routes)
        } else {
            Some(BTreeMap::new())
        }
    } else {
        None
    };
    let (usage, scoped_limit_names) = if !supports_rate_limits {
        (
            ProbeUsageUpdate::Clear,
            Some(ClaudeScopedLimitNames::default()),
        )
    } else {
        match control.usage {
            Some(Ok(response)) => {
                let checked_at = util::now_rfc3339();
                match claude_usage_response_to_outcome(instance_id.clone(), &response, checked_at) {
                    ClaudeUsageProbeOutcome::Unsupported => (
                        ProbeUsageUpdate::Clear,
                        Some(ClaudeScopedLimitNames::default()),
                    ),
                    ClaudeUsageProbeOutcome::Snapshot { snapshot, names } => {
                        (ProbeUsageUpdate::Snapshot(snapshot), Some(names))
                    }
                }
            }
            other => {
                let detail = match other {
                    Some(Err(UsageProbeError::TimedOut)) => {
                        Some("Claude rate-limits check timed out".to_owned())
                    }
                    Some(Err(UsageProbeError::Failed)) | None => {
                        Some("Claude rate-limits check failed".to_owned())
                    }
                    Some(Ok(_)) => unreachable!(),
                };
                (
                    ProbeUsageUpdate::Snapshot(unavailable_usage_snapshot(
                        instance_id.clone(),
                        util::now_rfc3339(),
                        detail,
                    )),
                    None,
                )
            }
        }
    };
    ClaudeFullProbe {
        probe,
        usage,
        scoped_limit_names,
        model_routes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #4441 (Bongrak): GOAT's sign-in first; GOAT's `claude-home` under the person's home also gets
    /// the platform command with a home-relative path; no absolute path or user name ever.
    #[test]
    fn signed_out_message_points_at_goat_claude_home() {
        assert_eq!(
            signed_out_probe_message(None, Some("/Users/fixture"), false),
            SIGNED_OUT_MESSAGE
        );
        assert_eq!(
            signed_out_probe_message(Some("  "), Some(r"C:\Users\Fixture"), true),
            SIGNED_OUT_MESSAGE
        );
        let windows = signed_out_probe_message(
            Some(r"C:\Users\Fixture\.goat2\claude-home"),
            Some(r"c:\users\fixture"),
            true,
        );
        assert!(windows.starts_with(SIGNED_OUT_MESSAGE), "{windows}");
        assert!(
            windows.contains(
                r#"`$env:CLAUDE_CONFIG_DIR = "$env:USERPROFILE\.goat2\claude-home"; claude auth login`"#
            ),
            "{windows}"
        );
        assert!(!windows.contains("Fixture"), "user name leaked: {windows}");
        let unix = signed_out_probe_message(
            Some("/Users/fixture/.goat2/claude-home/"),
            Some("/Users/fixture"),
            false,
        );
        assert!(unix.starts_with(SIGNED_OUT_MESSAGE), "{unix}");
        assert!(
            unix.contains(r#"`CLAUDE_CONFIG_DIR="$HOME/.goat2/claude-home" claude auth login`"#),
            "{unix}"
        );
        assert!(!unix.contains("/Users/fixture"), "home leaked: {unix}");
        // An instance's own home (or a folder outside home) is never printed.
        for (dir, home) in [
            ("/tmp/goat2-claude-probe/signed-out", "/Users/fixture"),
            ("/Users/fixture/work/signed-out", "/Users/fixture"),
            ("/Users/fixture/a b/claude-home", "/Users/fixture"),
            ("/Users/fixturex/.goat2/claude-home", "/Users/fixture"),
        ] {
            let message = signed_out_probe_message(Some(dir), Some(home), false);
            assert!(message.starts_with(SIGNED_OUT_MESSAGE), "{message}");
            assert!(message.contains("this instance's Claude home"), "{message}");
            assert!(!message.contains("/Users"), "path leaked: {message}");
        }
    }

    #[test]
    fn selected_home_accepts_windows_profile_without_home() {
        assert_eq!(
            selected_home(None, Some("C:/Users/fixture".into())),
            Some("C:/Users/fixture".into())
        );
        assert_eq!(
            selected_home(Some(String::new()), Some("C:/Users/fixture".into())),
            Some("C:/Users/fixture".into())
        );
        assert_eq!(selected_home(None, None), None);
    }

    #[tokio::test]
    async fn discovery_uses_userprofile_when_home_is_empty() {
        let root = std::path::PathBuf::from(
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .unwrap(),
        )
        .join(".cache/goat2/scratch/pc-claude")
        .join(util::uuid());
        let skill = root.join(".claude/skills/profile-skill");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: profile-skill\n---\nFixture\n",
        )
        .unwrap();
        let options = LaunchOptions {
            env: vec![
                ("HOME".into(), String::new()),
                ("USERPROFILE".into(), root.display().to_string()),
                ("CLAUDE_CONFIG_DIR".into(), String::new()),
            ],
            ..LaunchOptions::default()
        };
        let skills = discover_skills(&options, Some(&root)).await.unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(skills.iter().any(|skill| skill.name == "profile-skill"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn machine_and_workspace_probes_return_selected_instance_skills() {
        let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".cache/goat2/scratch/pc-claude")
            .join(util::uuid());
        let config = root.join("private-config");
        let cwd = root.join("worktree");
        let main = root.join("main");
        for (directory, description) in [
            (config.join("skills/user"), "private user"),
            (cwd.join(".claude/skills/worktree"), "worktree"),
            (main.join(".claude/skills/main"), "main"),
        ] {
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(
                directory.join("SKILL.md"),
                format!("---\ndescription: {description}\n---\n"),
            )
            .unwrap();
        }
        let options = LaunchOptions {
            binary: "/usr/bin/true".into(),
            env: vec![
                ("HOME".into(), root.to_string_lossy().into_owned()),
                (
                    "CLAUDE_CONFIG_DIR".into(),
                    config.to_string_lossy().into_owned(),
                ),
            ],
            ..LaunchOptions::default()
        };
        let machine = probe(&options).await.skills.unwrap();
        assert_eq!(
            machine.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["user"]
        );
        assert!(machine[0].path.starts_with("claude://skill/"));
        let workspace = probe_workspace(&options, cwd.to_str().unwrap())
            .await
            .skills
            .unwrap();
        assert_eq!(
            workspace
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["user", "worktree"]
        );
        assert!(
            !serde_json::to_string(&workspace)
                .unwrap()
                .contains(&config.to_string_lossy().to_string())
        );
        assert!(
            probe_workspace(&options, root.join("missing").to_str().unwrap())
                .await
                .skills
                .is_none()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn initialization_commands_keep_order_and_fill_duplicate_metadata() {
        let input = json!({"commands": [
            {"name": " Review "},
            {"name": "review", "description": " Examine changes ", "argumentHint": " branch "},
            {"name": "compact", "description": "duplicate"},
            {"name": " "}
        ]});
        let commands = parse_initialization_commands(&input);
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].name, "compact");
        assert_eq!(commands[1].name, "Review");
        assert_eq!(commands[1].description.as_deref(), Some("Examine changes"));
        assert_eq!(
            commands[1].input.as_ref().map(|v| v.hint.as_str()),
            Some("branch")
        );
    }

    #[tokio::test]
    async fn workspace_initialization_failure_is_pending_but_deleted_cwd_settles() {
        let cwd = std::env::current_dir().unwrap();
        let missing = cwd.join(format!("goat2-missing-{}", util::uuid()));
        assert!(!missing.exists());
        let options = LaunchOptions {
            binary: missing.clone(),
            ..LaunchOptions::default()
        };
        let existing = probe_workspace(&options, cwd.to_str().unwrap()).await;
        assert!(existing.slash_commands_pending);
        assert_eq!(existing.slash_commands.unwrap()[0].name, "compact");
        let deleted = probe_workspace(&options, missing.to_str().unwrap()).await;
        assert!(!deleted.slash_commands_pending);
        assert_eq!(deleted.slash_commands.unwrap()[0].name, "compact");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn workspace_probe_uses_requested_cwd_and_only_initializes() {
        use std::os::unix::fs::PermissionsExt;

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(".cache/goat2/scratch/pc");
        std::fs::create_dir_all(&root).unwrap();
        // The child reports getcwd(), which resolves symlinks (~/.cache/goat2 may link to another volume).
        let root = std::fs::canonicalize(root).unwrap();
        let scratch = Scratch(root.join(format!("claude-workspace-{}", util::uuid())));
        std::fs::create_dir(&scratch.0).unwrap();
        let fake = scratch.0.join("fake-claude");
        let ready = scratch.0.join("ready");
        let release = scratch.0.join("release");
        let request = scratch.0.join("request");
        std::fs::write(&fake, r#"#!/usr/bin/env python3
import json, os, sys, time
with open(os.environ['PC_TEST_READY'], 'w') as f:
    f.write(os.getcwd())
while not os.path.exists(os.environ['PC_TEST_RELEASE']):
    time.sleep(0.005)
line = sys.stdin.readline()
with open(os.environ['PC_TEST_REQUEST'], 'w') as f:
    f.write(line)
frame = json.loads(line)
response = {'type':'control_response','response':{'subtype':'success','request_id':frame['request_id'],'response':{'commands':[{'name':'review'}]}}}
print(json.dumps(response), flush=True)
"#).unwrap();
        let mut permissions = std::fs::metadata(&fake).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&fake, permissions).unwrap();
        let options = LaunchOptions {
            binary: fake,
            env: vec![
                ("PC_TEST_READY".into(), ready.display().to_string()),
                ("PC_TEST_RELEASE".into(), release.display().to_string()),
                ("PC_TEST_REQUEST".into(), request.display().to_string()),
            ],
            ..LaunchOptions::default()
        };
        tokio::time::pause();
        let probe = probe_workspace(&options, scratch.0.to_str().unwrap());
        tokio::pin!(probe);
        let ready_by = Instant::now() + Duration::from_secs(10);
        loop {
            tokio::select! {
                _ = &mut probe => panic!("workspace probe ended before the child was ready"),
                _ = tokio::task::yield_now() => {}
            }
            if ready.exists() {
                break;
            }
            assert!(Instant::now() < ready_by, "fake child did not start");
        }
        std::fs::write(release, b"continue").unwrap();
        tokio::time::resume();
        let result = probe.await;
        assert!(!result.slash_commands_pending);
        assert_eq!(
            result
                .slash_commands
                .unwrap()
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["compact", "review"]
        );
        assert_eq!(
            std::fs::read_to_string(ready).unwrap(),
            scratch.0.to_string_lossy()
        );
        let sent: Value = serde_json::from_str(&std::fs::read_to_string(request).unwrap()).unwrap();
        assert_eq!(
            sent,
            protocol::control_request("probe_init", json!({"subtype": "initialize"}))
        );
    }

    /// Write an executable fake CLI script and wait (bounded, 10 s) until it runs. On Linux a file
    /// that another test thread's forked child still holds open for writing cannot be executed
    /// (ETXTBSY), so a probe started right after the write could see "not installed" (E2's lidge
    /// gate: Error where Ready was expected). The fake proves it starts before any probe deadline
    /// is armed (AGENTS.md: fake child, short deadline).
    #[cfg(unix)]
    fn install_fake_cli(path: &std::path::Path, script: &str) {
        crate::test_script::write_script(path, script);
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let run = std::process::Command::new(path).arg("--version").output();
            if run.as_ref().is_ok_and(|out| out.status.success()) {
                return;
            }
            assert!(
                Instant::now() < until,
                "the fake CLI never ran within 10 s: {run:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn parse_auth_status_populates_can_logout() {
        let oauth = parse_auth_status(
            r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"a@b.com","subscriptionType":"max"}"#,
        );
        assert_eq!(oauth.status, ServerProviderAuthStatus::Authenticated);
        assert_eq!(oauth.can_logout, Some(true));

        let oauth_generic = parse_auth_status(r#"{"loggedIn":true,"authMethod":"oauth"}"#);
        assert_eq!(oauth_generic.can_logout, Some(true));

        for non_logoutable in [
            r#"{"loggedIn":true,"authMethod":"api_key","apiKeySource":"ANTHROPIC_API_KEY"}"#,
            r#"{"loggedIn":true,"authMethod":"oauth_token"}"#,
            r#"{"loggedIn":true,"authMethod":"third_party","apiProvider":"bedrock"}"#,
            r#"{"loggedIn":true,"authMethod":"bedrock"}"#,
            r#"{"loggedIn":true,"authMethod":"vertex"}"#,
            r#"{"loggedIn":true,"authMethod":"foundry"}"#,
            r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"vertex"}"#,
            r#"{"loggedIn":true,"authMethod":"claude.ai","apiKeySource":"apiKeyHelper"}"#,
            r#"{"loggedIn":true,"authMethod":"apiKeyHelper"}"#,
        ] {
            let parsed = parse_auth_status(non_logoutable);
            assert_eq!(
                parsed.status,
                ServerProviderAuthStatus::Authenticated,
                "{non_logoutable}"
            );
            assert_eq!(parsed.can_logout, Some(false), "{non_logoutable}");
        }

        let signed_out = parse_auth_status(r#"{"loggedIn":false,"authMethod":"none"}"#);
        assert_eq!(signed_out.status, ServerProviderAuthStatus::Unauthenticated);
        assert_eq!(signed_out.can_logout, Some(false));

        let unknown = parse_auth_status(r#"{"authMethod":"claude.ai"}"#);
        assert_eq!(unknown.status, ServerProviderAuthStatus::Unknown);
        assert_eq!(unknown.can_logout, None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_with_usage_fetches_get_usage_and_clears_when_signed_out_or_unsupported() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-probe-usage-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let script = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
mode = os.environ.get("FAKE_MODE", "ok")
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    if mode == "signed_out":
        print(json.dumps({"loggedIn": False, "authMethod": "none"}))
    elif mode == "bedrock":
        print(json.dumps({"loggedIn": True, "authMethod": "third_party", "apiProvider": "bedrock"}))
    else:
        print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty", "subscriptionType": "max"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
    elif sub == "get_usage":
        assert frame["request"].get("skip_behaviors") is True
        if mode == "unsupported":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"rate_limits_available": False}}}
        elif mode == "error":
            resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "boom"}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "rate_limits_available": True,
                "rate_limits": {
                    "five_hour": {"utilization": 33, "resets_at": "2026-11-30T15:00:00Z"},
                    "seven_day": {"utilization": 12.5, "resets_at": "2026-12-06T00:00:00Z"},
                    "model_scoped": [{"display_name": "Opus", "utilization": 40, "resets_at": None}],
                    "extra_usage": {"is_enabled": True, "used_credits": 25, "monthly_limit": 100}
                }
            }}}
    else:
        resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "unexpected"}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
        install_fake_cli(&fake_cli, script);

        let make_opts = |mode: &str, extra_env: &[(&str, &str)]| {
            let mut opts = LaunchOptions {
                binary: fake_cli.clone(),
                ..LaunchOptions::default()
            };
            opts.env.push(("FAKE_MODE".into(), mode.into()));
            // Ensure host process credentials / cloud flags cannot leak into test.
            opts.env.push(("ANTHROPIC_API_KEY".into(), String::new()));
            opts.env
                .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
            opts.env
                .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
            opts.env
                .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
            opts.env
                .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
            for (k, v) in extra_env {
                opts.env.push(((*k).into(), (*v).into()));
            }
            opts
        };
        let instance_id = ProviderInstanceId::new("claudeAgent");

        // 1. Authenticated first-party -> Snapshot with 4 windows + scoped name.
        let full = probe_with_usage(&make_opts("ok", &[]), &instance_id).await;
        assert_eq!(full.probe.status, ServerProviderState::Ready);
        assert_eq!(
            full.scoped_limit_names
                .and_then(|n| n.overage_included)
                .as_deref(),
            Some("Opus")
        );
        match full.usage {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(snap.status, None);
                assert_eq!(snap.windows.len(), 4);
                assert_eq!(snap.windows[0].id, "five_hour");
                assert_eq!(snap.windows[0].used_percent, 33.0);
                assert_eq!(snap.windows[1].id, "seven_day");
                assert_eq!(snap.windows[1].used_percent, 12.5);
                assert_eq!(snap.windows[2].id, "seven_day_opus");
                assert_eq!(snap.windows[3].id, "monthly_spend");
                assert_eq!(snap.windows[3].used_percent, 25.0);
            }
            other => panic!("expected snapshot, got {other:?}"),
        }

        // 2. Signed out -> Clear.
        let full = probe_with_usage(&make_opts("signed_out", &[]), &instance_id).await;
        assert_eq!(full.usage, ProbeUsageUpdate::Clear);

        // 3. Third-party Bedrock -> Clear without get_usage + canonical auth metadata.
        let full = probe_with_usage(&make_opts("bedrock", &[]), &instance_id).await;
        assert_eq!(full.usage, ProbeUsageUpdate::Clear);
        assert_eq!(full.probe.auth.auth_type.as_deref(), Some("bedrock"));
        assert_eq!(full.probe.auth.label.as_deref(), Some("Amazon Bedrock"));
        assert_eq!(full.probe.auth.can_logout, Some(false));

        // 4. Direct env API key -> Clear without get_usage.
        let full = probe_with_usage(
            &make_opts("ok", &[("ANTHROPIC_API_KEY", "sk-ant-test")]),
            &instance_id,
        )
        .await;
        assert_eq!(full.usage, ProbeUsageUpdate::Clear);

        // 5. rate_limits_available: false -> Clear.
        let full = probe_with_usage(&make_opts("unsupported", &[]), &instance_id).await;
        assert_eq!(full.usage, ProbeUsageUpdate::Clear);

        // 6. Transient get_usage failure -> Unavailable snapshot.
        let full = probe_with_usage(&make_opts("error", &[]), &instance_id).await;
        match full.usage {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(
                    snap.status,
                    Some(goat2_contracts::ProviderUsageStatus::Unavailable)
                );
                assert_eq!(
                    snap.status_detail.as_deref(),
                    Some("Claude rate-limits check failed")
                );
                assert!(snap.windows.is_empty());
            }
            other => panic!("expected unavailable snapshot, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_args_isolate_mcp_and_tools() {
        let normal = probe_args(false);
        assert!(normal.contains(&"--strict-mcp-config"));
        let mcp_pos = normal
            .iter()
            .position(|arg| *arg == "--mcp-config")
            .expect("--mcp-config present");
        assert_eq!(normal[mcp_pos + 1], "{\"mcpServers\":{}}");
        let tools_pos = normal
            .iter()
            .position(|arg| *arg == "--allowed-tools")
            .expect("--allowed-tools present");
        assert_eq!(normal[tools_pos + 1], "");

        let managed = probe_args(true);
        assert!(
            !managed.contains(&"--strict-mcp-config"),
            "managed-mcp.json forbids --strict-mcp-config"
        );
        assert!(managed.contains(&"--mcp-config"));
        assert!(managed.contains(&"--allowed-tools"));
    }

    #[tokio::test]
    async fn read_capped_line_rejects_oversized_stdout_without_oom() {
        let oversized = vec![b'x'; MAX_PROBE_LINE_BYTES + 64];
        let mut cursor = std::io::Cursor::new(oversized);
        let mut total = 0usize;
        let err = read_capped_line(
            &mut cursor,
            &mut total,
            MAX_PROBE_LINE_BYTES,
            MAX_PROBE_TOTAL_BYTES,
        )
        .await
        .expect_err("oversized line must hit byte cap");
        assert!(err.contains("maximum size"), "{err}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn slow_get_usage_times_out_within_budget_and_keeps_ready_probe() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-slow-usage-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let script = r#"#!/usr/bin/env python3
import json, sys, time
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("type") == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        if sub == "initialize":
            sys.stdout.write(json.dumps({"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}) + "\n")
            sys.stdout.flush()
        elif sub == "get_usage":
            time.sleep(120)
"#;
        install_fake_cli(&fake_cli, script);

        let mut opts = LaunchOptions {
            binary: fake_cli,
            ..LaunchOptions::default()
        };
        opts.env.push(("ANTHROPIC_API_KEY".into(), String::new()));
        opts.env
            .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
        opts.env
            .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
        opts.env
            .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
        opts.env
            .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
        let instance_id = ProviderInstanceId::new("claudeAgent");

        // No tight wall clock (AGENTS.md: fake child, short deadline): the envelope is wide so the
        // CLI starts (--version, auth status, the control child) never use it up on a loaded
        // machine; the property is that the control budget, not the fake's 120 s hang, ends the
        // exchange, which only a run far under that hang shows.
        let started = Instant::now();
        let full = probe_with_usage_budget(
            &opts,
            &instance_id,
            Duration::from_secs(60),
            Duration::from_secs(5),
        )
        .await;
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the control budget must end a hanging get_usage, took {:?}",
            started.elapsed()
        );
        assert_eq!(full.probe.status, ServerProviderState::Ready);
        match full.usage {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(
                    snap.status,
                    Some(goat2_contracts::ProviderUsageStatus::Unavailable)
                );
                assert_eq!(
                    snap.status_detail.as_deref(),
                    Some("Claude rate-limits check timed out")
                );
            }
            other => panic!("expected unavailable snapshot on timeout, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_auth_status_maps_cloud_api_providers() {
        for (provider, expected_type, expected_label) in [
            ("bedrock", "bedrock", "Amazon Bedrock"),
            ("vertex", "vertex", "Google Vertex AI"),
            ("foundry", "foundry", "Microsoft Foundry"),
        ] {
            let parsed = parse_auth_status(&format!(
                r#"{{"loggedIn":false,"authMethod":"none","apiProvider":"{provider}"}}"#
            ));
            assert_eq!(parsed.status, ServerProviderAuthStatus::Authenticated);
            assert_eq!(parsed.auth_type.as_deref(), Some(expected_type));
            assert_eq!(parsed.label.as_deref(), Some(expected_label));
            assert_eq!(parsed.can_logout, Some(false));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_merges_live_models_extracts_routes_handles_cloud_env_and_falls_back_on_error() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-live-models-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let script = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
mode = os.environ.get("FAKE_MODE", "gateway")
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    if mode == "vertex_env":
        print(json.dumps({"loggedIn": False, "authMethod": "none"}))
    elif mode == "foundry_init":
        print(json.dumps({"loggedIn": True, "authMethod": "third_party"}))
    elif mode == "bedrock":
        print(json.dumps({"loggedIn": True, "authMethod": "third_party", "apiProvider": "bedrock"}))
    else:
        print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        if mode == "init_fail":
            resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "init boom"}}
        elif mode == "bedrock":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "account": {"apiProvider": "bedrock"},
                "models": [
                    {"value": "default", "displayName": "Default", "resolvedModel": "us.anthropic.claude-opus-4-6-v1"},
                    {"value": "us.anthropic.claude-opus-4-6-v1", "displayName": "Opus 4.6", "resolvedModel": "us.anthropic.claude-opus-4-6-v1"},
                    {"value": "gateway/bedrock-custom", "displayName": "Bedrock Custom", "supportsEffort": True, "supportedEffortLevels": ["low", "high"]}
                ]
            }}}
        elif mode == "vertex_env":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "models": [
                    {"value": "claude-opus-4-6@20250514", "displayName": "Opus 4.6"}
                ]
            }}}
        elif mode == "foundry_init":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "account": {"apiProvider": "foundry"},
                "models": []
            }}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "models": [
                    {"value": "gateway/internal-1", "displayName": "Internal 1", "supportsEffort": True, "supportedEffortLevels": ["medium", "max"]}
                ]
            }}}
    elif sub == "get_usage":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"rate_limits_available": False}}}
    else:
        resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "unexpected"}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
        install_fake_cli(&fake_cli, script);

        let make_opts = |mode: &str, extra_env: &[(&str, &str)]| {
            let mut opts = LaunchOptions {
                binary: fake_cli.clone(),
                ..LaunchOptions::default()
            };
            opts.env.push(("FAKE_MODE".into(), mode.into()));
            opts.env.push(("ANTHROPIC_API_KEY".into(), String::new()));
            opts.env
                .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
            opts.env
                .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
            opts.env
                .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
            opts.env
                .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
            for (k, v) in extra_env {
                opts.env.push(((*k).into(), (*v).into()));
            }
            opts
        };
        let instance_id = ProviderInstanceId::new("claudeAgent");
        let base_count = manifest_models(Some("2.1.332")).len();

        // 1. Bedrock: canonical catalog + custom model + wire route + Amazon Bedrock auth.
        let bedrock = probe_with_usage(&make_opts("bedrock", &[]), &instance_id).await;
        assert_eq!(bedrock.probe.status, ServerProviderState::Ready);
        assert_eq!(bedrock.probe.slash_commands.unwrap()[0].name, "compact");
        assert_eq!(bedrock.probe.auth.auth_type.as_deref(), Some("bedrock"));
        assert_eq!(bedrock.probe.auth.label.as_deref(), Some("Amazon Bedrock"));
        assert_eq!(bedrock.probe.auth.can_logout, Some(false));
        assert_eq!(bedrock.usage, ProbeUsageUpdate::Clear);
        assert_eq!(bedrock.probe.models.len(), base_count + 1);
        assert!(
            bedrock
                .probe
                .models
                .iter()
                .any(|m| m.slug == "gateway/bedrock-custom")
        );
        assert!(
            !bedrock
                .probe
                .models
                .iter()
                .any(|m| m.slug == "us.anthropic.claude-opus-4-6-v1"),
            "decorated Bedrock id must route canonical catalog slug instead of duplicating it"
        );
        assert_eq!(
            bedrock
                .model_routes
                .as_ref()
                .and_then(|r| r.get("claude-opus-4-6"))
                .map(String::as_str),
            Some("us.anthropic.claude-opus-4-6-v1")
        );

        // 2. Vertex via CLAUDE_CODE_USE_VERTEX=1 even when `auth status` says loggedIn: false.
        let vertex = probe_with_usage(
            &make_opts("vertex_env", &[("CLAUDE_CODE_USE_VERTEX", "1")]),
            &instance_id,
        )
        .await;
        assert_eq!(vertex.probe.status, ServerProviderState::Ready);
        assert_eq!(
            vertex.probe.auth.status,
            ServerProviderAuthStatus::Authenticated
        );
        assert_eq!(vertex.probe.auth.auth_type.as_deref(), Some("vertex"));
        assert_eq!(vertex.probe.auth.label.as_deref(), Some("Google Vertex AI"));
        assert_eq!(vertex.probe.auth.can_logout, Some(false));
        assert_eq!(
            vertex
                .model_routes
                .as_ref()
                .and_then(|r| r.get("claude-opus-4-6"))
                .map(String::as_str),
            Some("claude-opus-4-6@20250514")
        );

        // 3. Foundry discovered via `init.account.apiProvider`.
        let foundry = probe_with_usage(&make_opts("foundry_init", &[]), &instance_id).await;
        assert_eq!(foundry.probe.auth.auth_type.as_deref(), Some("foundry"));
        assert_eq!(
            foundry.probe.auth.label.as_deref(),
            Some("Microsoft Foundry")
        );
        assert_eq!(foundry.probe.auth.can_logout, Some(false));

        // 4. First-party with custom gateway model -> authoritative empty routes.
        let gateway = probe_with_usage(&make_opts("gateway", &[]), &instance_id).await;
        assert_eq!(gateway.probe.models.len(), base_count + 1);
        assert!(
            gateway
                .probe
                .models
                .iter()
                .any(|m| m.slug == "gateway/internal-1")
        );
        assert_eq!(gateway.model_routes, Some(BTreeMap::new()));

        // 5. `initialize` failure falls back cleanly to manifest_models and returns `None` routes
        // so previously cached Bedrock/Vertex routes are preserved across transient probe failures.
        let fallback = probe_with_usage(&make_opts("init_fail", &[]), &instance_id).await;
        assert_eq!(fallback.probe.status, ServerProviderState::Ready);
        assert_eq!(fallback.probe.models.len(), base_count);
        assert_eq!(fallback.model_routes, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_output_caps_stdout_and_stderr_to_64kib() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-probe-cap-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_cli = dir.join("fake-claude");
        let script = r#"#!/usr/bin/env python3
import signal, sys
signal.signal(signal.SIGPIPE, signal.SIG_DFL)
sys.stdout.write("2.1.332 (Claude Code)\n" + ("a" * (128 * 1024)))
sys.stdout.flush()
sys.stderr.write(("e" * (128 * 1024)) + "\n")
sys.stderr.flush()
"#;
        install_fake_cli(&fake_cli, script);
        let opts = LaunchOptions {
            binary: fake_cli,
            ..LaunchOptions::default()
        };
        let (ok, stdout, stderr) = run_output(&opts, &["--version"]).await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok);
        assert!(
            stdout.len() <= 64 * 1024,
            "stdout must be capped at 64 KiB, got {} bytes",
            stdout.len()
        );
        assert!(
            stderr.len() <= 64 * 1024,
            "stderr must be capped at 64 KiB, got {} bytes",
            stderr.len()
        );
        assert_eq!(parse_version(&stdout).as_deref(), Some("2.1.332"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_output_reaps_grandchild_on_timeout() {
        struct PidCleanup(Option<i32>);
        impl Drop for PidCleanup {
            fn drop(&mut self) {
                if let Some(pid) = self.0 {
                    // SAFETY: best-effort test cleanup of a child we spawned.
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("goat2-claude-probe-reap-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("grandchild.pid");
        let ready_file = dir.join("grandchild.ready");
        let fake_cli = dir.join("fake-claude");
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then exit 0; fi\n\
             sleep 60 </dev/null >/dev/null 2>&1 &\n\
             echo $! > {pid:?}\n\
             echo ready > {ready:?}\n\
             sleep 60\n",
            pid = pid_file.to_string_lossy(),
            ready = ready_file.to_string_lossy(),
        );
        install_fake_cli(&fake_cli, &script);
        let opts = LaunchOptions {
            binary: fake_cli,
            ..LaunchOptions::default()
        };

        let mut fut = Box::pin(run_output(&opts, &["hang"]));
        // Poll until the grandchild signals ready, then cancel/time out the probe future.
        let mut ready = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            tokio::select! {
                _ = &mut fut => panic!("hanging fake CLI exited unexpectedly"),
                _ = tokio::time::sleep(Duration::from_millis(20)) => {
                    if ready_file.exists() {
                        ready = true;
                        break;
                    }
                }
            }
        }
        assert!(ready, "grandchild did not signal ready");
        let grandchild_pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut guard = PidCleanup(Some(grandchild_pid));

        // Drop the in-flight run_output future (simulating caller timeout/cancellation).
        drop(fut);

        let gone_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let mut alive = true;
        while tokio::time::Instant::now() < gone_deadline {
            // SAFETY: signal 0 probes existence.
            if unsafe { libc::kill(grandchild_pid, 0) } != 0 {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if !alive {
            guard.0 = None;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !alive,
            "grandchild pid {grandchild_pid} must be reaped when run_output times out/drops"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_output_with_timeout_reaps_grandchild_on_expiry() {
        struct PidCleanup(Option<i32>);
        impl Drop for PidCleanup {
            fn drop(&mut self) {
                if let Some(pid) = self.0 {
                    // SAFETY: best-effort test cleanup of a child we spawned.
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                }
            }
        }

        let dir =
            std::env::temp_dir().join(format!("goat2-claude-probe-timeout-reap-{}", util::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("grandchild.pid");
        let fake_cli = dir.join("fake-claude");
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then exit 0; fi\n\
             sleep 60 </dev/null >/dev/null 2>&1 &\n\
             echo $! > {pid:?}\n\
             sleep 60\n",
            pid = pid_file.to_string_lossy(),
        );
        install_fake_cli(&fake_cli, &script);
        let opts = LaunchOptions {
            binary: fake_cli,
            ..LaunchOptions::default()
        };

        let result = run_output_with_timeout(&opts, &["hang"], Duration::from_secs(1)).await;
        assert!(
            result.as_ref().is_err_and(|err| err.contains("timed out")),
            "expected timeout error, got {result:?}"
        );

        let grandchild_pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut guard = PidCleanup(Some(grandchild_pid));

        let gone_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let mut alive = true;
        while tokio::time::Instant::now() < gone_deadline {
            // SAFETY: signal 0 probes existence.
            if unsafe { libc::kill(grandchild_pid, 0) } != 0 {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if !alive {
            guard.0 = None;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !alive,
            "grandchild pid {grandchild_pid} must be reaped when run_output_with_timeout expires"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_distinguishes_broken_cli_shim_from_missing_binary() {
        let dir =
            std::env::temp_dir().join(format!("goat2-claude-broken-shim-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let broken_cli = dir.join("claude");
        crate::test_script::write_script(
            &broken_cli,
            "#!/bin/sh\necho 'env: node: No such file or directory' >&2\nexit 127\n",
        );
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let run = std::process::Command::new(&broken_cli)
                .arg("--version")
                .output();
            if run.as_ref().is_ok_and(|out| out.status.code() == Some(127)) {
                break;
            }
            assert!(
                Instant::now() < until,
                "broken fake CLI never exited 127 within 10 s: {run:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let opts = LaunchOptions {
            binary: broken_cli,
            ..LaunchOptions::default()
        };
        let (result, _) = probe_core(&opts).await;
        assert!(
            result.installed,
            "broken CLI shim must stay installed so RepairCard renders"
        );
        assert_eq!(result.cli, Some(ServerProviderCli::Present));
        assert_eq!(result.status, ServerProviderState::Error);
        assert!(
            result
                .message
                .as_deref()
                .is_some_and(|m| m.contains("env: node: No such file or directory")),
            "{:?}",
            result.message
        );

        let missing_opts = LaunchOptions {
            binary: dir.join("definitely-missing-claude"),
            ..LaunchOptions::default()
        };
        let (missing_result, _) = probe_core(&missing_opts).await;
        assert!(!missing_result.installed);
        assert_eq!(missing_result.cli, Some(ServerProviderCli::Missing));
        assert_eq!(missing_result.status, ServerProviderState::Error);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
