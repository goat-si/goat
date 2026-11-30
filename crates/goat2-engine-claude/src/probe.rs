//! Provider probe without a session: is `claude` installed, which version, signed in, which
//! models.
//!
//! v1 probes by opening an SDK query (`provider/ClaudeProvider.ts`); GOAT 2 asks the CLI directly:
//! `claude --version` and `claude auth status` (JSON). Messages follow v1
//! (`ClaudeProvider.ts:861-885`). Models are v1's bundled manifest entry for `claudeAgent`
//! (`apps/server/src/provider/model-manifest.json`, copied verbatim into
//! `data/model-manifest.claudeAgent.json`), filtered by each model's `claudeCode.minVersion`.

use std::process::Stdio;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ModelCapabilities, ProviderInstanceId, ProviderProbeResult, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderCli, ServerProviderModel, ServerProviderState,
};
use goat2_engine_api::ProbeUsageUpdate;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::launch::LaunchOptions;
use crate::protocol::{self, Inbound};
use crate::usage::{
    ClaudeScopedLimitNames, ClaudeUsageProbeOutcome, claude_usage_response_to_outcome,
    unavailable_usage_snapshot,
};
use crate::util;

pub(crate) const MANIFEST: &str = include_str!("../data/model-manifest.claudeAgent.json");
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Total envelope for `probe_instance_full` (leaving >= 6 s margin under host `PROBE_DEADLINE = 30s`).
const PROBE_FULL_ENVELOPE: Duration = Duration::from_secs(24);
/// Minimum remaining budget to attempt the optional `get_usage` probe.
const MIN_USAGE_BUDGET: Duration = Duration::from_secs(1);
/// Maximum budget for the optional `get_usage` control exchange (v1 uses a 4 s usage deadline).
const MAX_USAGE_BUDGET: Duration = Duration::from_secs(5);
/// Maximum single stdout line length and total stdout bytes read during `get_usage` probe.
const MAX_PROBE_LINE_BYTES: usize = 1024 * 1024;
const MAX_PROBE_TOTAL_BYTES: usize = 2 * 1024 * 1024;

/// Isolated argv for the short-lived `get_usage` probe (v1 `ClaudeProvider.ts:293-296`): disables
/// hooks, session persistence, tools, and user/project MCP servers.
pub(crate) const PROBE_ARGS: [&str; 13] = [
    "--output-format",
    "stream-json",
    "--verbose",
    "--input-format",
    "stream-json",
    "--no-session-persistence",
    "--mcp-config",
    "{\"mcpServers\":{}}",
    "--strict-mcp-config",
    "--allowed-tools",
    "",
    "--settings",
    "{\"disableAllHooks\":true}",
];

/// The environment changes every CLI command the driver runs gets, as a session's launch does:
/// host session variables, GOAT's own identity and the host's UI token are removed, then the
/// instance environment is set.
pub(crate) fn cli_env(options: &LaunchOptions) -> (Vec<std::ffi::OsString>, Vec<(String, String)>) {
    let mut removed: Vec<std::ffi::OsString> = crate::launch::REMOVED_ENV
        .iter()
        .chain(crate::launch::REMOVED_HOST_IDENTITY.iter())
        .map(std::ffi::OsString::from)
        .collect();
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if crate::launch::REMOVED_ENV_PREFIXES
            .iter()
            .any(|prefix| text.starts_with(prefix))
        {
            removed.push(name);
        }
    }
    (removed, options.env.clone())
}

/// Runs `claude <args>` with the instance's environment; (success, stdout).
pub(crate) async fn run(options: &LaunchOptions, args: &[&str]) -> Result<(bool, String), String> {
    let mut command = Command::new(&options.binary);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let (removed, set) = cli_env(options);
    for name in removed {
        command.env_remove(name);
    }
    for (key, value) in set {
        command.env(key, value);
    }
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);
    let output = tokio::time::timeout(PROBE_TIMEOUT, command.output())
        .await
        .map_err(|_| format!("{} {} timed out", options.binary.display(), args.join(" ")))?
        .map_err(|error| error.to_string())?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    ))
}

/// `2.1.332 (Claude Code)` -> `2.1.332`.
fn parse_version(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|word| word.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(str::to_owned)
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
    let method = value
        .get("authMethod")
        .and_then(Value::as_str)
        .filter(|method| *method != "none");
    result.auth_type = method.map(str::to_owned);
    result.email = value
        .get("email")
        .and_then(Value::as_str)
        .map(str::to_owned);
    result.label = value
        .get("subscriptionType")
        .or_else(|| value.get("orgName"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let first_party_provider = value
        .get("apiProvider")
        .and_then(Value::as_str)
        .is_none_or(|p| {
            p.eq_ignore_ascii_case("firstparty") || p.eq_ignore_ascii_case("first_party")
        });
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
    let supports_rate_limits = result.status == ServerProviderAuthStatus::Authenticated
        && first_party_provider
        && !external_key_source
        && !third_party_or_key_method;
    AuthProbeStatus {
        auth: result,
        supports_rate_limits,
    }
}

fn has_env_keys(options: &LaunchOptions, keys: &[&str]) -> bool {
    let (removed, set) = cli_env(options);
    for key in keys {
        if let Some((_, val)) = set.iter().rev().find(|(k, _)| k == key) {
            if !val.trim().is_empty() {
                return true;
            }
            continue;
        }
        if removed.iter().any(|k| k == key) {
            continue;
        }
        if std::env::var(key)
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            return true;
        }
    }
    false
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

async fn probe_core(options: &LaunchOptions) -> (ProviderProbeResult, bool) {
    let checked_at = util::now_rfc3339();
    let version = match run(options, &["--version"]).await {
        Ok((true, stdout)) => parse_version(&stdout),
        _ => {
            return (
                ProviderProbeResult {
                    installed: false,
                    version: None,
                    installed_version: None,
                    cli: Some(ServerProviderCli::Missing),
                    binary_path: Some(options.binary.display().to_string()),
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
    };
    let meta = match run(options, &["auth", "status"]).await {
        Ok((_, stdout)) => parse_auth_status_with_meta(&stdout),
        Err(_) => AuthProbeStatus {
            auth: auth(ServerProviderAuthStatus::Unknown),
            supports_rate_limits: false,
        },
    };
    let mut auth = meta.auth;
    if auth.status == ServerProviderAuthStatus::Authenticated
        && auth.can_logout == Some(true)
        && has_env_anthropic_override(options)
    {
        auth.can_logout = Some(false);
    }
    let supports_rate_limits = meta.supports_rate_limits && !has_env_api_key(options);
    let (status, message) = match auth.status {
        ServerProviderAuthStatus::Authenticated => (ServerProviderState::Ready, None),
        ServerProviderAuthStatus::Unauthenticated => (
            ServerProviderState::Error,
            Some(
                "Claude Code is not authenticated. Run `claude auth login` and try again."
                    .to_string(),
            ),
        ),
        ServerProviderAuthStatus::Unknown => (
            ServerProviderState::Warning,
            Some("Could not verify Claude authentication status.".to_string()),
        ),
    };
    (
        ProviderProbeResult {
            installed: true,
            models: manifest_models(version.as_deref()),
            version,
            installed_version: None,
            cli: Some(ServerProviderCli::Present),
            binary_path: Some(options.binary.display().to_string()),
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

/// Short-lived stdio control probe: `initialize` -> `get_usage { skip_behaviors: true }`
/// (v1 `probeClaudeCapabilities`, `ClaudeProvider.ts:539-560`). Runs isolated in `temp_dir`,
/// in its own process group with RAII kill-on-drop, and reads stdout with strict byte caps.
async fn fetch_usage_via_control(
    options: &LaunchOptions,
    timeout: Duration,
) -> Result<Value, String> {
    let mut command = Command::new(&options.binary);
    command
        .args(PROBE_ARGS)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let (removed, set) = cli_env(options);
    for name in removed {
        command.env_remove(name);
    }
    command.env("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
    command.env("CLAUDE_CODE_AUTO_CONNECT_IDE", "0");
    command.env("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1");
    for (key, value) in set {
        command.env(key, value);
    }
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), true);

    let mut guard = ProbeChildGuard::new(command.spawn().map_err(|error| error.to_string())?);
    let mut stdin = guard
        .child
        .stdin
        .take()
        .ok_or("claude probe stdin unavailable")?;
    let stdout = guard
        .child
        .stdout
        .take()
        .ok_or("claude probe stdout unavailable")?;

    let exchange = async {
        let mut reader = BufReader::new(stdout);
        let mut total_read = 0usize;

        let init_req = protocol::control_request("probe_init", json!({"subtype": "initialize"}));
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
            if let Ok(Inbound::ControlResponse { request_id, result }) = protocol::parse_line(&line)
                && request_id == "probe_init"
            {
                result?;
                break;
            }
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
            if let Ok(Inbound::ControlResponse { request_id, result }) = protocol::parse_line(&line)
                && request_id == "probe_usage"
            {
                return result;
            }
        }
    };

    let outcome = match tokio::time::timeout(timeout, exchange).await {
        Ok(result) => result,
        Err(_) => Err("claude get_usage probe timed out".to_string()),
    };
    drop(stdin);
    guard.cleanup().await;
    outcome
}

/// Probe the CLI and, when authenticated on a first-party account and time budget remains,
/// fetch rate limits via `get_usage` (`ClaudeEngineFactory::probe_instance_full`).
pub async fn probe_with_usage(
    options: &LaunchOptions,
    instance_id: &ProviderInstanceId,
) -> (
    ProviderProbeResult,
    ProbeUsageUpdate,
    Option<ClaudeScopedLimitNames>,
) {
    probe_with_usage_budget(options, instance_id, PROBE_FULL_ENVELOPE, MAX_USAGE_BUDGET).await
}

pub(crate) async fn probe_with_usage_budget(
    options: &LaunchOptions,
    instance_id: &ProviderInstanceId,
    envelope: Duration,
    max_usage_budget: Duration,
) -> (
    ProviderProbeResult,
    ProbeUsageUpdate,
    Option<ClaudeScopedLimitNames>,
) {
    let started = Instant::now();
    let (probe, supports_rate_limits) = probe_core(options).await;
    if !probe.installed || probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
        return (
            probe,
            ProbeUsageUpdate::Clear,
            Some(ClaudeScopedLimitNames::default()),
        );
    }
    if probe.auth.status != ServerProviderAuthStatus::Authenticated {
        return (probe, ProbeUsageUpdate::Unchanged, None);
    }
    if !supports_rate_limits {
        return (
            probe,
            ProbeUsageUpdate::Clear,
            Some(ClaudeScopedLimitNames::default()),
        );
    }
    let remaining = envelope.saturating_sub(started.elapsed());
    if remaining < MIN_USAGE_BUDGET {
        return (probe, ProbeUsageUpdate::Unchanged, None);
    }
    let usage_budget = remaining.min(max_usage_budget);
    match fetch_usage_via_control(options, usage_budget).await {
        Ok(response) => {
            let checked_at = util::now_rfc3339();
            match claude_usage_response_to_outcome(instance_id.clone(), &response, checked_at) {
                ClaudeUsageProbeOutcome::Unsupported => (
                    probe,
                    ProbeUsageUpdate::Clear,
                    Some(ClaudeScopedLimitNames::default()),
                ),
                ClaudeUsageProbeOutcome::Snapshot { snapshot, names } => {
                    (probe, ProbeUsageUpdate::Snapshot(snapshot), Some(names))
                }
            }
        }
        Err(_) => (
            probe,
            ProbeUsageUpdate::Snapshot(unavailable_usage_snapshot(
                instance_id.clone(),
                util::now_rfc3339(),
            )),
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        use std::os::unix::fs::PermissionsExt;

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
        std::fs::write(&fake_cli, script).unwrap();
        let mut perms = std::fs::metadata(&fake_cli).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_cli, perms).unwrap();

        let make_opts = |mode: &str, extra_env: &[(&str, &str)]| {
            let mut opts = LaunchOptions {
                binary: fake_cli.clone(),
                ..LaunchOptions::default()
            };
            opts.env.push(("FAKE_MODE".into(), mode.into()));
            // Ensure host process ANTHROPIC_API_KEY cannot leak into test.
            opts.env.push(("ANTHROPIC_API_KEY".into(), String::new()));
            opts.env
                .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
            for (k, v) in extra_env {
                opts.env.push(((*k).into(), (*v).into()));
            }
            opts
        };
        let instance_id = ProviderInstanceId::new("claudeAgent");

        // 1. Authenticated first-party -> Snapshot with 4 windows + scoped name.
        let (probe, update, names) = probe_with_usage(&make_opts("ok", &[]), &instance_id).await;
        assert_eq!(probe.status, ServerProviderState::Ready);
        assert_eq!(
            names.and_then(|n| n.overage_included).as_deref(),
            Some("Opus")
        );
        match update {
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
        let (_, update, _) = probe_with_usage(&make_opts("signed_out", &[]), &instance_id).await;
        assert_eq!(update, ProbeUsageUpdate::Clear);

        // 3. Third-party Bedrock -> Clear without get_usage.
        let (_, update, _) = probe_with_usage(&make_opts("bedrock", &[]), &instance_id).await;
        assert_eq!(update, ProbeUsageUpdate::Clear);

        // 4. Direct env API key -> Clear without get_usage.
        let (_, update, _) = probe_with_usage(
            &make_opts("ok", &[("ANTHROPIC_API_KEY", "sk-ant-test")]),
            &instance_id,
        )
        .await;
        assert_eq!(update, ProbeUsageUpdate::Clear);

        // 5. rate_limits_available: false -> Clear.
        let (_, update, _) = probe_with_usage(&make_opts("unsupported", &[]), &instance_id).await;
        assert_eq!(update, ProbeUsageUpdate::Clear);

        // 6. Transient get_usage failure -> Unavailable snapshot.
        let (_, update, _) = probe_with_usage(&make_opts("error", &[]), &instance_id).await;
        match update {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(
                    snap.status,
                    Some(goat2_contracts::ProviderUsageStatus::Unavailable)
                );
                assert!(snap.windows.is_empty());
            }
            other => panic!("expected unavailable snapshot, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_args_isolate_mcp_and_tools() {
        assert!(PROBE_ARGS.contains(&"--strict-mcp-config"));
        let mcp_pos = PROBE_ARGS
            .iter()
            .position(|arg| *arg == "--mcp-config")
            .expect("--mcp-config present");
        assert_eq!(PROBE_ARGS[mcp_pos + 1], "{\"mcpServers\":{}}");
        let tools_pos = PROBE_ARGS
            .iter()
            .position(|arg| *arg == "--allowed-tools")
            .expect("--allowed-tools present");
        assert_eq!(PROBE_ARGS[tools_pos + 1], "");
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
        use std::os::unix::fs::PermissionsExt;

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
            time.sleep(30)
"#;
        std::fs::write(&fake_cli, script).unwrap();
        let mut perms = std::fs::metadata(&fake_cli).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_cli, perms).unwrap();

        let mut opts = LaunchOptions {
            binary: fake_cli,
            ..LaunchOptions::default()
        };
        opts.env.push(("ANTHROPIC_API_KEY".into(), String::new()));
        opts.env
            .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
        let instance_id = ProviderInstanceId::new("claudeAgent");

        let started = Instant::now();
        let (probe, update, _) = probe_with_usage_budget(
            &opts,
            &instance_id,
            Duration::from_secs(5),
            Duration::from_millis(300),
        )
        .await;
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "slow usage probe must finish inside short budget, took {:?}",
            started.elapsed()
        );
        assert_eq!(probe.status, ServerProviderState::Ready);
        match update {
            ProbeUsageUpdate::Snapshot(snap) => {
                assert_eq!(
                    snap.status,
                    Some(goat2_contracts::ProviderUsageStatus::Unavailable)
                );
            }
            other => panic!("expected unavailable snapshot on timeout, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
