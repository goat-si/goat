//! Provider probe without a session: is `claude` installed, which version, signed in, which
//! models.
//!
//! v1 probes by opening an SDK query (`provider/ClaudeProvider.ts`); GOAT 2 asks the CLI directly:
//! `claude --version` and `claude auth status` (JSON). Messages follow v1
//! (`ClaudeProvider.ts:861-885`). Models are v1's bundled manifest entry for `claudeAgent`
//! (`apps/server/src/provider/model-manifest.json`, copied verbatim into
//! `data/model-manifest.claudeAgent.json`), filtered by each model's `claudeCode.minVersion`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use goat2_contracts::{
    ModelCapabilities, ProviderInstanceId, ProviderProbeResult, ServerProviderAuth,
    ServerProviderAuthStatus, ServerProviderCli, ServerProviderModel, ServerProviderSlashCommand,
    ServerProviderSlashCommandInput, ServerProviderState,
};
use goat2_engine_api::ProbeUsageUpdate;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use tokio::io::AsyncBufRead;
#[cfg(all(test, unix))]
use tokio::io::AsyncReadExt;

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
mod closed_network;
mod control;
mod rotation;
mod select;
mod version;

pub(crate) use rotation::before_logout;
pub(crate) use select::{command_parts, first_program, preflight, terminal_program};

pub(crate) use auth_status::has_env_api_key;
pub use auth_status::parse_auth_status;
use auth_status::*;
use child::*;
pub(crate) use child::{run, run_output};
use control::*;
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
        crate::launch::EMPTY_MCP_CONFIG_JSON,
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
    (removed, options.cli_overrides())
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
        let path = select::lookup_env(options, "PATH");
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
    let base = cwd
        .map(std::path::Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())?;
    let (removed, _) = cli_env(options);
    let inherited_config_dir = (!removed.iter().any(|k| {
        goat2_engine_api::process::env_name_matches(&k.to_string_lossy(), "CLAUDE_CONFIG_DIR")
    }))
    .then(|| std::env::var("CLAUDE_CONFIG_DIR").ok())
    .flatten();
    let config_override = crate::launch::parse::resolve_claude_config_dir_override_with_inherited(
        &options.env,
        inherited_config_dir.as_deref(),
        Some(&home),
        Some(&base),
    );
    let config = config_override
        .clone()
        .unwrap_or_else(|| home.join(".claude"));
    let mut discovery = crate::skills::DiscoveryOptions::new(home, config.clone());
    discovery.private_config = config_override.is_some();
    discovery.cwd = cwd.map(std::path::Path::to_path_buf);
    discovery.launch_args = options.launch_args.clone();
    discovery.workspace_trust = options.workspace_trust.clone();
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
                    source: Some(goat2_contracts::SkillSource::Claude),
                    harness_id: Some("claude".into()),
                    plugin_name: skill.plugin_name,
                    ..Default::default()
                })
            })
            .collect()
    })
    .await
    .ok()
}

fn binary_path_display(options: &LaunchOptions) -> Option<String> {
    let display = options.binary.display().to_string();
    let trimmed = display.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn version_error_probe(
    options: &LaunchOptions,
    checked_at: String,
    error: ProbeRunError,
) -> ProviderProbeResult {
    let installed = !matches!(error, ProbeRunError::NotFound(_));
    ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed,
        version: None,
        installed_version: None,
        cli: Some(if installed {
            ServerProviderCli::Present
        } else {
            ServerProviderCli::Missing
        }),
        binary_path: binary_path_display(options),
        status: ServerProviderState::Error,
        auth: auth(ServerProviderAuthStatus::Unknown),
        provider_sources: None,
        models: Vec::new(),
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at,
        message: Some(error.startup_message()),
    }
}

fn build_probe_after_version(
    options: &LaunchOptions,
    checked_at: String,
    version: Option<String>,
    auth_result: Result<(bool, String), String>,
    skills: Option<Vec<goat2_contracts::ServerProviderSkill>>,
) -> (ProviderProbeResult, bool) {
    let meta = match auth_result {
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
    let config_dir = instance_config_dir(options);
    let (status, message) = match auth.status {
        ServerProviderAuthStatus::Authenticated => (ServerProviderState::Ready, None),
        ServerProviderAuthStatus::Unauthenticated => (
            ServerProviderState::Error,
            Some(signed_out_probe_message(
                config_dir.as_deref(),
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
            skills,
            installed: true,
            provider_sources: None,
            models: manifest_models(version.as_deref()),
            catalog_freshness: Some(goat2_contracts::CatalogFreshness::CuratedFallback),
            catalog_fetched_at: None,
            version,
            installed_version: None,
            cli: Some(ServerProviderCli::Present),
            binary_path: binary_path_display(options),
            status,
            auth,
            checked_at,
            message,
        },
        supports_rate_limits,
    )
}

async fn probe_core(options: &mut LaunchOptions) -> (ProviderProbeResult, bool) {
    let checked_at = util::now_rfc3339();
    let version = match select::select_version(options, select::For::Row).await {
        Ok(version) => version,
        Err(error) => return (version_error_probe(options, checked_at, error), false),
    };
    let (auth_result, skills) = tokio::join!(
        run(options, &["auth", "status"]),
        discover_skills(options, None),
    );
    build_probe_after_version(options, checked_at, version, auth_result, skills)
}

/// Probe the CLI (`--version` + `auth status`).
pub async fn probe(options: &LaunchOptions) -> ProviderProbeResult {
    probe_core(&mut options.clone()).await.0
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
    let mut pinned = options.clone();
    let started = Instant::now();
    let init = if missing
        || select::select_version(&mut pinned, select::For::Folder)
            .await
            .is_err()
    {
        None
    } else {
        probe_initialize_only(
            &pinned,
            MAX_CONTROL_BUDGET.saturating_sub(started.elapsed()),
            Some(path),
        )
        .await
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
    /// Models Claude Code reported with `supportsThinkingOff: false`; kept and cleared with
    /// `model_routes`.
    pub mandatory_thinking: BTreeSet<String>,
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

fn apply_init_capabilities(
    probe: &mut ProviderProbeResult,
    supports_rate_limits: &mut bool,
    init_response: Option<&Value>,
) -> Option<(BTreeMap<String, String>, BTreeSet<String>)> {
    let init_response = init_response?;
    if apply_init_account(probe, init_response) {
        *supports_rate_limits = false;
    }
    let reported = parse_reported_models(init_response);
    if reported.is_empty() {
        return Some(Default::default());
    }
    let base = std::mem::take(&mut probe.models);
    let (mut merged, routes) = merge_reported_models(base, &reported);
    // Keep manifest choices visible to sessions. Background generation needs positive evidence
    // from this account, including routed and gateway IDs.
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
            if let Some(slug) = crate::models::resolve_reported_model_slug(&merged, &canonical)
                .or_else(|| crate::models::resolve_reported_model_slug(&merged, id))
                .map(str::to_owned)
                && let Some(m) = merged.iter_mut().find(|m| m.slug == slug)
            {
                m.supports_text_generation = Some(true);
                probe.catalog_freshness = Some(goat2_contracts::CatalogFreshness::Live);
                probe.catalog_fetched_at = Some(probe.checked_at.clone());
                break;
            }
        }
    }
    probe.models = merged;
    Some((routes, crate::models::mandatory_thinking_models(&reported)))
}

fn usage_result_to_update(
    instance_id: &ProviderInstanceId,
    result: Result<Value, UsageProbeError>,
) -> (ProbeUsageUpdate, Option<ClaudeScopedLimitNames>) {
    match result {
        Ok(response) => {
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
        Err(err) => {
            let detail = match err {
                UsageProbeError::TimedOut => Some("Claude rate-limits check timed out".to_owned()),
                UsageProbeError::Failed => Some("Claude rate-limits check failed".to_owned()),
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
}

/// Bounded per-config-dir memory of recent `Unauthenticated` probes so repeated background
/// probes of a signed-out `claudeAgent` do not speculatively spawn a `stream-json initialize`
/// subprocess (and contend on the per-home rotation lock) before `auth status` confirms login.
/// Invalidated immediately if the config directory metadata or env-key state changes, or as soon
/// as `auth status` reports `Authenticated`.
mod unauth_hint {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{LazyLock, Mutex};
    use std::time::{Duration, Instant, SystemTime};

    use crate::launch::LaunchOptions;

    const MAX_ENTRIES: usize = 32;
    const HINT_TTL: Duration = Duration::from_secs(30 * 60);

    #[derive(Clone, PartialEq, Eq)]
    struct Stamp {
        dir_mtime: Option<SystemTime>,
        creds_mtime: Option<SystemTime>,
        has_env_key: bool,
    }

    struct Entry {
        stamp: Stamp,
        recorded_at: Instant,
    }

    static RECENT_UNAUTH: LazyLock<Mutex<HashMap<PathBuf, Entry>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    fn config_dir_key(options: &LaunchOptions) -> Option<PathBuf> {
        super::env_value(options, "CLAUDE_CONFIG_DIR")
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                super::selected_home(
                    super::env_value(options, "HOME"),
                    super::env_value(options, "USERPROFILE"),
                )
                .map(|h| h.join(".claude"))
            })
    }

    fn current_stamp(dir: &std::path::Path, options: &LaunchOptions) -> Stamp {
        let dir_mtime = std::fs::metadata(dir).ok().and_then(|m| m.modified().ok());
        let creds_mtime = std::fs::metadata(dir.join(".credentials.json"))
            .ok()
            .and_then(|m| m.modified().ok());
        Stamp {
            dir_mtime,
            creds_mtime,
            has_env_key: super::has_env_api_key(options),
        }
    }

    pub(super) fn skip_speculative_init(options: &LaunchOptions) -> bool {
        if super::has_env_api_key(options) {
            return false;
        }
        let Some(dir) = config_dir_key(options) else {
            return false;
        };
        let stamp = current_stamp(&dir, options);
        let mut map = RECENT_UNAUTH
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match map.get(&dir) {
            Some(entry) if entry.recorded_at.elapsed() < HINT_TTL && entry.stamp == stamp => true,
            Some(_) => {
                map.remove(&dir);
                false
            }
            None => false,
        }
    }

    pub(super) fn record_unauthenticated(options: &LaunchOptions) {
        let Some(dir) = config_dir_key(options) else {
            return;
        };
        let stamp = current_stamp(&dir, options);
        let mut map = RECENT_UNAUTH
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.len() >= MAX_ENTRIES && !map.contains_key(&dir) {
            let now = Instant::now();
            map.retain(|_, v| now.saturating_duration_since(v.recorded_at) < HINT_TTL);
            if map.len() >= MAX_ENTRIES
                && let Some(oldest) = map
                    .iter()
                    .min_by_key(|(_, v)| v.recorded_at)
                    .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
        map.insert(
            dir,
            Entry {
                stamp,
                recorded_at: Instant::now(),
            },
        );
    }

    pub(super) fn clear(options: &LaunchOptions) {
        let Some(dir) = config_dir_key(options) else {
            return;
        };
        RECENT_UNAUTH
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&dir);
    }
}

pub(crate) async fn probe_with_usage_budget(
    options: &LaunchOptions,
    instance_id: &ProviderInstanceId,
    envelope: Duration,
    max_control_budget: Duration,
) -> ClaudeFullProbe {
    let checked_at = util::now_rfc3339();
    let started = Instant::now();
    let envelope_deadline = tokio::time::Instant::now() + envelope;
    let mut pinned = options.clone();

    // Start the isolated `initialize` capabilities probe concurrently with `--version` whenever a
    // single existing CLI binary is unambiguously resolved AND this config dir was not already
    // observed unauthenticated with unchanged credentials/env. If `--version` fails, cancel the
    // speculative probe immediately before returning.
    let speculative_candidate = (envelope >= MIN_CONTROL_BUDGET
        && !unauth_hint::skip_speculative_init(&pinned))
    .then(|| select::single_existing_candidate(&pinned))
    .flatten();
    let (mut init_cancel_tx, mut init_handle) = if let Some(candidate) = speculative_candidate {
        let mut candidate_opts = pinned.clone();
        candidate_opts.binary = candidate;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let init_budget = envelope.min(max_control_budget);
        let handle = control::spawn_initialize_probe(candidate_opts, init_budget, None, Some(rx));
        (Some(tx), Some(handle))
    } else {
        (None, None)
    };

    let version = match select::select_version(&mut pinned, select::For::Row).await {
        Ok(version) => version,
        Err(error) => {
            if let Some(tx) = init_cancel_tx.take() {
                let _ = tx.send(());
            }
            if let Some(handle) = init_handle.take() {
                let _ = handle.await;
            }
            return ClaudeFullProbe {
                probe: version_error_probe(&pinned, checked_at, error),
                usage: ProbeUsageUpdate::Clear,
                scoped_limit_names: Some(ClaudeScopedLimitNames::default()),
                model_routes: Some(BTreeMap::new()),
                mandatory_thinking: BTreeSet::new(),
            };
        }
    };

    // Run `auth status` and local skill discovery while awaiting the speculative `initialize`
    // probe; `auth status` and `initialize` share the per-home rotation lock so OAuth token
    // refreshes stay strictly serialized.
    let (auth_result, skills, init_outcome) = tokio::join!(
        run(&pinned, &["auth", "status"]),
        discover_skills(&pinned, None),
        async {
            match init_handle.take() {
                Some(handle) => Some(handle.await.unwrap_or_default()),
                None => None,
            }
        },
    );

    let (mut probe, mut supports_rate_limits) =
        build_probe_after_version(&pinned, checked_at, version, auth_result, skills);

    if !probe.installed || probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
        if probe.installed && probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
            unauth_hint::record_unauthenticated(&pinned);
        }
        if let Some(child) = init_outcome.and_then(|o| o.child) {
            child.close().await;
        }
        return ClaudeFullProbe {
            probe,
            usage: ProbeUsageUpdate::Clear,
            scoped_limit_names: Some(ClaudeScopedLimitNames::default()),
            model_routes: Some(BTreeMap::new()),
            mandatory_thinking: BTreeSet::new(),
        };
    }
    if probe.auth.status != ServerProviderAuthStatus::Authenticated {
        if let Some(child) = init_outcome.and_then(|o| o.child) {
            child.close().await;
        }
        return ClaudeFullProbe {
            probe,
            usage: ProbeUsageUpdate::Unchanged,
            scoped_limit_names: None,
            model_routes: None,
            mandatory_thinking: BTreeSet::new(),
        };
    }
    unauth_hint::clear(&pinned);

    let init_outcome = match init_outcome {
        Some(outcome) => outcome,
        None => {
            let remaining = envelope.saturating_sub(started.elapsed());
            if remaining < MIN_CONTROL_BUDGET {
                return ClaudeFullProbe {
                    probe,
                    usage: if supports_rate_limits {
                        ProbeUsageUpdate::Unchanged
                    } else {
                        ProbeUsageUpdate::Clear
                    },
                    scoped_limit_names: (!supports_rate_limits)
                        .then(ClaudeScopedLimitNames::default),
                    model_routes: None,
                    mandatory_thinking: BTreeSet::new(),
                };
            }
            let init_budget = remaining.min(max_control_budget);
            control::spawn_initialize_probe(pinned.clone(), init_budget, None, None)
                .await
                .unwrap_or_default()
        }
    };

    let InitProbeOutcome {
        init: init_response,
        child: ready_child,
        timed_out: init_timed_out,
    } = init_outcome;

    probe.slash_commands = Some(parse_initialization_commands(
        init_response.as_ref().unwrap_or(&Value::Null),
    ));
    let (model_routes, mandatory_thinking) = apply_init_capabilities(
        &mut probe,
        &mut supports_rate_limits,
        init_response.as_ref(),
    )
    .unzip();

    let (usage, scoped_limit_names) = if !supports_rate_limits {
        if let Some(child) = ready_child {
            child.close().await;
        }
        (
            ProbeUsageUpdate::Clear,
            Some(ClaudeScopedLimitNames::default()),
        )
    } else {
        // Run `get_usage` under an independent bounded deadline so a slow usage query never
        // discards the already-completed `initialize`/capabilities discovery.
        let usage_result = if let Some(child) = ready_child {
            let remaining = envelope.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                child.close().await;
                Err(UsageProbeError::TimedOut)
            } else {
                let usage_budget = max_control_budget
                    .min(control::USAGE_PROBE_TIMEOUT)
                    .min(remaining);
                child.fetch_usage(usage_budget, envelope_deadline).await
            }
        } else if init_timed_out {
            Err(UsageProbeError::TimedOut)
        } else {
            Err(UsageProbeError::Failed)
        };
        usage_result_to_update(instance_id, usage_result)
    };

    ClaudeFullProbe {
        probe,
        usage,
        scoped_limit_names,
        model_routes,
        mandatory_thinking: mandatory_thinking.unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests;
