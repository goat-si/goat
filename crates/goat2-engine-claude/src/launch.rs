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
//!   and non-blocking MCP startup (`MCP_CONNECTION_NONBLOCKING=true`) so stalled external MCP
//!   servers cannot block session initialization or resume.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{ModelSelection, ProviderInteractionMode, RuntimeMode};
use serde_json::{Map, Value, json};

use crate::process::Launch;

mod build;
pub(crate) mod parse;
mod prompt_cache;
mod task_list;
mod thinking;
mod tool_env;
#[allow(unused_imports, reason = "the parent re-exports what build defines")]
pub use build::*;
#[allow(unused_imports, reason = "the parent re-exports what parse defines")]
pub use parse::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what task_list defines"
)]
pub use task_list::*;
pub(crate) use thinking::launch_limits_thinking;
pub use tool_env::route_tool_commands;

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

    /// This mode, narrowed to the one the launch arguments pin. A pinned mode that allows more is
    /// not taken: the thread's own mode is the most a session gets.
    pub fn narrowed_to(self, pinned: Option<Self>) -> Self {
        let reach = |mode: Self| match mode {
            Self::Plan => 0,
            Self::DontAsk => 1,
            Self::Default => 2,
            Self::AcceptEdits => 3,
            Self::Auto => 4,
            Self::BypassPermissions => 5,
        };
        pinned
            .filter(|pinned| reach(*pinned) < reach(self))
            .unwrap_or(self)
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
    /// The model cannot run with thinking off ([thinking]): Claude 5.6, any other catalog model
    /// without a thinking switch, or a model Claude Code reports with `supportsThinkingOff: false`.
    pub mandatory_thinking: bool,
}

impl CompiledModel {
    pub fn compile(selection: &ModelSelection) -> Self {
        let compiled = crate::catalog::compile(selection);
        Self {
            api_model_id: compiled.api_model_id,
            effort: compiled.effort,
            prompt_effort: compiled.prompt_effort,
            settings: compiled.settings,
            mandatory_thinking: compiled.mandatory_thinking,
        }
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
    /// Where each CLI launch is recorded (#5694) and gets the shell prefix its tool commands run through (#5684); the
    /// host sets it (`<data dir>/claude-processes`, Unix).
    pub processes: Option<crate::process::orphans::ProcessRegistry>,
    /// The id of the provider instance, once [crate::engine::instance_launch] knows it.
    pub account: Option<String>,
    /// The host's workspace policy. Without it, project skills are read from the session folder only.
    pub workspace_trust: Option<crate::WorkspaceTrust>,
}

/// Explicit empty MCP server config passed alongside `--strict-mcp-config` on confined and
/// tool-free launches.
pub(crate) const EMPTY_MCP_CONFIG_JSON: &str = "{\"mcpServers\":{}}";

impl LaunchOptions {
    /// Headless launches need explicit permission to recover a damaged config, and
    /// instance-configured `CLAUDE_CONFIG_DIR` expands leading `~`/`~/`/`~\` while inherited host
    /// values remain literal. An inherited or instance setting (including an empty value) takes
    /// precedence for restore-from-backup.
    pub(crate) fn cli_overrides(&self) -> Vec<(String, String)> {
        const RESTORE: &str = "CLAUDE_CODE_RESTORE_CONFIG_FROM_BACKUP";
        let home = parse::resolve_home_dir(&self.env);
        let mut env: Vec<(String, String)> = self
            .env
            .iter()
            .map(|(name, value)| {
                if goat2_engine_api::process::env_name_matches(name, "CLAUDE_CONFIG_DIR")
                    && !value.trim().is_empty()
                {
                    let expanded = parse::expand_instance_config_dir(value, home.as_deref());
                    (name.clone(), expanded.to_string_lossy().into_owned())
                } else {
                    (name.clone(), value.clone())
                }
            })
            .collect();
        if std::env::var_os(RESTORE).is_none()
            && !env
                .iter()
                .any(|(name, _)| goat2_engine_api::process::env_name_matches(name, RESTORE))
        {
            env.push((RESTORE.into(), "1".into()));
        }
        env
    }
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
            processes: None,
            account: None,
            workspace_trust: None,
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
    !at_least(version, CLAUDE_SUBAGENT_CAP_VERSION)
}

/// Whether `version` can be read and is `minimum` or newer.
fn at_least(version: Option<&str>, minimum: (u64, u64, u64)) -> bool {
    let mut parts = version.unwrap_or_default().trim().split(['.', '-', '+']);
    let mut next = || parts.next().and_then(|p| p.parse::<u64>().ok());
    match (next(), next(), next()) {
        (Some(major), Some(minor), Some(patch)) => (major, minor, patch) >= minimum,
        _ => false,
    }
}

const AWAIT_INITIALIZE: &str = "--await-initialize";
/// The first Claude Code with [AWAIT_INITIALIZE] (published SDK types 0.3.358). An older one exits
/// on the unknown option.
const AWAIT_INITIALIZE_VERSION: (u64, u64, u64) = (2, 1, 261);

/// Makes Claude Code read GOAT's `initialize` before it starts up, and exit with the reason when
/// anything else arrives first (a wrapper script that writes to or reads its input), instead of
/// GOAT waiting for its boot deadline. `initialize` must then be the first line written. Returns
/// whether the launch has the flag.
pub(crate) fn await_initialize(launch: &mut Launch, version: Option<&str>) -> bool {
    let has = |flag: &str| {
        (launch.args.iter())
            .filter_map(|arg| arg.to_str()?.strip_prefix(flag))
            .any(|rest| rest.is_empty() || rest.starts_with('='))
    };
    if has(AWAIT_INITIALIZE) {
        return true;
    }
    // Claude Code refuses the two together.
    if has("--sdk-url") || !at_least(version, AWAIT_INITIALIZE_VERSION) {
        return false;
    }
    launch.args.push(AWAIT_INITIALIZE.into());
    true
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

/// `CLAUDE_CODE_ENTRYPOINT` on every Claude launch.
pub(crate) const CLAUDE_ENTRYPOINT: &str = "goat2";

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

#[cfg(test)]
mod host_identity_tests;
