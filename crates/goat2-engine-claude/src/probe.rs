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

mod auth_status;
mod child;
mod version;

pub(crate) use auth_status::has_env_api_key;
pub use auth_status::parse_auth_status;
use auth_status::*;
use child::*;
pub(crate) use child::{run, run_output};
pub use version::manifest_models;
pub(crate) use version::parse_version;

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

/// A task list changes with each thread but does not select the Claude binary.
pub(crate) async fn session_version(options: &LaunchOptions) -> Option<String> {
    use goat2_engine_api::version_cache::VersionCache;
    static VERSIONS: VersionCache<String> = VersionCache::empty();
    let context: Vec<_> = options
        .env
        .iter()
        .filter(|(key, _)| key != crate::launch::CLAUDE_TASK_LIST_ID_ENV)
        .collect();
    let resolve = || {
        let path = options
            .env
            .iter()
            .rev()
            .find(|(key, _)| key == "PATH")
            .map(|(_, v)| std::ffi::OsString::from(v))
            .or_else(|| std::env::var_os("PATH"));
        crate::process::resolve_program(&options.binary, path.as_deref(), None).ok()
    };
    VERSIONS
        .probe(resolve, (&options.binary, &context), (), async {
            let (ok, stdout, stderr) = run_output(options, &["--version"]).await.map_err(|_| ())?;
            if !ok {
                return Err(());
            }
            parse_version(&stdout)
                .or_else(|| parse_version(&stderr))
                .ok_or(())
        })
        .await
        .ok()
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
                    catalog_freshness: None,
                    catalog_fetched_at: None,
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
                    catalog_freshness: None,
                    catalog_fetched_at: None,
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
            catalog_freshness: Some(goat2_contracts::CatalogFreshness::CuratedFallback),
            catalog_fetched_at: None,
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
    goat2_engine_api::process::scrub_inherited_env_for_provider(
        command.as_std_mut(),
        &crate::process::orphans::CLAUDE_CREDENTIAL_ENV,
    );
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

    let (child, tree) =
        match goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut command, |cmd| {
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        }) {
            Ok(spawned) => spawned,
            Err(_) => {
                return ControlProbeResult {
                    init: None,
                    usage: include_usage.then_some(Err(UsageProbeError::Failed)),
                };
            }
        };
    let mut guard = ProbeChildGuard::new(child, tree);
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
            let (mut merged, routes) = merge_reported_models(base, &reported);
            // Keep manifest choices visible to sessions. Background generation needs
            // positive evidence from this account, including routed and gateway IDs.
            for info in &reported {
                for id in [info.resolved_model.as_deref(), Some(info.value.as_str())]
                    .into_iter()
                    .flatten()
                {
                    let id = crate::models::strip_context_window_suffix(id);
                    if id == "default" {
                        continue;
                    }
                    let canonical = crate::models::strip_claude_backend_decoration(id);
                    if let Some(slug) =
                        crate::models::resolve_reported_model_slug(&merged, &canonical)
                            .or_else(|| crate::models::resolve_reported_model_slug(&merged, id))
                            .map(str::to_owned)
                        && let Some(m) = merged.iter_mut().find(|m| m.slug == slug)
                    {
                        m.supports_text_generation = Some(true);
                        probe.catalog_freshness = Some(goat2_contracts::CatalogFreshness::Live);
                        break;
                    }
                }
            }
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
mod tests;
