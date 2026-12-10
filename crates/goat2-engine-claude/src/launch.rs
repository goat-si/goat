//! The `claude` command line and environment for one thread's process.
//!
//! Ported from GOAT v1 (origin/dev 916b5ccc):
//! - argv order and flags: the Agent SDK's `ProcessTransport.initialize` (`sdk.mjs` 0.3.276) fed by
//!   `makeClaudeQueryOptions` (`ClaudeAdapterV2.ts:575-760`): stream-json in and out, `--verbose`,
//!   adaptive thinking with summarized display unless thinking is off, `--effort`, `--model`,
//!   `--permission-prompt-tool stdio` (v1 always installs `canUseTool`, `ClaudeAdapterV2.ts:9020`),
//!   `--resume=<id>` or `--session-id=<id>` (`ClaudeAdapterV2.ts:629-631`),
//!   `--allowedTools mcp__goat__goat_describe` (read-only GOAT meta-tool pre-approval; write/call
//!   tools go through `can_use_tool`), `--tools default` (the `claude_code`
//!   preset), `--permission-mode` and `--allow-dangerously-skip-permissions`,
//!   `--include-partial-messages`, `--add-dir <cwd>`, extra launch args, then `--settings`.
//! - permission mode per runtime mode: `permissionModeForClaudeRuntimePolicy`
//!   (`ClaudeAdapterV2.ts:1338-1384`) with no interaction mode, approval or sandbox policy.
//! - launch-arg folds: `makeClaudeQueryOptions` (`ClaudeAdapterV2.ts:606-621,674-679`) and
//!   `readClaudeAppendSystemPromptFile` (`ClaudeLaunchArgs.ts:56-90`).
//! - environment: `mergeClaudeProcessEnvironment` (`provider/Drivers/ClaudeHome.ts:49-89`), the SDK's
//!   `NODE_OPTIONS`/`DEBUG` removal, `claudeMcpProxyBypassEnvironment` (`claudeMcpProxyBypass.ts`)
//!   and `MCP_CONNECTION_NONBLOCKING=0` on resume (`claudeQueryEnvironment`, `ClaudeAdapterV2.ts:533-556`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{ModelSelection, ProviderInteractionMode, RuntimeMode};
use serde_json::{Map, Value, json};

use crate::process::Launch;

/// Claude Code permission modes (`sdk.d.ts` `PermissionMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionMode {
    Default,
    AcceptEdits,
    Auto,
    BypassPermissions,
    Plan,
    DontAsk,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::Auto => "auto",
            Self::BypassPermissions => "bypassPermissions",
            Self::Plan => "plan",
            Self::DontAsk => "dontAsk",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "default" => Self::Default,
            "acceptEdits" => Self::AcceptEdits,
            "auto" => Self::Auto,
            "bypassPermissions" => Self::BypassPermissions,
            "plan" => Self::Plan,
            "dontAsk" => Self::DontAsk,
            _ => return None,
        })
    }

    /// v1 `permissionModeForClaudeRuntimePolicy` when only `runtimeMode` is set.
    pub fn for_runtime_mode(mode: RuntimeMode) -> Self {
        match mode {
            RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => Self::Default,
            RuntimeMode::AutoAcceptEdits => Self::AcceptEdits,
            RuntimeMode::Auto => Self::Auto,
            RuntimeMode::FullAccess => Self::BypassPermissions,
        }
    }

    /// Resolve the effective permission mode from `runtime_mode` and `interaction_mode`.
    /// `ProviderInteractionMode::Plan` always enforces `PermissionMode::Plan` (read-only planning).
    pub fn for_modes(mode: RuntimeMode, interaction_mode: Option<ProviderInteractionMode>) -> Self {
        if matches!(interaction_mode, Some(ProviderInteractionMode::Plan)) {
            return Self::Plan;
        }
        Self::for_runtime_mode(mode)
    }
}

/// The model part of a v1 `ModelSelection` as Claude Code takes it: v1
/// `compileClaudeModelSelection` (`claudeModelOptions.ts`) against the bundled catalog
/// ([crate::catalog::compile]): catalog effort with its `effortMap`, the `[1m]` model suffix, the
/// Ultracode toggle and Ultrathink as a prompt prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledModel {
    pub api_model_id: String,
    pub effort: Option<String>,
    /// An effort sent as a prompt prefix, not `--effort` (v1 `promptEffort`: `ultrathink`).
    pub prompt_effort: Option<String>,
    /// Claude settings from the options (`alwaysThinkingEnabled`, `fastMode`, `ultracode`).
    pub settings: Vec<(String, bool)>,
}

impl CompiledModel {
    pub fn compile(selection: &ModelSelection) -> Self {
        let compiled = crate::catalog::compile(selection);
        Self {
            api_model_id: compiled.api_model_id,
            effort: compiled.effort,
            prompt_effort: compiled.prompt_effort,
            settings: compiled.settings,
        }
    }

    fn thinking_enabled(&self) -> bool {
        !self
            .settings
            .iter()
            .any(|(key, value)| key == "alwaysThinkingEnabled" && !value)
    }
}

/// New session with a GOAT-chosen id, or resume of an existing one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionIdentity {
    New(String),
    Resume(String),
}

impl SessionIdentity {
    pub fn id(&self) -> &str {
        match self {
            Self::New(id) | Self::Resume(id) => id,
        }
    }
}

/// How the driver starts `claude` (v1 `ClaudeSettings.binaryPath`, `launchArgs`, instance env).
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// Program to run; `claude` on PATH by default.
    pub binary: PathBuf,
    /// Extra arguments (v1 `launchArgs`, already split into words).
    pub launch_args: Vec<String>,
    /// Instance environment, applied last (v1 `mergeProviderInstanceEnvironment`). Set
    /// `CLAUDE_CONFIG_DIR` here to give GOAT its own Claude home.
    pub env: Vec<(String, String)>,
    pub nice: i32,
    pub kill_grace: Duration,
    /// Folders Claude may read but never edit: `Edit` and `Write` deny rules in the launch's
    /// `--settings` (the thread's attachments folder, which also holds the host's stored tool
    /// outputs).
    pub read_only_dirs: Vec<PathBuf>,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            binary: PathBuf::from("claude"),
            launch_args: Vec::new(),
            env: Vec::new(),
            nice: 10,
            kill_grace: Duration::from_secs(5),
            read_only_dirs: Vec::new(),
        }
    }
}

/// One launch of the CLI.
#[derive(Debug, Clone)]
pub struct LaunchRequest<'a> {
    pub cwd: &'a str,
    pub model: &'a CompiledModel,
    pub permission_mode: PermissionMode,
    pub identity: &'a SessionIdentity,
    /// GOAT MCP endpoint URL, for the proxy exemption.
    pub mcp_url: Option<&'a str>,
    /// How the process holds native subagents to the thread's limit.
    pub subagents: SubagentPolicy,
}

/// v1 `claudeNativeSubagentPolicy` (ClaudeNativeSubagentPolicy.ts:12-26): Claude Code counts its
/// running subagents itself. No limit keeps its default; zero removes the Agent tool (also
/// covering internal launches, and every GOAT bot session); a positive limit caps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SubagentPolicy {
    #[default]
    Default,
    /// `CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS`, read at every subagent launch (2.1.217 and later).
    Cap(u32),
    /// `--disallowedTools Agent,Task`.
    Off,
}

impl SubagentPolicy {
    /// From `SessionSpec.native_subagent_limit`.
    pub fn for_limit(limit: Option<u32>) -> Self {
        match limit {
            None => Self::Default,
            Some(0) => Self::Off,
            Some(n) => Self::Cap(n),
        }
    }
}

/// v1 `CLAUDE_MAX_CONCURRENT_SUBAGENTS` (ClaudeNativeSubagentPolicy.ts:4).
const CLAUDE_MAX_CONCURRENT_SUBAGENTS: &str = "CLAUDE_CODE_MAX_CONCURRENT_SUBAGENTS";

/// v1 `CLAUDE_SUBAGENT_CAP_VERSION`: older Claude Code ignores the cap.
const CLAUDE_SUBAGENT_CAP_VERSION: (u64, u64, u64) = (2, 1, 217);

/// v1 `claudeIgnoresSubagentCap` (ClaudeNativeSubagentPolicy.ts:8-11): an older or unreadable
/// Claude Code version ignores the cap, so a capped process opens without Agent instead.
pub fn ignores_subagent_cap(version: Option<&str>) -> bool {
    let Some(version) = version else {
        return true;
    };
    let mut parts = version.trim().split(['.', '-', '+']);
    let mut next = || parts.next().and_then(|p| p.parse::<u64>().ok());
    match (next(), next(), next()) {
        (Some(major), Some(minor), Some(patch)) => {
            (major, minor, patch) < CLAUDE_SUBAGENT_CAP_VERSION
        }
        _ => true,
    }
}

/// What the launch arguments fold into the session instead of argv.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchFolds {
    /// `--append-system-prompt-file` text, then `--append-system-prompt` (v1 order).
    pub append_system_prompt: Vec<String>,
    /// `--permission-mode` / `--dangerously-skip-permissions` from the launch arguments.
    pub permission_mode: Option<PermissionMode>,
    /// The `--settings` object from the launch arguments (v1 `launchArgSettings`).
    pub settings: Map<String, Value>,
}

/// Environment variable Claude Code uses to key its on-disk task list (`#49420` parity).
/// Pinning it to the GOAT thread id preserves tasks across `/clear` inside the same thread.
pub const CLAUDE_TASK_LIST_ID_ENV: &str = "CLAUDE_CODE_TASK_LIST_ID";

/// Sanitize a task list identifier the same way Claude Code maps it to `<config_dir>/tasks/<id>`
/// (non-alphanumeric chars other than `_` and `-` become `-`).
pub fn sanitize_task_list_id(list_id: &str) -> String {
    list_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn explicit_task_list_id(env: &[(String, String)]) -> Option<String> {
    env.iter()
        .rev()
        .find(|(k, _)| k == CLAUDE_TASK_LIST_ID_ENV)
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// Resolve the effective `CLAUDE_CODE_TASK_LIST_ID` for a thread: preserves an explicit non-empty
/// instance override in `env`, otherwise pins to `thread_id` so `/clear` does not reset tasks.
pub fn claude_task_list_id(env: &[(String, String)], thread_id: &str) -> String {
    explicit_task_list_id(env).unwrap_or_else(|| thread_id.to_owned())
}

/// Resolve `<config_dir>/tasks/<sanitized(list_id)>` using `CLAUDE_CONFIG_DIR` (resolved against
/// `cwd` when relative) or `$HOME/.claude`. Returns `None` when `list_id` is empty/whitespace or
/// sanitizes to an unsafe path segment (never returns the shared `<config_dir>/tasks` root).
pub fn claude_task_list_directory(
    env: &[(String, String)],
    cwd: &str,
    list_id: &str,
) -> Option<PathBuf> {
    let trimmed = list_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let sanitized = sanitize_task_list_id(trimmed);
    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        return None;
    }
    let config_dir = env
        .iter()
        .rev()
        .find(|(k, _)| k == "CLAUDE_CONFIG_DIR")
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .or_else(|| {
            std::env::var("CLAUDE_CONFIG_DIR")
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        })
        .map(|dir| resolve_path(cwd, &dir))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")))?;
    Some(config_dir.join("tasks").join(sanitized))
}

/// Sessions started before GOAT pinned `CLAUDE_CODE_TASK_LIST_ID` stored tasks under the native
/// Claude session id. On resume, copy that legacy task directory into the thread-keyed directory
/// once if no explicit override is configured and the target does not already exist. Best-effort:
/// returns `true` if migrated, `false` otherwise (never fails session startup, never follows
/// symlinks on `tasks/`, `source`, `target`, or children, and bounds copied files/bytes).
pub fn adopt_session_task_list(
    env: &[(String, String)],
    cwd: &str,
    thread_id: &str,
    resumed_session_id: &str,
) -> bool {
    if explicit_task_list_id(env).is_some()
        || thread_id.trim().is_empty()
        || resumed_session_id.trim().is_empty()
    {
        return false;
    }
    let Some(target) = claude_task_list_directory(env, cwd, thread_id) else {
        return false;
    };
    let Some(source) = claude_task_list_directory(env, cwd, resumed_session_id) else {
        return false;
    };
    if source == target {
        return false;
    }
    // Refuse if the shared `tasks/` root is a symlink.
    if let Some(tasks_root) = target.parent()
        && let Ok(root_meta) = std::fs::symlink_metadata(tasks_root)
        && (root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir())
    {
        return false;
    }
    // Use `symlink_metadata` so a dangling symlink at `target` is treated as occupied (refused).
    match std::fs::symlink_metadata(&target) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        _ => return false,
    }
    // Require `source` to be a real non-symlink directory.
    let Ok(src_meta) = std::fs::symlink_metadata(&source) else {
        return false;
    };
    if src_meta.file_type().is_symlink() || !src_meta.file_type().is_dir() {
        return false;
    }
    let mut budget = TaskCopyBudget::default();
    if copy_task_dir(&source, &target, 0, &mut budget).is_ok() {
        true
    } else {
        let _ = std::fs::remove_dir_all(&target);
        false
    }
}

#[derive(Default)]
struct TaskCopyBudget {
    files: usize,
    bytes: u64,
}

fn copy_task_dir(
    source: &Path,
    target: &Path,
    depth: usize,
    budget: &mut TaskCopyBudget,
) -> std::io::Result<()> {
    const MAX_DEPTH: usize = 4;
    const MAX_FILES: usize = 256;
    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    if depth > MAX_DEPTH {
        return Ok(());
    }
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let src = entry.path();
        let dst = target.join(entry.file_name());
        if file_type.is_dir() {
            copy_task_dir(&src, &dst, depth + 1, budget)?;
        } else if file_type.is_file() {
            budget.files += 1;
            if budget.files > MAX_FILES {
                return Err(std::io::Error::other("task directory exceeds file limit"));
            }
            let len = entry.metadata()?.len();
            budget.bytes = budget.bytes.saturating_add(len);
            if budget.bytes > MAX_BYTES {
                return Err(std::io::Error::other("task directory exceeds byte limit"));
            }
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

/// v1 `CLAUDE_HOST_SESSION_VARIABLES` (`ClaudeHome.ts:49-63`) plus the SDK's removals.
pub(crate) const REMOVED_ENV: [&str; 15] = [
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_HOST_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_DESKTOP_APP_VERSION",
    "CLAUDE_EFFORT",
    "CLAUDE_PID",
    "CLAUDE_AGENT_SDK_VERSION",
    "ELECTRON_RUN_AS_NODE",
    "NODE_OPTIONS",
    "DEBUG",
];

/// GOAT's own agent identity must not leak into the Claude child (same rule as the Codex driver).
pub(crate) const REMOVED_ENV_PREFIXES: [&str; 2] = ["GOAT_", "T3CODE_"];
pub(crate) const REMOVED_HOST_IDENTITY: [&str; 4] = [
    "CODEX_THREAD_ID",
    "CODEX_SESSION_ID",
    "CODEX_TOOL_CALL_ID",
    "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
];

/// Strictly read-only GOAT MCP tools pre-approved via `--allowedTools` on launch.
///
/// Only `goat_describe` (`effect: "read"`) is pre-approved here; `goat_call`
/// (`effect: "destructive"`) and `goat_screen_run` (`effect: "write"`) are intentionally omitted
/// so Claude Code routes them through `can_use_tool` in non-bypass permission modes, where the
/// driver enforces the read-only vs approval boundary.
pub const GOAT_MCP_READ_ONLY_ALLOWED_TOOLS: &str = "mcp__goat__goat_describe";

/// Split launch args into flags the driver folds and the rest, in order (v1 `parseCliArgs` with
/// `claudeLaunchArgParseOptions`: `--flag value`, `--flag=value`, bare boolean flags).
fn parse_launch_args(args: &[String]) -> Vec<(String, Option<String>, Vec<String>)> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let word = &args[index];
        index += 1;
        let Some(flag) = word.strip_prefix("--") else {
            // A stray positional stays where it was.
            out.push((String::new(), None, vec![word.clone()]));
            continue;
        };
        if let Some((name, value)) = flag.split_once('=') {
            out.push((
                name.to_string(),
                Some(value.to_string()),
                vec![word.clone()],
            ));
            continue;
        }
        let takes_value = index < args.len() && !args[index].starts_with("--");
        if takes_value && flag != "dangerously-skip-permissions" {
            let value = args[index].clone();
            index += 1;
            out.push((
                flag.to_string(),
                Some(value.clone()),
                vec![word.clone(), value],
            ));
        } else {
            out.push((flag.to_string(), None, vec![word.clone()]));
        }
    }
    out
}

/// Build the process launch. Errors carry v1's wording and mean nothing was started.
pub fn build_launch(
    options: &LaunchOptions,
    request: &LaunchRequest<'_>,
) -> Result<(Launch, LaunchFolds, PermissionMode), String> {
    let mut folds = LaunchFolds::default();
    let mut passthrough: Vec<String> = Vec::new();
    let mut add_dirs: Vec<String> = Vec::new();
    let mut settings = Map::new();
    let mut thinking_display: Option<String> = None;
    let mut launch_append: Option<String> = None;
    // `--settings` files, so a project-owned one never approves project MCP servers.
    let mut settings_files: Vec<PathBuf> = Vec::new();
    for (name, value, words) in parse_launch_args(&options.launch_args) {
        match name.as_str() {
            "permission-mode" => {
                folds.permission_mode = value.as_deref().and_then(PermissionMode::parse);
            }
            "dangerously-skip-permissions" => {
                if value.is_none() || value.as_deref() == Some("true") {
                    folds.permission_mode = folds
                        .permission_mode
                        .or(Some(PermissionMode::BypassPermissions));
                }
            }
            "append-system-prompt" => match value {
                Some(text) => launch_append = Some(text),
                None => {
                    return Err("The --append-system-prompt launch argument has no text. Add it after the flag in the Claude launch arguments, then send the message again.".to_string());
                }
            },
            "append-system-prompt-file" => {
                let file = value.unwrap_or_default();
                if file.is_empty() {
                    return Err("The --append-system-prompt-file launch argument has no file path. Add it after the flag in the Claude launch arguments, then send the message again.".to_string());
                }
                let path = resolve_path(request.cwd, &file);
                let text = std::fs::read_to_string(&path).map_err(|_| {
                    format!(
                        "Claude could not read the --append-system-prompt-file launch argument at {}. Fix the path in the Claude launch arguments, then send the message again.",
                        path.display()
                    )
                })?;
                let text = text
                    .strip_suffix("\r\n")
                    .or_else(|| text.strip_suffix('\n'))
                    .unwrap_or(&text)
                    .to_string();
                folds.append_system_prompt.insert(0, text);
            }
            "settings" => {
                let raw = value.unwrap_or_default();
                let trimmed = raw.trim();
                let parsed: Option<Value> = if trimmed.starts_with('{') {
                    serde_json::from_str(trimmed).ok()
                } else if trimmed.is_empty() {
                    None
                } else {
                    let file = resolve_path(request.cwd, trimmed);
                    settings_files.push(file.clone());
                    std::fs::read_to_string(file)
                        .ok()
                        .and_then(|text| serde_json::from_str(&text).ok())
                };
                match parsed {
                    Some(Value::Object(map)) => settings.extend(map),
                    _ => {
                        return Err("Claude could not read the --settings launch argument as a JSON object. Fix it in the Claude launch arguments, then send the message again.".to_string());
                    }
                }
            }
            "add-dir" => add_dirs.extend(value),
            "thinking-display" => thinking_display = value,
            _ => passthrough.extend(words),
        }
    }
    if let Some(text) = launch_append.filter(|text| !text.is_empty()) {
        folds.append_system_prompt.push(text);
    }
    folds.append_system_prompt.retain(|text| !text.is_empty());

    // Plan mode is always fail-closed: configured launchArgs (such as --dangerously-skip-permissions)
    // must never widen a read-only Plan session or cause permission_mode mismatch relaunch loops.
    let permission_mode = if request.permission_mode == PermissionMode::Plan {
        PermissionMode::Plan
    } else {
        folds.permission_mode.unwrap_or(request.permission_mode)
    };
    // When `CLAUDE_CODE_AUTO_COMPACT_WINDOW` is valid in the instance launch environment, fold
    // `{ autoCompactWindow: N, env: { CLAUDE_CODE_AUTO_COMPACT_WINDOW: "N" } }` into `--settings`
    // (preserving existing user `--settings` JSON keys), matching GOAT v1
    // `ClaudeAdapterV2.ts:645-667` so Claude CLI compaction and `usage::resolve_auto_compact_window`
    // stay 100% in sync.
    if let Some(window) = options
        .env
        .iter()
        .rev()
        .find(|(k, _)| k == "CLAUDE_CODE_AUTO_COMPACT_WINDOW")
        .and_then(|(_, v)| valid_auto_compact_window(v))
    {
        settings.insert("autoCompactWindow".to_string(), json!(window));
        let mut env_obj = settings
            .remove("env")
            .and_then(|v| match v {
                Value::Object(map) => Some(map),
                _ => None,
            })
            .unwrap_or_default();
        env_obj.insert(
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW".to_string(),
            json!(window.to_string()),
        );
        settings.insert("env".to_string(), Value::Object(env_obj));
    }
    folds.settings = settings.clone();
    let model = request.model;
    for (key, value) in &model.settings {
        settings.insert(key.clone(), json!(value));
    }
    // v1 puts the cap in the flag-tier settings env as well as the process env
    // (ClaudeAdapterV2.ts:8994, 9042), so a user settings env cannot lift it.
    if let SubagentPolicy::Cap(limit) = request.subagents {
        let mut env_obj = match settings.remove("env") {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        env_obj.insert(
            CLAUDE_MAX_CONCURRENT_SUBAGENTS.into(),
            json!(limit.to_string()),
        );
        settings.insert("env".into(), Value::Object(env_obj));
    }
    // v1 resolveToolSearchOverride (ClaudeAdapterV2.ts:2352-2362, 560-574): Claude Code's `auto`
    // tool search sends every MCP schema in full while they fit under a share of the context
    // window, which GOAT's tools do on 1M models, so an `auto` setting becomes `true`.
    if tool_search_override(resolve_tool_search(&settings, request.cwd, options).as_deref()) {
        let mut env_obj = match settings.remove("env") {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        env_obj.insert("ENABLE_TOOL_SEARCH".into(), json!("true"));
        settings.insert("env".into(), Value::Object(env_obj));
    }
    // GOAT 2 keeps attachments beside the host's stored tool outputs, so the folder is added for
    // reading only: deny rules win over allow rules and every permission mode (Claude Code
    // permission rules; an absolute path is written `//path`).
    if !options.read_only_dirs.is_empty() {
        let mut permissions = match settings.remove("permissions") {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let mut deny = match permissions.remove("deny") {
            Some(Value::Array(rules)) => rules,
            _ => Vec::new(),
        };
        for dir in &options.read_only_dirs {
            let path = dir.to_string_lossy();
            let rooted = format!("/{}", path.trim_end_matches('/'));
            for tool in ["Edit", "Write"] {
                deny.push(json!(format!("{tool}({rooted}/**)")));
            }
        }
        permissions.insert("deny".into(), Value::Array(deny));
        settings.insert("permissions".into(), Value::Object(permissions));
    }
    // v1: thinking summaries unless thinking is off or the launch args omit them.
    let summaries = model.thinking_enabled() && thinking_display.as_deref() != Some("omitted");
    // PERF-P0-09: a session folder's `.mcp.json` servers start only when the person approved
    // them (crate::project_mcp). With `managed-mcp.json` Claude takes only the managed servers.
    if !crate::text_generation::has_managed_mcp_config() {
        let gate = project_mcp_gate(options, request.cwd, &folds.settings, &settings_files);
        crate::project_mcp::apply(gate, &mut settings, &mut passthrough);
    }

    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
    ]
    .map(String::from)
    .to_vec();
    if summaries {
        args.extend(
            ["--thinking", "adaptive", "--thinking-display", "summarized"].map(String::from),
        );
        settings.insert("showThinkingSummaries".into(), json!(true));
    } else if let Some(display) = &thinking_display {
        args.extend(["--thinking-display".to_string(), display.clone()]);
    }
    if let Some(effort) = &model.effort {
        args.extend(["--effort".to_string(), effort.clone()]);
    }
    if !model.api_model_id.is_empty() {
        args.extend(["--model".to_string(), model.api_model_id.clone()]);
    }
    args.extend(["--permission-prompt-tool", "stdio"].map(String::from));
    if let SessionIdentity::Resume(id) = request.identity {
        args.push(format!("--resume={id}"));
    }
    if request.mcp_url.is_some() {
        args.extend([
            "--allowedTools".to_string(),
            GOAT_MCP_READ_ONLY_ALLOWED_TOOLS.to_string(),
        ]);
    }
    args.extend(["--tools", "default"].map(String::from));
    if request.subagents == SubagentPolicy::Off {
        args.extend(["--disallowedTools", "Agent,Task"].map(String::from));
    }
    args.extend([
        "--permission-mode".to_string(),
        permission_mode.as_str().to_string(),
    ]);
    if permission_mode == PermissionMode::BypassPermissions {
        args.push("--allow-dangerously-skip-permissions".to_string());
    }
    args.push("--include-partial-messages".to_string());
    if !request.cwd.is_empty() {
        args.extend(["--add-dir".to_string(), request.cwd.to_string()]);
    }
    for dir in add_dirs {
        args.extend(["--add-dir".to_string(), dir]);
    }
    if let SessionIdentity::New(id) = request.identity {
        args.push(format!("--session-id={id}"));
    }
    args.extend(passthrough);
    if !settings.is_empty() {
        args.extend([
            "--settings".to_string(),
            Value::Object(settings).to_string(),
        ]);
    }

    let mut launch = Launch::new(options.binary.clone());
    launch.args = args.into_iter().map(OsString::from).collect();
    if !request.cwd.is_empty() {
        launch.cwd = Some(PathBuf::from(request.cwd));
    }
    launch.nice = options.nice;
    launch.kill_grace = options.kill_grace;
    launch.env_remove = REMOVED_ENV
        .iter()
        .chain(REMOVED_HOST_IDENTITY.iter())
        .chain(goat2_engine_api::process::HOST_RUNTIME_ENV_KEYS.iter())
        .map(OsString::from)
        .collect();
    launch.env_remove_prefixes = REMOVED_ENV_PREFIXES.map(String::from).to_vec();
    let mut env: Vec<(String, String)> = vec![
        // v1 ClaudeHome.ts:76, kept verbatim ("goat-rename: legacy").
        ("CLAUDE_CODE_ENTRYPOINT".into(), "t3-code".into()),
    ];
    if matches!(request.identity, SessionIdentity::Resume(_))
        && std::env::var_os("MCP_CONNECTION_NONBLOCKING").is_none()
        && !options
            .env
            .iter()
            .any(|(k, _)| k == "MCP_CONNECTION_NONBLOCKING")
    {
        env.push(("MCP_CONNECTION_NONBLOCKING".into(), "0".into()));
    }
    env.extend(options.env.iter().cloned());
    if let SubagentPolicy::Cap(limit) = request.subagents {
        env.push((CLAUDE_MAX_CONCURRENT_SUBAGENTS.into(), limit.to_string()));
    }
    if let Some(url) = request.mcp_url {
        env.extend(proxy_bypass(url, &options.env));
    }
    launch.env_set = env
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    Ok((launch, folds, permission_mode))
}

/// The interactive `claude` for a session GOAT's engine owns: the same launch as
/// [build_launch] (model, effort, permission mode, merged `--settings`, `--add-dir`, the instance's
/// launch arguments) without what only the stream-json engine uses: `--output-format`,
/// `--input-format`, `--verbose`, `--include-partial-messages`, `--permission-prompt-tool`,
/// `--thinking`, `--thinking-display`, GOAT's `--tools default` and `--resume=`. The launch
/// arguments' appended system prompt (sent at initialize by the engine) becomes
/// `--append-system-prompt`; `--resume <id>` goes last.
pub fn terminal_resume_args(
    options: &LaunchOptions,
    cwd: &str,
    model: &CompiledModel,
    permission_mode: PermissionMode,
    session_id: &str,
) -> Result<Vec<OsString>, String> {
    let identity = SessionIdentity::Resume(session_id.to_owned());
    let (launch, folds, _) = build_launch(
        options,
        &LaunchRequest {
            cwd,
            model,
            permission_mode,
            identity: &identity,
            mcp_url: None,
            subagents: SubagentPolicy::Default,
        },
    )?;
    let mut out = Vec::new();
    let mut words = launch.args.into_iter().peekable();
    while let Some(word) = words.next() {
        let Some(text) = word.to_str() else {
            out.push(word);
            continue;
        };
        match text {
            "--verbose" | "--include-partial-messages" => {}
            "--output-format"
            | "--input-format"
            | "--permission-prompt-tool"
            | "--thinking"
            | "--thinking-display" => {
                words.next();
            }
            "--tools" if words.peek().is_some_and(|value| value == "default") => {
                words.next();
            }
            _ if text.starts_with("--resume=") => {}
            _ => out.push(word),
        }
    }
    if !folds.append_system_prompt.is_empty() {
        out.extend([
            "--append-system-prompt".into(),
            folds.append_system_prompt.join("\n\n").into(),
        ]);
    }
    out.extend(["--resume".into(), session_id.into()]);
    Ok(out)
}

/// Base-10 integer in `100_000..=1_000_000` with no sign or leading zeros (matching GOAT v1
/// The project MCP gate for one launch: the session folder (the CLI's own working directory when
/// none is set) and the Claude home the instance environment, else the host, points at.
fn project_mcp_gate(
    options: &LaunchOptions,
    cwd: &str,
    launch_settings: &Map<String, Value>,
    settings_files: &[PathBuf],
) -> crate::project_mcp::ProjectMcpGate {
    let current = std::env::current_dir().ok();
    let folder = match (cwd.is_empty(), current.as_deref()) {
        (true, Some(current)) => current.to_path_buf(),
        (false, Some(current)) => current.join(cwd),
        (false, None) if Path::new(cwd).is_absolute() => PathBuf::from(cwd),
        // Nowhere to look: fail closed.
        _ => return crate::project_mcp::ProjectMcpGate::Strict,
    };
    let config_dir = options
        .env
        .iter()
        .rev()
        .find(|(k, _)| k == "CLAUDE_CONFIG_DIR")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok())
        .filter(|dir| !dir.trim().is_empty())
        .map(|dir| resolve_path(cwd, &dir));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let files =
        crate::project_mcp::ClaudeHomeFiles::resolve(config_dir.as_deref(), home.as_deref());
    let project_owned = settings_files
        .iter()
        .any(|file| crate::project_mcp::inside_project(&folder, file));
    crate::project_mcp::gate(
        &folder,
        files.as_ref(),
        (!project_owned).then_some(launch_settings),
    )
}

/// Base-10 integer in `100_000..=1_000_000` with no sign or leading zeros (matching GOAT v1
/// `CLAUDE_AUTO_COMPACT_WINDOW_PATTERN`).
fn valid_auto_compact_window(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('0')
        || !trimmed.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    trimmed
        .parse::<u64>()
        .ok()
        .filter(|n| (100_000..=1_000_000).contains(n))
}

fn resolve_path(cwd: &str, path: &str) -> PathBuf {
    let expanded = match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(|home| Path::new(&home).join(rest))
            .unwrap_or_else(|| PathBuf::from(path)),
        None => PathBuf::from(path),
    };
    if expanded.is_absolute() {
        expanded
    } else {
        Path::new(if cwd.is_empty() { "." } else { cwd }).join(expanded)
    }
}

/// v1 `claudeMcpProxyBypassEnvironment`: exempt the MCP host from any proxy.
fn proxy_bypass(url: &str, instance_env: &[(String, String)]) -> Vec<(String, String)> {
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split(['/', '?'])
        .next()
        .unwrap_or_default();
    let host = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or_default()
    } else {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    };
    let lookup = |key: &str| {
        instance_env
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var(key).ok())
    };
    let lower = lookup("no_proxy");
    let existing = lookup("NO_PROXY").or(lower.clone()).unwrap_or_default();
    let mut entries: Vec<String> = existing
        .split(',')
        .map(|entry| entry.trim().to_string())
        .filter(|entry| !entry.is_empty())
        .collect();
    if host.is_empty() || entries.iter().any(|entry| entry == "*" || entry == host) {
        return Vec::new();
    }
    entries.push(host.to_string());
    let value = entries.join(",");
    let mut out = vec![("NO_PROXY".to_string(), value.clone())];
    if lower.is_some() {
        out.push(("no_proxy".to_string(), value));
    }
    out
}

/// The effective `ENABLE_TOOL_SEARCH` (v1 resolveToolSearchOverride, ClaudeAdapterV2.ts:2352-2362):
/// the launch arguments' settings env, then local, project and user settings files (the Claude
/// home's `settings.json`), then the process environment.
fn resolve_tool_search(
    launch_settings: &Map<String, Value>,
    cwd: &str,
    options: &LaunchOptions,
) -> Option<String> {
    let from = |settings: &Value| {
        settings
            .get("env")
            .and_then(|env| env.get("ENABLE_TOOL_SEARCH"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    if let Some(value) = from(&Value::Object(launch_settings.clone())) {
        return Some(value);
    }
    let launch_env = |name: &str| {
        options
            .env
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let config_dir = launch_env("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")));
    if let Some(config_dir) = config_dir {
        for file in crate::usage::settings_files(cwd, &config_dir) {
            let value = std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .and_then(|settings| from(&settings));
            if value.is_some() {
                return value;
            }
        }
    }
    launch_env("ENABLE_TOOL_SEARCH").or_else(|| std::env::var("ENABLE_TOOL_SEARCH").ok())
}

/// v1 `claudeToolSearchOverride` (ClaudeAdapterV2.ts:560-574): `auto` or `auto:N` with N in
/// 1..=99 (Claude Code clamps N to 0..=100; an unparsable N counts as `auto`) becomes `true`;
/// `auto:0` already means on and `auto:100` off.
pub fn tool_search_override(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value == "auto" {
        return true;
    }
    let Some(percent) = value.strip_prefix("auto:") else {
        return false;
    };
    match parse_claude_integer(percent) {
        None => true,
        Some(n) => {
            let clamped = n.clamp(0, 100);
            clamped > 0 && clamped < 100
        }
    }
}

/// v1 `parseClaudeInteger` (ClaudeQueryFlags.ts:21-33, Claude Code 2.1.310's `auto:N` parse):
/// scientific notation counts when it is an integer, grouped digits (`1_000`, `1,000`,
/// `1 000`) are joined, anything else is JavaScript `parseInt` (leading digits). None is NaN.
pub fn parse_claude_integer(text: &str) -> Option<i64> {
    let value = text.trim();
    if value.len() <= 32
        && let Some((mantissa, exponent)) = value.split_once(['e', 'E'])
        && is_decimal(mantissa)
        && is_signed_digits(exponent)
    {
        let number: f64 = value.parse().ok()?;
        return (number.is_finite() && number.fract() == 0.0).then_some(number as i64);
    }
    if value.len() <= 32
        && let Some(joined) = grouped_integer(value)
    {
        return joined.parse().ok();
    }
    // parseInt: optional sign, then the leading run of digits.
    let (sign, rest) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.strip_prefix('+').unwrap_or(value)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<i64>().ok().map(|n| sign * n)
}

/// The mantissa of v1's scientific pattern: `[+-]?(\d+(\.\d*)?|\.\d+)`.
fn is_decimal(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let all_digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    match unsigned.split_once('.') {
        Some((whole, fraction)) => {
            all_digits(whole) && all_digits(fraction) && !(whole.is_empty() && fraction.is_empty())
        }
        None => !unsigned.is_empty() && all_digits(unsigned),
    }
}

fn is_signed_digits(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    !unsigned.is_empty() && unsigned.chars().all(|c| c.is_ascii_digit())
}

/// v1 `[+-]?\d{1,3}([_,\u00A0\u202F ])\d{3}(?:\1\d{3})*`: the digits joined.
fn grouped_integer(text: &str) -> Option<String> {
    let (sign, rest) = match text.strip_prefix(['+', '-']) {
        Some(rest) => (&text[..1], rest),
        None => ("", text),
    };
    let separator = rest.chars().find(|c| !c.is_ascii_digit())?;
    if !['_', ',', '\u{00A0}', '\u{202F}', ' '].contains(&separator) {
        return None;
    }
    let groups: Vec<&str> = rest.split(separator).collect();
    let first = groups.first()?;
    let valid = (1..=3).contains(&first.len())
        && groups.len() >= 2
        && first.chars().all(|c| c.is_ascii_digit())
        && groups[1..]
            .iter()
            .all(|g| g.len() == 3 && g.chars().all(|c| c.is_ascii_digit()));
    valid.then(|| format!("{sign}{}", groups.concat()))
}

#[cfg(test)]
mod host_identity_tests {
    use super::REMOVED_HOST_IDENTITY;

    #[test]
    fn removed_host_identity_includes_passkey_bridge_and_host_runtime_env() {
        assert!(REMOVED_HOST_IDENTITY.contains(&"CODEX_THREAD_ID"));
        for name in [
            "GOAT2_HOST_TOKEN",
            "GOAT2_PASSKEY_BRIDGE_TOKEN",
            "GOAT2_PASSKEY_BRIDGE_SOCKET",
            "GOAT2_PASSKEY_HELPER",
            "GOAT2_DATA_DIR",
            "GOAT2_HOST_PORT",
            "GOAT2_HOST_OWNER",
            "GOAT2_APP_OWNER_ID",
            "GOAT2_ENGINE_HELPER_ENTRY",
            "GOAT2_FORGE_HELPER_ENTRY",
            "GOAT2_EMULATOR_IDLE_TIMEOUT_SECS",
        ] {
            assert!(
                goat2_engine_api::process::HOST_RUNTIME_ENV_KEYS.contains(&name),
                "expected {name} in HOST_RUNTIME_ENV_KEYS"
            );
        }
    }

    #[test]
    fn plan_interaction_mode_overrides_full_access_runtime_mode() {
        use super::PermissionMode;
        use goat2_contracts::{ProviderInteractionMode, RuntimeMode};

        assert_eq!(
            PermissionMode::for_modes(RuntimeMode::FullAccess, Some(ProviderInteractionMode::Plan)),
            PermissionMode::Plan
        );
        assert_eq!(
            PermissionMode::for_modes(
                RuntimeMode::FullAccess,
                Some(ProviderInteractionMode::Default)
            ),
            PermissionMode::BypassPermissions
        );
        assert_eq!(
            PermissionMode::for_modes(RuntimeMode::AutoAcceptEdits, None),
            PermissionMode::AcceptEdits
        );

        let options = super::LaunchOptions {
            launch_args: vec!["--dangerously-skip-permissions".into()],
            ..super::LaunchOptions::default()
        };
        let model = super::CompiledModel::compile(&goat2_contracts::ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "claude-opus-5-5".into(),
            options: None,
        });
        let identity = super::SessionIdentity::New("sess-plan".into());
        let (launch, _, effective) = super::build_launch(
            &options,
            &super::LaunchRequest {
                cwd: "/tmp",
                model: &model,
                permission_mode: PermissionMode::Plan,
                identity: &identity,
                mcp_url: None,
                subagents: super::SubagentPolicy::Default,
            },
        )
        .expect("build_launch");
        assert_eq!(effective, PermissionMode::Plan);
        assert!(
            launch
                .args
                .windows(2)
                .any(|w| w[0] == "--permission-mode" && w[1] == "plan"),
            "args must pass --permission-mode plan: {:?}",
            launch.args
        );
    }

    #[test]
    fn claude_manifest_models_populate_context_window_and_modalities() {
        let models = crate::probe::manifest_models(None);
        assert!(!models.is_empty());
        let opus = models
            .iter()
            .find(|m| m.slug == "claude-opus-5-5")
            .expect("claude-opus-5-5 in manifest");
        let caps = opus.capabilities.as_ref().expect("capabilities");
        assert_eq!(caps.context_window_tokens, Some(1_000_000));
        assert_eq!(caps.supports_reasoning, Some(true));
        assert_eq!(caps.supports_fast_mode, Some(true));
        let inputs = caps.input_modalities.as_ref().expect("input_modalities");
        assert_eq!(inputs.image, Some(true));
        assert_eq!(inputs.pdf, Some(true));
    }
}
