//! The engine seam shared by the host and every engine driver.
//!
//! `goat2-host` drives engines only through [EngineFactory] and [EngineSession]; drivers
//! (`goat2-engine-codex` in Part 1, Claude and ACP in Part 2) implement them. Trait and types
//! only, so drivers never depend on the host (`docs/structure/40_deps.md`). Owner: lane E.
//!
//! Driver results follow `docs/structure/30_wire.md`: a steer or turn start answers
//! `Accepted | Declined | RefusedUnowned | Unknown`, which the host records as `input.delivered`.

pub mod agent_memory_limit;
pub mod brain_deadline;
#[cfg(windows)]
pub mod conpty;
pub mod fs_gate;
pub mod install_lock;
pub mod node_inspector;
pub mod owned_groups;
#[cfg(windows)]
pub mod owner_acl;
pub mod path_env;
pub mod private_fs;
pub mod process;
pub mod spawn_guard;
pub mod terminal_text;
pub mod time;
pub mod tool_media;
pub mod tool_redaction;
pub mod verbatim;
pub mod windows_installs;
#[cfg(windows)]
pub mod windows_job;
#[cfg(windows)]
pub mod windows_process;

pub use goat2_contracts::{RESERVED_MCP_SERVER_NAME, is_reserved_mcp_server_name};
pub use process::{DEFAULT_STDERR_TAIL_BYTES, GroupGuard, StderrTail, append_char_tail};
pub use time::{
    normalize_rfc3339, now_ms, now_rfc3339, parse_rfc3339_ms, rfc3339_after, rfc3339_ms,
};
pub use tool_redaction::{REDACTED_CREDENTIAL, REDACTED_HOME, ToolRedaction};

use async_trait::async_trait;
use std::collections::BTreeMap;
use std::path::PathBuf;

use goat2_contracts::{
    ChatAttachment, EngineConfig, EngineItemLocator, EngineRef, EngineTurnRef, InputId, ItemId,
    ProviderAuthMethod, ProviderAuthState, ProviderCapabilities, ProviderInstallState,
    ProviderInstanceId, ProviderProbeResult, ProviderSetup, ProviderUsageSnapshot, RequestKind,
    RunId, ThreadId, TurnItem, TurnItemStatus,
};
use tokio::sync::mpsc;

/// A provider command starts at byte zero and ends at the composer's ASCII whitespace boundary.
/// The returned suffix contains its optional arguments, without leading or trailing whitespace.
pub fn codex_compact_arguments(text: &str) -> Option<&str> {
    let command = text.get(..8)?;
    if !command.eq_ignore_ascii_case("/compact") {
        return None;
    }
    let rest = &text[8..];
    if !rest.is_empty() && !rest.starts_with([' ', '\n', '\t', '\r']) {
        return None;
    }
    Some(rest.trim_matches([' ', '\n', '\t', '\r']))
}

/// An attachment-free Codex goal command (GOAT 1 goalCommand.ts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodexGoalCommand<'a> {
    Show,
    Clear,
    Pause,
    Resume,
    Set(&'a str),
}

pub fn codex_goal_command(text: &str) -> Option<CodexGoalCommand<'_>> {
    let text = text.trim();
    let rest = text.strip_prefix("/goal")?;
    if !rest.is_empty() && !rest.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    let arg = rest.trim();
    Some(match arg.to_lowercase().as_str() {
        "" | "edit" => CodexGoalCommand::Show,
        "clear" => CodexGoalCommand::Clear,
        "pause" => CodexGoalCommand::Pause,
        "resume" => CodexGoalCommand::Resume,
        _ => CodexGoalCommand::Set(arg),
    })
}

#[cfg(test)]
mod compact_command_tests {
    use super::{CodexGoalCommand, codex_compact_arguments, codex_goal_command};

    #[test]
    fn compact_requires_a_position_zero_token_and_preserves_arguments() {
        assert_eq!(codex_compact_arguments("/compact"), Some(""));
        assert_eq!(codex_compact_arguments("/COMPACT  notes"), Some("notes"));
        assert_eq!(codex_compact_arguments("  /compact"), None);
        assert_eq!(codex_compact_arguments("please /compact"), None);
        assert_eq!(codex_compact_arguments("/compacted"), None);
        assert_eq!(codex_compact_arguments("/compact/file"), None);
    }

    #[test]
    fn goal_commands_follow_v1_argument_rules() {
        assert_eq!(codex_goal_command(" /goal "), Some(CodexGoalCommand::Show));
        assert_eq!(
            codex_goal_command("/goal EDIT"),
            Some(CodexGoalCommand::Show)
        );
        assert_eq!(
            codex_goal_command("/goal CLEAR"),
            Some(CodexGoalCommand::Clear)
        );
        assert_eq!(
            codex_goal_command("/goal PaUsE"),
            Some(CodexGoalCommand::Pause)
        );
        assert_eq!(
            codex_goal_command("/goal resume"),
            Some(CodexGoalCommand::Resume)
        );
        assert_eq!(
            codex_goal_command("/goal  A\nB  "),
            Some(CodexGoalCommand::Set("A\nB"))
        );
        assert_eq!(
            codex_goal_command("/goal clear now"),
            Some(CodexGoalCommand::Set("clear now"))
        );
        assert_eq!(codex_goal_command("/GOAL"), None);
        assert_eq!(codex_goal_command("/goals"), None);
        assert_eq!(codex_goal_command("before /goal"), None);
    }
}

/// Where the engine reaches the GOAT MCP server for this thread and process generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpEndpoint {
    /// `http://127.0.0.1:<port>/mcp`
    pub url: String,
    /// Bearer token bound to (thread, process generation, host generation).
    pub bearer_token: String,
}

/// Transport configuration for a resolved external MCP server injected into an engine session.
///
/// `Debug` prints `env` / `headers` keys only with `"<redacted>"` values so secret material is
/// never written to logs or panic output.
#[derive(Clone, PartialEq, Eq)]
pub enum ExternalMcpTransport {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        headers: BTreeMap<String, String>,
    },
}

/// Minimum trimmed length for an external MCP `env`/`headers` value to be fed into driver
/// output/tool redactors, preventing short strings (`"1"`, `"true"`, `"/"`) from poisoning output.
const MIN_REDACTABLE_SECRET_LEN: usize = 8;

/// Delegates to the single shared `secretName` pattern in `packages/secret-redaction/rules.json`.
fn is_secret_env_key(key: &str) -> bool {
    goat2_secret_redaction::is_secret_name(key)
}

impl ExternalMcpTransport {
    /// Yields every non-empty secret value (`env` or `headers`) carried by this transport, so
    /// engine drivers can feed them into output/tool redaction.
    pub fn secret_values(&self) -> impl Iterator<Item = &str> {
        let map = match self {
            Self::Stdio { env, .. } => env,
            Self::Http { headers, .. } => headers,
        };
        map.values().map(String::as_str).filter(|v| !v.is_empty())
    }

    /// Yields non-poisoning secret values suitable for driver output/tool redactors.
    ///
    /// Requires `value.trim().len() >= 8` and either an `Http` header or a secret-like `Stdio`
    /// env key (so benign env vars such as `DEBUG=1` or `NODE_ENV=production` never over-redact
    /// driver output while real tokens, API keys, and HTTP headers are scrubbed).
    pub fn redactable_secret_values(&self) -> impl Iterator<Item = &str> {
        let (map, is_http) = match self {
            Self::Stdio { env, .. } => (env, false),
            Self::Http { headers, .. } => (headers, true),
        };
        map.iter().filter_map(move |(key, value)| {
            if value.trim().len() < MIN_REDACTABLE_SECRET_LEN {
                return None;
            }
            if is_http || is_secret_env_key(key) {
                Some(value.as_str())
            } else {
                None
            }
        })
    }
}

impl std::fmt::Debug for ExternalMcpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stdio { command, args, env } => {
                let redacted_env: BTreeMap<&str, &str> =
                    env.keys().map(|k| (k.as_str(), "<redacted>")).collect();
                f.debug_struct("Stdio")
                    .field("command", command)
                    .field("args", args)
                    .field("env", &redacted_env)
                    .finish()
            }
            Self::Http { url, headers } => {
                let redacted_headers: BTreeMap<&str, &str> =
                    headers.keys().map(|k| (k.as_str(), "<redacted>")).collect();
                f.debug_struct("Http")
                    .field("url", url)
                    .field("headers", &redacted_headers)
                    .finish()
            }
        }
    }
}

/// One user-configured external MCP server resolved by the host for an engine session.
///
/// `Debug` prints `env` / `headers` keys only with `"<redacted>"` values.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedExternalMcpServer {
    pub name: String,
    pub provider_name: String,
    pub transport: ExternalMcpTransport,
}

impl ResolvedExternalMcpServer {
    /// Yields every non-empty secret value (`env` or `headers`) carried by this server, so engine
    /// drivers can feed them into output/tool redaction.
    pub fn secret_values(&self) -> impl Iterator<Item = &str> {
        self.transport.secret_values()
    }

    /// Yields non-poisoning secret values suitable for driver output/tool redactors (delegates to
    /// [ExternalMcpTransport::redactable_secret_values]).
    pub fn redactable_secret_values(&self) -> impl Iterator<Item = &str> {
        self.transport.redactable_secret_values()
    }

    /// True when this external server's provider name collides with the reserved built-in `"goat"`
    /// MCP server name (ASCII case-insensitive).
    pub fn is_reserved_goat_name(&self) -> bool {
        is_reserved_mcp_server_name(&self.provider_name)
    }
}

impl std::fmt::Debug for ResolvedExternalMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedExternalMcpServer")
            .field("name", &self.name)
            .field("provider_name", &self.provider_name)
            .field("transport", &self.transport)
            .finish()
    }
}

/// Everything a driver needs to start or resume one thread's engine process.
#[derive(Debug, Clone)]
pub struct SessionSpec {
    /// Provider settings epoch captured before resolving the session's launch settings.
    pub provider_catalog_epoch: u64,
    pub thread_id: ThreadId,
    pub engine: EngineConfig,
    /// Last seen engine session pointer; resume it when present.
    pub resume: Option<EngineRef>,
    pub mcp: McpEndpoint,
    /// Host generation (bumped on every host start).
    pub host_generation: u64,
    /// Process generation for this thread (bumped on every engine start or resume).
    pub process_generation: u64,
    /// Text GOAT adds to the engine's own instructions (bot brief, GOAT rules). None = nothing.
    pub instructions: Option<Instructions>,
    /// The provider instance this session runs as: its launch settings and its private home.
    /// None = the driver's defaults (its CLI on PATH, the shared home).
    pub instance: Option<ProviderTarget>,
    /// User-configured external MCP servers resolved by the host for this driver/session.
    pub external_mcp_servers: Vec<ResolvedExternalMcpServer>,
    /// The most engine-native subagents this thread may run at once (GOAT v1 goatclaw `maxLanes`,
    /// `McpProviderSessionConfig.nativeSubagentLimit`, packages/provider-core/src/server/
    /// mcpSession.ts:65 @ 916b5ccc1b2). `Some(0)` turns them off; `None` leaves the engine's own
    /// default (v1: goatclaw disabled). A driver whose engine has no such switch ignores it.
    pub native_subagent_limit: Option<u32>,
    /// Host-resolved skill directories, active built-in skills, and allowlisted non-secret
    /// runtime env flags (`GOAT_SCREEN_CODE_SKILL`, `GOAT_BROWSER_TOOLS`, `GOAT_CUA_*`,
    /// `GOAT_CODE_MODE_*`).
    pub skills: SessionSkills,
}

/// Allowlisted non-secret environment variable keys that [SessionSkills::runtime_env] may
/// propagate into engine child processes. Any key outside this list is dropped by
/// [SessionSkills::safe_env] so host secrets or unrelated host environment variables can never
/// leak through the skills channel.
pub const ALLOWED_SKILL_ENV_KEYS: &[&str] = &[
    "GOAT_SCREEN_CODE_SKILL",
    "GOAT_SCREEN_CODE_SKILL_PATH",
    "GOAT_BROWSER_TOOLS",
    "GOAT_BROWSER_SKILL_PATH",
    "GOAT_CUA_ENABLED",
    "GOAT_CUA_SKILL_PATH",
    "GOAT_CODE_MODE_SKILL",
    "GOAT_CODE_MODE_SKILL_PATH",
    "GOAT_ARTIFACTS_SKILL_PATH",
];

/// Returns `true` when `key` is a safe, non-secret GOAT skill/capability env var allowed in
/// [SessionSkills::runtime_env].
pub fn is_allowed_skill_env_key(key: &str) -> bool {
    ALLOWED_SKILL_ENV_KEYS.contains(&key)
}

/// Host-resolved skills configuration and allowlisted runtime capability env vars for one
/// engine session.
///
/// `Debug` prints `runtime_env` keys only (values redacted) as defense in depth.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SessionSkills {
    /// Additional readable skill root directories resolved by the host (e.g. built-in skills dir,
    /// host global skills dir, user/workspace skill roots).
    pub skill_dirs: Vec<PathBuf>,
    /// Active built-in skill names for this session (e.g. `"screen-code"`, `"browser"`,
    /// `"computer-use"`, `"code-mode"`).
    pub built_in_skills: Vec<String>,
    /// Materialized built-in `screen-code/SKILL.md` path when active.
    pub screen_code_skill_path: Option<PathBuf>,
    /// Materialized built-in `browser/SKILL.md` path when active.
    pub browser_skill_path: Option<PathBuf>,
    /// Materialized built-in `computer-use/SKILL.md` path when active.
    pub computer_use_skill_path: Option<PathBuf>,
    /// Materialized built-in `phone-use/SKILL.md` path when active (`screen.phone()` guidance).
    pub phone_use_skill_path: Option<PathBuf>,
    /// Materialized built-in `code-mode/SKILL.md` path when active.
    pub code_mode_skill_path: Option<PathBuf>,
    /// Materialized built-in `artifacts/SKILL.md` path when active (GOAT Artifacts P1-B).
    pub artifacts_skill_path: Option<PathBuf>,
    /// Safe allowlisted runtime env vars (`GOAT_SCREEN_CODE_SKILL`, `GOAT_BROWSER_TOOLS`,
    /// `GOAT_CUA_*`, `GOAT_CODE_MODE_*`). Always read through [SessionSkills::safe_env].
    pub runtime_env: BTreeMap<String, String>,
}

impl SessionSkills {
    /// Returns only entries whose keys are in [ALLOWED_SKILL_ENV_KEYS] and whose values contain
    /// no NUL byte. Never passes host credentials or arbitrary environment variables.
    pub fn safe_env(&self) -> Vec<(String, String)> {
        self.runtime_env
            .iter()
            .filter(|(k, v)| is_allowed_skill_env_key(k) && !v.contains('\0'))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Inserts an env var only if `key` is in [ALLOWED_SKILL_ENV_KEYS] and `value` has no NUL.
    pub fn set_safe_env(&mut self, key: impl Into<String>, value: impl Into<String>) -> bool {
        let key = key.into();
        let value = value.into();
        if is_allowed_skill_env_key(&key) && !value.contains('\0') {
            self.runtime_env.insert(key, value);
            true
        } else {
            false
        }
    }
}

impl std::fmt::Debug for SessionSkills {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: BTreeMap<&str, &str> = self
            .runtime_env
            .keys()
            .map(|k| (k.as_str(), "<redacted>"))
            .collect();
        f.debug_struct("SessionSkills")
            .field("skill_dirs", &self.skill_dirs)
            .field("built_in_skills", &self.built_in_skills)
            .field("screen_code_skill_path", &self.screen_code_skill_path)
            .field("browser_skill_path", &self.browser_skill_path)
            .field("computer_use_skill_path", &self.computer_use_skill_path)
            .field("phone_use_skill_path", &self.phone_use_skill_path)
            .field("code_mode_skill_path", &self.code_mode_skill_path)
            .field("artifacts_skill_path", &self.artifacts_skill_path)
            .field("runtime_env", &env)
            .finish()
    }
}

/// Arguments for a native fork within the selected provider instance/account.
#[derive(Debug, Clone)]
pub struct NativeForkSpec {
    pub request_id: String,
    pub source: EngineRef,
    pub source_turn: Option<EngineTurnRef>,
    pub target_thread_id: ThreadId,
    /// Carries the target cwd and model.
    pub target_engine: EngineConfig,
    pub target_instance: ProviderTarget,
}

impl SessionSpec {
    /// A first start of `thread_id`'s engine with nothing optional set: provider settings epoch
    /// 0, no resume pointer, host and process generation 1, no added instructions, the
    /// driver's default instance, no external MCP servers, the engine's own native subagent
    /// default and no skills. Tests and drivers build on it with the `with_*` setters (or struct
    /// update syntax), so a new optional field changes this one place. The host's own session
    /// start writes every field out, so it has to decide each new one.
    pub fn new(thread_id: ThreadId, engine: EngineConfig, mcp: McpEndpoint) -> Self {
        Self {
            provider_catalog_epoch: 0,
            thread_id,
            engine,
            resume: None,
            mcp,
            host_generation: 1,
            process_generation: 1,
            instructions: None,
            instance: None,
            external_mcp_servers: Vec::new(),
            native_subagent_limit: None,
            skills: SessionSkills::default(),
        }
    }

    /// Resume this engine session pointer instead of starting fresh.
    pub fn with_resume(mut self, resume: Option<EngineRef>) -> Self {
        self.resume = resume;
        self
    }

    /// Set the host and process generations.
    pub fn with_generations(mut self, host_generation: u64, process_generation: u64) -> Self {
        self.host_generation = host_generation;
        self.process_generation = process_generation;
        self
    }

    /// Set the instructions GOAT adds to the engine's own.
    pub fn with_instructions(mut self, instructions: Option<Instructions>) -> Self {
        self.instructions = instructions;
        self
    }

    /// Run as this provider instance.
    pub fn with_instance(mut self, instance: Option<ProviderTarget>) -> Self {
        self.instance = instance;
        self
    }

    /// Set the user's external MCP servers for this session.
    pub fn with_external_mcp_servers(mut self, servers: Vec<ResolvedExternalMcpServer>) -> Self {
        self.external_mcp_servers = servers;
        self
    }

    /// Set the most engine-native subagents this thread may run at once.
    pub fn with_native_subagent_limit(mut self, limit: Option<u32>) -> Self {
        self.native_subagent_limit = limit;
        self
    }

    /// Set the session's skill directories and runtime flags.
    pub fn with_skills(mut self, skills: SessionSkills) -> Self {
        self.skills = skills;
        self
    }

    /// How to launch the engine binary. None = the driver's default (its CLI on PATH).
    pub fn launch(&self) -> Option<&LaunchSpec> {
        self.instance.as_ref()?.launch.as_ref()
    }
}

/// Instructions GOAT injects. Each driver maps them to its engine's mechanism (Claude
/// `--append-system-prompt`, ACP `session/new` `systemPrompt {mode: append}`, Codex
/// developer instructions).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Instructions {
    /// Appended to the engine's system prompt.
    pub append_system_prompt: Option<String>,
    /// Put before the first user message of a new session, for engines without a system slot.
    pub first_message_preamble: Option<String>,
}

/// Executable, arguments and environment for one engine process (v1 provider settings
/// `binaryPath`, `launchArgs`, instance env; ACP registry commands per runtime mode).
/// `Debug` prints environment keys only: an instance env can hold API keys.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LaunchSpec {
    /// None = the driver's default binary name, looked up on PATH.
    pub binary: Option<PathBuf>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl std::fmt::Debug for LaunchSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env: BTreeMap<&str, &str> = self
            .env
            .keys()
            .map(|k| (k.as_str(), "<redacted>"))
            .collect();
        f.debug_struct("LaunchSpec")
            .field("binary", &self.binary)
            .field("args", &self.args)
            .field("env", &env)
            .finish()
    }
}

/// An interactive resume command and its effective environment. Keep `args` and `env` out of
/// logs, the terminal core and wire replies: a launch argument (`--settings` JSON, a `-c` override,
/// an inline MCP config) or the environment may contain provider credentials.
pub struct TerminalLaunch {
    pub program: PathBuf,
    pub args: Vec<std::ffi::OsString>,
    pub env: BTreeMap<std::ffi::OsString, std::ffi::OsString>,
    /// What a terminal listing shows after the program: the resume subcommand or flag and the
    /// session id, never other arguments.
    pub display_args: Vec<String>,
}

/// One input handed to the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineInputKind {
    Prompt,
    Compact { instructions: String },
}

/// Classify the unaugmented input before attachments, context, and host instructions are rendered.
pub fn classify_input(
    driver: &goat2_contracts::EngineDriver,
    text: &str,
    structured: bool,
) -> EngineInputKind {
    if structured {
        return EngineInputKind::Prompt;
    }
    let args = match driver {
        goat2_contracts::EngineDriver::Codex => codex_compact_arguments(text),
        goat2_contracts::EngineDriver::Pi | goat2_contracts::EngineDriver::Omo => {
            let rest = text.trim().strip_prefix("/compact");
            rest.filter(|s| s.is_empty() || s.starts_with(char::is_whitespace))
                .map(str::trim)
        }
        _ => None,
    };
    match args {
        Some(instructions) => EngineInputKind::Compact {
            instructions: instructions.to_owned(),
        },
        None => EngineInputKind::Prompt,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineInput {
    pub kind: EngineInputKind,
    pub input_id: InputId,
    pub text: String,
    /// Original trusted user/agent-authored text, captured before host-generated context,
    /// handoff and skill injection. `None` means no text is authorized for skill dispatch;
    /// it must not be inferred from `text`. This is in-process metadata, never a wire field.
    pub authored_text: Option<String>,
    /// Byte range in `text` belonging to `authored_text`, established during composition.
    /// Consumers must validate UTF-8 boundaries and exact equality before using it.
    pub authored_range: Option<std::ops::Range<usize>>,
    /// Host-composed range of the queued input, including untrusted inputs; never grants trust.
    pub source_range: Option<std::ops::Range<usize>>,
    /// Opaque, per-delivery provider inventory; never serialized or logged.
    pub native_skills: Option<std::sync::Arc<NativeSkillSnapshot>>,
    pub attachments: Vec<ChatAttachment>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct NativeSkillSnapshot(pub Vec<NativeSkill>);
#[derive(Clone, PartialEq, Eq)]
pub struct NativeSkill {
    pub name: String,
    pub path: std::path::PathBuf,
    pub user_invocation_only: bool,
}

/// Exact v1 composer skill tokens: a currency sign, invocable name, then whitespace or EOF.
pub fn native_skill_mentions(text: &str) -> Vec<(std::ops::Range<usize>, &str)> {
    use unicode_general_category::{GeneralCategory, get_general_category};
    let mut out = Vec::new();
    let mut offset = 0;
    for part in text.split_inclusive(char::is_whitespace) {
        let word = part.trim_end_matches(char::is_whitespace);
        if let Some(sigil) = word.chars().next()
            && get_general_category(sigil) == GeneralCategory::CurrencySymbol
        {
            let name = &word[sigil.len_utf8()..];
            if name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
                && name.chars().any(|c| c.is_ascii_alphabetic())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-'))
            {
                out.push((offset..offset + word.len(), name));
            }
        }
        offset += part.len();
    }
    out
}

#[cfg(test)]
mod native_skill_grammar_tests {
    #[test]
    fn v1_currency_and_punctuation_boundaries() {
        let names: Vec<_> =
            super::native_skill_mentions("$review. €review $review $100 foo$review")
                .into_iter()
                .map(|(_, name)| name)
                .collect();
        assert_eq!(names, ["review", "review"]);
    }
}
impl std::fmt::Debug for NativeSkillSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeSkillSnapshot")
            .field("count", &self.0.len())
            .finish()
    }
}

impl EngineInput {
    /// Prepend host context without changing the authenticated authored span.
    pub fn prepend_context(&mut self, prefix: &str) {
        if let Some(range) = &mut self.authored_range {
            range.start += prefix.len();
            range.end += prefix.len();
        }
        if let Some(range) = &mut self.source_range {
            range.start += prefix.len();
            range.end += prefix.len();
        }
        self.text.insert_str(0, prefix);
    }

    /// Return the authored span only if it still matches the captured original exactly.
    pub fn verified_authored_range(&self) -> Result<Option<std::ops::Range<usize>>, &'static str> {
        match (&self.authored_text, &self.authored_range) {
            (None, None) => Ok(None),
            (Some(text), Some(range)) if self.text.get(range.clone()) == Some(text.as_str()) => {
                Ok(Some(range.clone()))
            }
            _ => Err("Authored input boundary is invalid"),
        }
    }
}

/// Per-turn engine settings, read from the card when the run starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSettings {
    /// v1 `ModelSelection` (instance, model, options).
    pub model_selection: goat2_contracts::ModelSelection,
    pub runtime_mode: goat2_contracts::RuntimeMode,
    /// Effective interaction mode resolved from the current card at turn start.
    pub interaction_mode: goat2_contracts::ProviderInteractionMode,
    /// The run this turn starts: the host fills it on every `start_turn`. None where no run
    /// exists (settings applied at session start, `set_config`). A driver that reports turn
    /// starts ([EngineSession::reports_turn_started]) echoes it in [EngineEvent::TurnStarted], so
    /// the host never has to guess which start a running turn belongs to. Other drivers ignore it.
    pub run_id: Option<RunId>,
}

impl TurnSettings {
    /// Settings for `model_selection` in `runtime_mode`, with the default interaction mode and
    /// no run. The host's turn start writes every field out; this is for tests and drivers.
    pub fn new(
        model_selection: goat2_contracts::ModelSelection,
        runtime_mode: goat2_contracts::RuntimeMode,
    ) -> Self {
        Self {
            model_selection,
            runtime_mode,
            interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
            run_id: None,
        }
    }

    /// Set the interaction mode.
    pub fn with_interaction_mode(
        mut self,
        interaction_mode: goat2_contracts::ProviderInteractionMode,
    ) -> Self {
        self.interaction_mode = interaction_mode;
        self
    }

    /// Set the run this turn starts.
    pub fn with_run_id(mut self, run_id: Option<RunId>) -> Self {
        self.run_id = run_id;
        self
    }
}

/// Answer to a turn start.
#[cfg(test)]
mod constructor_default_tests {
    use super::*;
    use goat2_contracts::{
        ModelSelection, ProviderInstanceId, ProviderInteractionMode, RuntimeMode,
    };

    fn model() -> ModelSelection {
        ModelSelection {
            instance_id: ProviderInstanceId::from("fake"),
            model: "fake-model".into(),
            options: None,
        }
    }

    /// Tests across the engine crates build on these defaults: a change here changes what they
    /// start, so it must be deliberate.
    #[test]
    fn session_spec_and_turn_settings_defaults() {
        let engine = EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("fake"),
            model_selection: model(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        };
        let mcp = McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "token".into(),
        };
        let spec = SessionSpec::new(ThreadId::from("t"), engine.clone(), mcp.clone());
        assert_eq!(spec.thread_id, ThreadId::from("t"));
        assert_eq!(spec.engine, engine);
        assert_eq!(spec.mcp, mcp);
        assert_eq!(spec.provider_catalog_epoch, 0);
        assert_eq!(spec.resume, None);
        assert_eq!((spec.host_generation, spec.process_generation), (1, 1));
        assert_eq!(spec.instructions, None);
        assert!(spec.instance.is_none());
        assert!(spec.external_mcp_servers.is_empty());
        assert_eq!(spec.native_subagent_limit, None);
        assert!(spec.skills == SessionSkills::default());

        let spec = spec
            .with_generations(3, 7)
            .with_native_subagent_limit(Some(0));
        assert_eq!((spec.host_generation, spec.process_generation), (3, 7));
        assert_eq!(spec.native_subagent_limit, Some(0));

        let settings = TurnSettings::new(model(), RuntimeMode::ApprovalRequired);
        assert_eq!(
            settings,
            TurnSettings {
                model_selection: model(),
                runtime_mode: RuntimeMode::ApprovalRequired,
                interaction_mode: ProviderInteractionMode::Default,
                run_id: None,
            }
        );
        let run = RunId::from("run-1");
        let settings = settings
            .with_interaction_mode(ProviderInteractionMode::Plan)
            .with_run_id(Some(run.clone()));
        assert_eq!(settings.interaction_mode, ProviderInteractionMode::Plan);
        assert_eq!(settings.run_id, Some(run));
    }
}

/// Answer to a turn start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnStartResult {
    /// The engine accepted the turn (Codex `turn/start` response).
    Accepted { turn_id: String },
    /// Refused before anything ran, such as a start onto a native turn GOAT never owned
    /// (v1 `CodexTurnStartGuard.ts:113-172`). Fails closed: nothing is re-sent.
    RefusedUnowned { reason: String },
    /// Refused before anything ran for another stated reason.
    Declined { reason: String },
    /// No answer; the turn may or may not have reached the engine.
    Unknown { reason: String },
}

/// Answer to a steer into the running turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerResult {
    Accepted,
    /// The engine declined after admission; the host re-queues the input as a followup with
    /// the same inputId (v1 `EffectWorker.ts:310-360`).
    Declined {
        reason: String,
    },
    /// The running turn is not one GOAT owns; fails closed.
    RefusedUnowned {
        reason: String,
    },
    Unknown {
        reason: String,
    },
}

/// How an accepted steer settled (v1 `steer.updated` status `completed | cancelled`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerStatus {
    /// The engine read the steer into the turn.
    Completed,
    /// Accepted earlier but never ran: cancelled, discarded or refused by the engine, or left
    /// unread when the turn ended.
    Cancelled { reason: String },
}

/// How a turn ended, as the engine reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Done,
    Failed { reason: String },
    Interrupted,
}

/// Decision for an engine request (approval or question).
#[derive(Debug, Clone, PartialEq)]
pub struct RequestAnswer {
    pub outcome: goat2_contracts::RequestOutcome,
    pub text: Option<String>,
    pub answers: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Events from a running engine process, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// ACP's complete replacement of a live provider command and skill inventory.
    ProviderCatalog {
        instance_id: ProviderInstanceId,
        session_id: String,
        config_epoch: u64,
        slash_commands: Vec<goat2_contracts::ServerProviderSlashCommand>,
        skills: Vec<goat2_contracts::ServerProviderSkill>,
    },
    /// The provider's session-level goal changed, independently of any turn. None clears it.
    GoalUpdated {
        goal: Option<goat2_contracts::ProviderGoal>,
    },
    /// Assistant text shorthand for ContentDelta with AssistantText. Never stored.
    TextDelta {
        turn_id: String,
        item_id: ItemId,
        text: String,
    },
    /// Streaming text for an unfinished item of the given kind. Never stored.
    /// Reasoning deltas use the reasoning item id, followed by ItemCompleted with that id.
    ContentDelta {
        turn_id: String,
        item_id: ItemId,
        stream_kind: goat2_contracts::ContentStreamKind,
        text: String,
    },
    /// A tool item started and is still running (status `running`, body without output): Codex
    /// `item/started`, Claude `tool_use`, ACP `tool_call` pending. Never stored. Contract for the
    /// forwarding host (P3-R builds it; lane B emits this from Codex `item/started`; until then the host
    /// drops it): show it live as `HostFrame::ItemStarted` until [EngineEvent::ItemCompleted] with the same
    /// item id supersedes it. Output streams as [EngineEvent::ContentDelta] (`command_output`).
    ItemStarted {
        turn_id: String,
        item: Box<TurnItem>,
    },
    /// A finished item.
    ItemCompleted {
        turn_id: String,
        item: Box<TurnItem>,
        locator: Option<EngineItemLocator>,
    },
    /// The engine needs a person (approval, question, sign-in). `key` is the driver's own
    /// handle used to answer it. It belongs to the running turn named by `turn_id`: the host
    /// declines (`answer_request(key, Decline)`) one that names another turn or arrives while
    /// no turn runs. Work outside a turn uses [EngineEvent::SessionRequestOpened].
    RequestOpened {
        turn_id: String,
        key: String,
        item_id: Option<ItemId>,
        kind: RequestKind,
        summary: String,
        /// The waiting TurnItem v1 emits for this request (`approval_request` with requestKind,
        /// prompt, reason, options; `user_input_request` with questions), so the UI can render
        /// the choices (v1 `CodexAdapterV2.ts:3576-3777`). The host records it in the timeline.
        item: Option<Box<TurnItem>>,
    },
    /// The engine resolved or withdrew a request by itself.
    RequestClosed { key: String },
    /// A request the engine raised outside any GOAT-started turn: a background subagent's
    /// approval (Muse, v1 `provider-muse adapter.ts:1053-1069`, `subagentOrigin`) or an extension
    /// dialog (Pi, v1 `provider-pi adapter.ts:1693-1700` session-scoped `extension_ui_request`, handled at `:1991-1993`). It is explicit, so a late in-turn
    /// `RequestOpened` with a stale `turn_id` never becomes one by accident.
    ///
    /// The host files it on the thread with no run (`run_id` None). It counts in
    /// `card.openAsks` and reaches the inbox like any open request, so the person sees it. It
    /// lives until the person answers it (`answer_request(key, ..)`), the engine closes it
    /// (`RequestClosed`), or the session ends. Keys follow the sign-in rules: one request per
    /// key, each key answered at most once per session. Sent by Muse and Pi; OpenCode only for
    /// its background turns; never by Codex, Claude or Cursor.
    /// The host files the waiting `item` inline in `request.opened.item` (there is no run for
    /// an `item.completed`); a card past the store's line limit is left out and the summary
    /// alone is filed. An open runless request keeps its session from the idle stop. A key the
    /// host has settled is ignored when repeated; a request the host could not record is
    /// declined at once.
    SessionRequestOpened {
        key: String,
        item_id: Option<ItemId>,
        kind: RequestKind,
        summary: String,
        item: Option<Box<TurnItem>>,
    },
    /// The engine finished background work and holds a turn of its own that it wants to run
    /// (v1 wake offers: `provider-muse adapter.ts:1308-1334`, `wakeOffers.ts:9-35`,
    /// `provider-core ProviderContinuationRequests.ts:15-59`). The host records it like a child
    /// wake: `input.accepted { from: system, text, clientRequestId: "continuation:<key>" }`,
    /// shown in the timeline as a quiet system line, not as a person's message. It runs through
    /// the normal queue when the thread is free, started with [EngineSession::start_continuation].
    /// A later `ContinuationRequested` for the thread replaces a pending one (the earlier input
    /// is cancelled while still queued). That is GOAT 2's rule: v1's queue keeps distinct offers
    /// and replaces only one with the same key. Sent by Muse and Pi; OpenCode
    /// only for its background turns. A continuation still queued when its session ends (or the
    /// host restarts) is dropped, never sent as a fresh prompt.
    ContinuationRequested { key: String, text: String },
    /// The engine withdrew a pending continuation it no longer holds: the host cancels its input
    /// while still queued; once its run has started this is ignored. A GOAT 2 event: v1 Muse
    /// drops a held wake when it is consumed, fails or its session closes, and v1 OpenCode keeps
    /// a wake it already offered (`backgroundTurns.ts:215-221`); here a driver says so explicitly.
    ContinuationWithdrawn { key: String },
    /// The engine needs the person to sign in (Antigravity authorization URL, ACP authenticate,
    /// Claude "not logged in"). The host records it as `request.opened` kind `signin` on the run
    /// named by `turn_id` when there is one.
    AuthRequired {
        /// Engine handle answered through `answer_request` with Accept or Decline when the
        /// person resolves sign-in (v1 ACP URL elicitation: provider-acp/src/server/adapter.ts:5329-5362).
        /// Unique per engine request within a session: the host answers each key at most once,
        /// gives a key at most one sign-in request, and ignores later events naming a key it
        /// already answered.
        key: Option<String>,
        turn_id: Option<String>,
        url: Option<String>,
        message: String,
    },
    /// The engine hit a provider usage limit (Codex `usageLimitExceeded` only: a Codex rate limit
    /// is a provider retry; Claude `rate_limit_event` rejected / `rate_limit` / HTTP 429,
    /// Pi/helper `usage_limit`). The host opens a thread-level `RequestKind::UsageLimit` request
    /// (`runId` null, `expiresAt` = normalized `reset_at` when known, else the host's next look)
    /// and withdraws it (`RequestOutcome::Withdrawn`) when the limit clears.
    UsageLimited {
        turn_id: Option<String>,
        message: String,
        reset_at: Option<String>,
    },
    /// Cumulative and last-turn usage reported by the engine. Cost is present only when
    /// reported by the engine; the host never estimates it.
    TokenUsage {
        turn_id: Option<String>,
        usage: goat2_contracts::ThreadTokenUsageSnapshot,
    },
    /// The provider account's rate limits (Codex account/rateLimits/read at open, then
    /// account/rateLimits/updated, merged like v1 mergeCodexRateLimits). Session-level: taken
    /// whether or not a turn runs, never tied to one. The host keeps the latest per provider
    /// instance and account in memory only (never stored) and shows it with the providers list
    /// without the account id. Drivers that have no rate limits never send it.
    ProviderUsage {
        usage: goat2_contracts::ProviderUsageSnapshot,
    },
    /// [Self::ProviderUsage] from a session whose model requests do not go to the provider's own
    /// service (Codex routed through OpenCodex or a gateway), so the account's limits do not gate
    /// it: `usage` is what to show for the instance instead (unavailable, naming the route). The
    /// host shows it over any account limits another session reports while this session lives,
    /// and drops it when the session ends. Never stored.
    ProviderUsageRouted {
        usage: goat2_contracts::ProviderUsageSnapshot,
    },
    /// Progress of an engine-native subagent (Claude `task_*`, ACP `subagent_update`). Not stored;
    /// the finished subagent arrives as `ItemCompleted` with `TurnItemBody::Subagent`.
    SubagentUpdate {
        turn_id: Option<String>,
        subagent_id: String,
        /// v1 subagent status values.
        status: TurnItemStatus,
        title: Option<String>,
        progress: Option<String>,
    },
    /// A steer the driver already answered `Accepted` settled later (v1 provider event
    /// `steer.updated`, `ProviderAdapter.ts:149-157`; Claude `command_lifecycle`, Pi). An
    /// accepted steer is v1 `pending` until the engine reads it. Not stored as such; the host
    /// decides what a cancelled steer means for its inputs.
    ///
    /// Contract: every driver that can accept a steer (`SteerResult::Accepted`: Claude, Pi,
    /// OpenCode, Codex, ACP `steers_with_prompt`) reports `SteerUpdated` `Completed` when the
    /// engine actually consumes the steer, or `Cancelled` for any steer left unread before that
    /// turn's `TurnFinished`. The host reads events in order, so a completion or cancel lands
    /// while its run is still active; one after `TurnFinished` is ignored. An accepted steer with
    /// no `SteerUpdated` by `TurnFinished` is never silently marked read — the host holds it
    /// behind a grouped resend request so it is not lost across restarts.
    SteerUpdated {
        turn_id: String,
        input_ids: Vec<InputId>,
        status: SteerStatus,
    },
    /// The turn GOAT started for `run_id` is running in the engine. Sent once per such turn by a
    /// driver whose [EngineSession::reports_turn_started] is true, for a `start_turn` that
    /// carried a `run_id`, as soon as the driver knows the turn is GOAT's and running. It comes
    /// before that turn's first item, request (also one the driver answers itself), delta or
    /// subagent update. It can arrive before `start_turn` returns. A turn that ends without
    /// having run (stopped first, or failed before it started) can get its `TurnFinished` with
    /// no `TurnStarted`. Never sent for a turn the driver did not start for GOAT (a turn it
    /// waited on before starting, a native or foreign turn) or for a turn GOAT is stopping (also
    /// one stopped before the engine answered its start).
    ///
    /// The agent's GOAT calls travel to the host on their own connection, so one can reach the
    /// host just before this event. A host that binds calls to the run named here holds a call
    /// that arrives while a start is in flight: an `Accepted` answer alone is no permission to
    /// bind (keep holding, bounded, until this event or the turn's `TurnFinished`); a
    /// `Declined`, `RefusedUnowned` or `Unknown` answer means refuse.
    TurnStarted { run_id: RunId, turn: EngineTurnRef },
    /// The engine is retrying its provider for the running turn after `failure` (Codex `error`
    /// with `willRetry`, v1 `CodexAdapterV2.ts:4121`; Claude `system/api_retry`, v1
    /// `ClaudeAdapterV2.ts:7119` @ 916b5ccc1b2). Sent for each attempt; the turn keeps running.
    /// The engine's next model output (text, reasoning, an item) means it recovered; a failed
    /// turn ends with `TurnFinished` as usual. The host shows the wait and stops the turn when its
    /// own per-cause budget runs out. `failure.message` is redacted like any engine text.
    ProviderRetry {
        turn_id: String,
        failure: goat2_contracts::ProviderFailure,
        retry: goat2_contracts::ProviderRetry,
    },
    /// The running turn waits on a tool call that is not an item of its own (Codex `sleep`,
    /// which ends early when input arrives): `waiting` true when it starts, false when it ends.
    /// Live only, never stored or shown. The host counts a started one as in flight, like a
    /// running tool item, so the model's silence notice stays off while the turn waits on it;
    /// both are signs of life of the turn. Drivers whose tools are all items never send it.
    ToolWait {
        turn_id: String,
        item_id: ItemId,
        waiting: bool,
    },
    TurnFinished {
        turn_id: String,
        outcome: TurnOutcome,
    },
    /// Layer-1 runtime capability probe: reports whether this engine session has native
    /// Code Mode enabled (e.g. Codex `config/read` `features.code_mode`, ACP `initialize`
    /// `agentCapabilities._meta`), anchored to the session's `(thread_id, process_generation)`.
    NativeCodeModeDetected {
        has_native_code_mode: bool,
        source: String,
    },
    /// A queued run start is waiting behind an active native turn, or that wait ended (`hold: None`).
    StartHoldChanged {
        run_id: RunId,
        hold: Option<goat2_contracts::RunStartHold>,
    },
    /// The process ended. Nothing more follows.
    Exited { reason: String },
}

/// Engine error outside turn results (start, resume, transport).
///
/// A message never carries a prompt, model output or a secret; provider detail is redacted or
/// goes to the host's diagnostics log. `Refused`'s message is fixed, value-free text. New
/// variants may be added, so a match keeps a wildcard arm.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EngineError {
    #[error("engine unavailable: {0}")]
    Unavailable(String),
    #[error("engine start failed: {0}")]
    StartFailed(String),
    #[error("engine transport failed: {0}")]
    Transport(String),
    /// The driver does not support this operation (see its capabilities).
    #[error("not supported by this engine: {0}")]
    Unsupported(String),
    /// The driver supports the operation but declines it under the thread's current settings
    /// (Pi's terminal UI for a thread that is not on full access). The message is fixed,
    /// value-free text the person is shown and can act on.
    #[error("not allowed by this engine: {0}")]
    NotAllowed(String),
    /// The provider refused the request for a reason a retry cannot fix (v1's non-retryable
    /// auth, permission and quota failures). A driver returns it only on positive evidence: an
    /// error code or exit status the provider documents, never a guess from stderr text;
    /// anything unclassified stays `Transport` or `StartFailed`. Callers stop retrying on it.
    #[error("refused by the provider: {message}")]
    Refused {
        reason: RefusalReason,
        message: String,
    },
}

/// Why a provider refused a request for good ([EngineError::Refused]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RefusalReason {
    /// Not signed in, or the sign-in is no longer valid.
    Auth,
    /// Signed in, but not allowed (the account or the organisation forbids it).
    Permission,
    /// A usage or rate limit that waiting a few seconds does not lift.
    Quota,
}

/// A started engine process for one thread.
pub struct EngineHandle {
    pub session: Box<dyn EngineSession>,
    pub events: mpsc::UnboundedReceiver<EngineEvent>,
    /// The engine's session pointer (Codex threadId), written to the card as `engineRef`.
    pub engine_ref: EngineRef,
}

impl std::fmt::Debug for EngineHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineHandle")
            .field("engine_ref", &self.engine_ref)
            .finish_non_exhaustive()
    }
}

/// G25 2C: one native subagent's run as its driver read it (EngineSession::read_subagent_detail).
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentDetail {
    /// The child's steps (reply-only, C5-40).
    pub activity: goat2_contracts::SubagentActivity,
    /// The child's final answer, redacted.
    pub result: Option<String>,
    /// The child's model (the contract's one-line name rule).
    pub model: Option<String>,
    /// First to last step.
    pub duration_ms: Option<u64>,
}

/// Inventories discovered for one provider instance in a working directory.
/// `None` means the field was not requested, not an empty inventory.
#[derive(Debug, Clone)]
pub struct WorkspaceProbeResult {
    pub slash_commands: Option<Vec<goat2_contracts::ServerProviderSlashCommand>>,
    pub slash_commands_pending: bool,
    pub skills: Option<Vec<goat2_contracts::ServerProviderSkill>>,
    pub checked_at: String,
}

/// P0-01.8 (GOAT 1 #3973): authorizes one provider write that carries GOAT memory (a session's
/// instructions with `<goat_memory>`, a turn input with `<recalled_memories>`). The engine calls
/// [SendGate::acquire] at the place that really writes to the provider (after its own queues and
/// locks), holds the permit across that write and its flush only, and drops it before it awaits
/// any reply. A refusal is known to have sent nothing: the engine answers with
/// [SEND_REFUSED_MEMORY_WITHDRAWN] ([TurnStartResult::Declined] for a turn,
/// [EngineError::NotAllowed] for a start) and never retries the write on its own.
#[async_trait]
pub trait SendGate: Send + Sync {
    async fn acquire(&self) -> Result<SendPermit, SendRefused>;
}

/// Held across one provider write ([SendGate::acquire]); dropping it lets a waiting memory pause
/// go on.
pub struct SendPermit {
    _guard: Box<dyn std::any::Any + Send + Sync>,
}

impl SendPermit {
    pub fn new<G: Send + Sync + 'static>(guard: G) -> Self {
        Self {
            _guard: Box::new(guard),
        }
    }
}

impl std::fmt::Debug for SendPermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SendPermit")
    }
}

/// [SendGate::acquire] refused the write: nothing was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendRefused;

/// The reason (in [TurnStartResult::Declined] and [EngineError::NotAllowed]) of a write a
/// [SendGate] refused because memory was turned off or the thread's memory ceiling changed after
/// the host gathered it. Nothing reached the provider; the host may send again without memory.
pub const SEND_REFUSED_MEMORY_WITHDRAWN: &str =
    "memory was turned off before this reached the provider; nothing was sent";

/// Whether an answer is a [SendGate] refusal ([SEND_REFUSED_MEMORY_WITHDRAWN]).
pub fn is_send_refused(reason: &str) -> bool {
    reason == SEND_REFUSED_MEMORY_WITHDRAWN
}

/// Starts engine processes. One process per thread.
#[async_trait]
pub trait EngineFactory: Send + Sync + 'static {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError>;
    /// Whether [Self::start_gated] passes the session's instructions through its gate. Default
    /// false: the gate would be ignored (fails open), so the host passes none and relies on its
    /// own check before the call. A driver flips this only together with its override.
    fn send_gate_support(&self) -> bool {
        false
    }
    /// [Self::start] for a session whose instructions carry GOAT memory: the driver passes the
    /// write of those instructions (launch arguments, `thread/start`, `session/new`, ...)
    /// through `gate` ([SendGate]). The default ignores the gate (a driver that has not adopted it
    /// relies on the host's own check before the call).
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<std::sync::Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        let _ = gate;
        self.start(spec).await
    }
    /// Fork a native thread without starting a session or sending input. `Unsupported` guarantees
    /// no native thread was created and no turn or input was sent, so fallback is safe. Every
    /// other error may leave the outcome uncertain.
    async fn fork(&self, spec: NativeForkSpec) -> Result<EngineRef, EngineError> {
        let _ = spec;
        Err(EngineError::Unsupported("fork".into()))
    }
    /// Prepare the interactive CLI for an already-owned native session, without starting it.
    /// `engine` is the thread's engine settings, so the CLI resumes with the configuration GOAT's
    /// engine runs with. May touch the file system (an instance home): call it off the runtime.
    fn terminal_resume(
        &self,
        _target: &ProviderTarget,
        _session: &EngineRef,
        _engine: &EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        Err(EngineError::Unsupported("terminal_resume".into()))
    }
    /// v1 capability flags for this driver kind; the host chooses steer vs interrupt-restart and
    /// whether to call [EngineSession::set_config] from them.
    fn capabilities(&self) -> ProviderCapabilities;
    /// Whether this probed provider supports the interaction-mode control.
    fn supports_plan_mode(&self, _probe: &ProviderProbeResult) -> bool {
        false
    }
    /// Every approval this driver raises for a GOAT tool names its target tool (server, tool, call
    /// id) from sources the driver checked against each other, or is refused; an approval no source
    /// routes to an MCP tool at all shows no tool and is never a screen approval. So the host may
    /// let its sessions run screen cells.
    ///
    /// The host queries this trait method directly (rather than maintaining a hardcoded driver
    /// allowlist) across all engines (Codex, Claude, ACP including Antigravity/Grok/fx/registry,
    /// Pi/OmO, OpenCode, Muse, and Cursor). Defaults to `false` (fail-closed) for unknown or
    /// third-party factories until they enforce verified, scrubbed screen approval identity
    /// (P2-B, docs/gaps/acp-screen-identity.md). A factory that serves several agents must answer
    /// for the agent it starts (e.g. the ACP factory is built per agent flavor; helper factories
    /// answer per `EngineDriver`). Read once per start: a running session keeps its token.
    fn screen_approval_identity(&self) -> bool {
        false
    }
    /// Install, version, sign-in state and models, without starting a session. The host probes
    /// every registered provider through this, without knowing the driver crate.
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        Err(EngineError::Unsupported("probe".into()))
    }
    /// [Self::probe] for one provider instance (its launch settings and home: a second
    /// account's sign-in state differs from the first). The host probes every instance through
    /// this, the default one included. Default: [Self::probe].
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let _ = target;
        self.probe().await
    }
    /// Discover cwd-specific inventories. Unsupported drivers retain machine inventories.
    async fn probe_workspace(
        &self,
        target: &ProviderTarget,
        cwd: &str,
    ) -> Result<WorkspaceProbeResult, EngineError> {
        let _ = (target, cwd);
        Err(EngineError::Unsupported("probe_workspace".into()))
    }
    /// [Self::probe_instance] with what the person asked of this check ([ProbeOptions]). The
    /// host probes through this, so a driver that honours an option overrides it; one without
    /// such a need keeps the default, which ignores the options and calls
    /// [Self::probe_instance].
    async fn probe_instance_with(
        &self,
        target: &ProviderTarget,
        options: &ProbeOptions,
    ) -> Result<ProviderProbeResult, EngineError> {
        let _ = options;
        self.probe_instance(target).await
    }

    /// [Self::probe_instance_with] plus an optional usage-limits update ([ProbeUsageUpdate]).
    /// Strictly additive: the default delegates to [Self::probe_instance_with] and reports
    /// [ProbeUsageUpdate::Unchanged], so existing drivers keep working unchanged.
    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        let probe = self.probe_instance_with(target, options).await?;
        Ok(ProbeOutcome {
            probe,
            usage: ProbeUsageUpdate::Unchanged,
        })
    }

    /// The model endpoint this instance routes through when it is not the provider's own service
    /// (a local model proxy or a gateway): the base URL the last probe of `target` read, or None
    /// when it uses the provider's default route, has not been probed, or the driver cannot tell.
    /// The host checks that the endpoint answers and reports it as route health (P1 backlog
    /// 2026-12-03: a worker's model proxy did not come back after a reboot while the provider
    /// still looked ready). Default: None.
    fn model_route(&self, target: &ProviderTarget) -> Option<String> {
        let _ = target;
        None
    }

    /// One-shot structured text generation with a provider instance (v1 `ProviderInstance
    /// .textGeneration`, apps/server/src/textGeneration/*): the model answers `request.prompt` with
    /// one JSON value matching `request.output_schema`, outside any thread and without tools that
    /// act. The host uses it for thread titles (P5-T). A driver without it answers
    /// [EngineError::Unsupported].
    ///
    /// Rules for every driver:
    /// - The driver returns the parsed JSON value. The host validates it against
    ///   `output_schema` before using it (v1 decodes with the schema); a driver that also
    ///   validates may say so, but the host never relies on it.
    /// - An error never quotes the prompt, the model's raw output or `cwd`: it is fixed text;
    ///   provider stderr (which can echo the prompt) goes, scrubbed, only to the host's local
    ///   diagnostics log, which the error may name by id.
    /// - Dropping the returned future ends the work: the provider process (group) is killed and
    ///   any temporary files are removed.
    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        let _ = (target, request);
        Err(EngineError::Unsupported("generate_text".into()))
    }

    /// What [Self::generate_text] for `target` can reach, derived from the launch the driver
    /// would make now (GOAT Artifacts P3 `IsolatedTextCompletion`). An artifact's AI bridge runs
    /// only on a driver that answers `Some` with no tools, no MCP servers, no file or shell access
    /// and no hooks, in a private empty working directory ([TextCompletionIsolation::is_tool_free]).
    /// Default `None`: the driver proves nothing, so the bridge refuses it.
    fn text_completion_isolation(
        &self,
        target: &ProviderTarget,
    ) -> Option<TextCompletionIsolation> {
        let _ = target;
        None
    }

    /// [Self::generate_text] for the Artifacts AI bridge (P3): the driver derives
    /// [TextCompletionIsolation] again from the exact launch it is about to make and refuses with
    /// [EngineError::Unsupported], before starting anything, when that launch is not tool-free (so a
    /// proof given at admission cannot go stale before the call). Default: unsupported.
    async fn generate_text_isolated(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        let _ = (target, request);
        Err(EngineError::Unsupported("generate_text_isolated".into()))
    }

    // Provider sign-in and install (v1 providerAuth.* / providerInstall.*, provider wire). The
    // driver owns the provider-specific steps; the host routes commands, shows the latest state
    // on the provider entry and re-probes after a success. Stream rule for every flow: the
    // returned value is the state at start; every later phase change goes on `updates`; the
    // driver drops the sender after a terminal phase (succeeded, failed, cancelled). The host
    // never invents phases and drops a flow on restart (v1 marks it failed). An
    // `authorizationUrl` stays in host memory and on the providers frame, never in a log.

    /// v1 provider setup flags: whether GOAT can sign in to or install this provider.
    fn setup(&self) -> ProviderSetup {
        ProviderSetup {
            can_authenticate: false,
            can_install: false,
            documentation_url: None,
        }
    }
    /// The sign-in methods the provider offers for this instance.
    async fn auth_methods(
        &self,
        target: &ProviderTarget,
    ) -> Result<Vec<ProviderAuthMethod>, EngineError> {
        let _ = target;
        Err(EngineError::Unsupported("auth_methods".into()))
    }
    /// Start a sign-in. Every state returned or sent carries `target.instance_id`. Each start
    /// returns a new `flow_id`: the host tells flows apart by it (an older flow's late update
    /// never touches the new one), and `auth_respond` answers must carry the same id.
    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        let _ = (target, method_id, updates);
        Err(EngineError::Unsupported("auth_start".into()))
    }
    /// Answer what a running sign-in flow waits for (v1 `provider.auth.respond`): the
    /// `ProviderAuthInteraction` with id `interaction_id` on flow `flow_id`, e.g. an API key
    /// for `Credentials`. Stream rule as for [Self::auth_start]: the returned value is the state
    /// after the answer; later phases go on the flow's `updates` from its start. A kind the
    /// driver does not use is refused with `Unsupported`.
    ///
    /// Credential values and terminal data are secrets: the host passes them straight through
    /// and drops them; a driver never logs them, stores them outside the provider's own
    /// credential store, or echoes them in a state, event or error.
    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        let _ = (target, flow_id, interaction_id, response);
        Err(EngineError::Unsupported("auth_respond".into()))
    }
    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let _ = (target, flow_id);
        Err(EngineError::Unsupported("auth_cancel".into()))
    }
    /// Finish a browser sign-in of flow `flow_id` whose interaction `accepts_callback` with the
    /// address the browser was sent back to (v1 `provider.auth.complete`). The address carries the
    /// sign-in code: a secret, as for [Self::auth_respond]. Stream rule as for [Self::auth_respond].
    async fn auth_complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        let _ = (target, flow_id, callback_url);
        Err(EngineError::Unsupported("auth_complete".into()))
    }
    async fn auth_logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        let _ = target;
        Err(EngineError::Unsupported("auth_logout".into()))
    }
    /// Install or update the provider. Each start returns a new `operation_id`, which the host
    /// uses to tell operations apart (per driver: `ProviderInstallState.driver` is this
    /// factory's kind).
    async fn install_start(
        &self,
        launch: Option<&LaunchSpec>,
        updates: mpsc::UnboundedSender<ProviderInstallState>,
    ) -> Result<ProviderInstallState, EngineError> {
        let _ = (launch, updates);
        Err(EngineError::Unsupported("install_start".into()))
    }
    async fn install_cancel(
        &self,
        operation_id: &str,
    ) -> Result<ProviderInstallState, EngineError> {
        let _ = operation_id;
        Err(EngineError::Unsupported("install_cancel".into()))
    }
}

/// One provider instance, as a session, probe or sign-in runs it: several instances can share
/// one driver kind, each with its own binary, environment and home (v1 provider instances).
///
/// `home` is a private folder the host owns for this instance
/// (`<dataDir>/provider-homes/<instanceId>`, mode 0700, created by the host before it hands the
/// target over). The driver lays out its own files in it (Codex: v1's auth overlay shadow
/// home, CodexHomeLayout.ts) and points its CLI there. None = the driver's shared home (the
/// default instance, whose id is the driver kind). `shared_home` is the shared home a person
/// set for the instance (v1 provider settings `homePath`); None = the driver's default (e.g.
/// `~/.codex`).
///
/// Lifetime: turning an instance off or removing it never deletes its home; its credentials
/// stay until the person signs out (`auth_logout`), as in v1. Home paths are never written to
/// goat.jsonl, tracing or the providers frame: `Debug` prints whether they are set, not the
/// paths, and the launch environment's keys only.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderTarget {
    pub instance_id: ProviderInstanceId,
    pub launch: Option<LaunchSpec>,
    pub home: Option<PathBuf>,
    pub shared_home: Option<PathBuf>,
    /// Optional external server URL (e.g. OpenCode external-server mode `serverUrl`).
    pub server_url: Option<String>,
    /// Optional external server password (e.g. OpenCode `serverPassword`). Redacted in `Debug`.
    pub server_password: Option<String>,
}

/// What one driver's [EngineFactory::generate_text] launch can reach
/// ([EngineFactory::text_completion_isolation]). Every field is read off the launch the driver
/// builds, never assumed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextCompletionIsolation {
    /// Tools the model may call (names as the provider spells them); empty when none.
    pub tools: Vec<String>,
    /// MCP servers may load (a managed or user MCP configuration is not shut out).
    pub mcp_servers: bool,
    /// The model can read or write files.
    pub file_access: bool,
    /// The model can run commands.
    pub shell: bool,
    /// Provider hooks (user scripts) may run around the call.
    pub hooks: bool,
    /// The call runs in a private, empty working directory the driver made for it.
    pub private_empty_cwd: bool,
}

impl TextCompletionIsolation {
    /// No tool, MCP server, file or shell access or hook, in a private empty folder.
    pub fn is_tool_free(&self) -> bool {
        self.tools.is_empty()
            && !self.mcp_servers
            && !self.file_access
            && !self.shell
            && !self.hooks
            && self.private_empty_cwd
    }
}

/// One [EngineFactory::generate_text] call (v1 `TextGenerationOperations.Request`).
#[derive(Clone)]
pub struct TextGenerationRequest {
    /// The thread the text is for (a title job's thread), so a driver can file its diagnostics
    /// with that thread; `None` for text not tied to a thread.
    pub thread_id: Option<ThreadId>,
    /// The provider's model id (v1 `modelSelection.model`).
    pub model: String,
    /// v1 `reasoningEffort` option; `None` lets the driver use v1's text-generation default.
    pub reasoning_effort: Option<String>,
    pub prompt: String,
    /// A strict JSON Schema object for the answer (every property required, no additional
    /// properties), as v1 `toStrictJsonSchemaObject` produces.
    pub output_schema: serde_json::Value,
    /// The working directory the model runs in (v1 passes the thread's folder for titles).
    pub cwd: PathBuf,
    /// The whole call's deadline (v1 Codex: 180 s).
    pub timeout: std::time::Duration,
}

impl std::fmt::Debug for TextGenerationRequest {
    /// The prompt (a person's message) and the folder are never printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextGenerationRequest")
            .field("thread_id", &self.thread_id)
            .field("model", &self.model)
            .field("reasoning_effort", &self.reasoning_effort)
            .field(
                "prompt",
                &format_args!("<{} chars>", self.prompt.chars().count()),
            )
            .field("cwd", &"<redacted>")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ProviderTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set = |p: &Option<PathBuf>| if p.is_some() { "<set>" } else { "<none>" };
        let password = if self.server_password.is_some() {
            "<redacted>"
        } else {
            "<none>"
        };
        f.debug_struct("ProviderTarget")
            .field("instance_id", &self.instance_id)
            .field("launch", &self.launch)
            .field("home", &set(&self.home))
            .field("shared_home", &set(&self.shared_home))
            .field("server_url", &self.server_url)
            .field("server_password", &password)
            .finish()
    }
}

/// Usage-limits side effect returned alongside a provider probe
/// ([EngineFactory::probe_instance_full]).
#[derive(Debug, Clone, PartialEq)]
pub enum ProbeUsageUpdate {
    /// Leave any previously recorded usage for this instance untouched (default for
    /// session-driven drivers and ACP registry agents that report via `RegistryUsageSink`).
    Unchanged,
    /// Record a new usage snapshot for this instance (honoring the host's pre-probe epoch).
    Snapshot(ProviderUsageSnapshot),
    /// Clear any previously recorded usage for this instance (e.g. signed out or unsupported).
    Clear,
}

/// Combined status and optional usage-limits outcome of [EngineFactory::probe_instance_full].
#[derive(Debug, Clone)]
pub struct ProbeOutcome {
    pub probe: ProviderProbeResult,
    pub usage: ProbeUsageUpdate,
}

/// What the person asked of one provider probe ([EngineFactory::probe_instance_with]).
/// Background probes (the initial one, after a settings change, a sign-in or an install) use
/// the default. `#[non_exhaustive]`: build it from [ProbeOptions::default] and the `with_*`
/// methods, so a later option does not break drivers.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeOptions {
    /// The person asked to reload the model catalog (`refresh_providers` with
    /// `refreshModels: true`, Settings > Providers Refresh and the provider status banner): a
    /// driver bypasses a cached catalog and starts a new background catalog check even if one
    /// already finished. Drivers without a catalog ignore it. The host's refresh answer bound
    /// still applies: a catalog check slower than it reports later, as any probe result does.
    pub refresh_models: bool,
    /// Which refresh request these options belong to ([ProbeOptions::refresh]): set by
    /// [ProbeOptions::with_refresh_models] and kept by clones, so the probes of one refresh
    /// (the host clones one value into each) carry the same one and a later refresh another.
    refresh: u64,
}

impl ProbeOptions {
    /// These options with [ProbeOptions::refresh_models] set to `refresh_models`; `true` starts
    /// a new refresh request ([ProbeOptions::refresh]).
    pub fn with_refresh_models(mut self, refresh_models: bool) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.refresh_models = refresh_models;
        self.refresh = if refresh_models {
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        } else {
            0
        };
        self
    }

    /// The refresh request a [ProbeOptions::refresh_models] probe belongs to: equal for the
    /// probes of one refresh, different for a later one (a driver reloading a cache shared by
    /// several instances reloads it once per request). `None` without `refresh_models`, or
    /// when it was set on the field directly: such a probe is a request of its own.
    /// The value identifies one refresh within this host process only: it comes from a
    /// process-wide counter that starts again at every host start, so a driver must never
    /// persist it or compare it across restarts.
    pub fn refresh(&self) -> Option<u64> {
        (self.refresh_models && self.refresh != 0).then_some(self.refresh)
    }
}

/// Controls one engine process.
///
/// The host's thread actor awaits `start_turn`, `start_continuation`, `steer`, `interrupt` and
/// `answer_request` one at a time and handles no engine event of that thread while one is
/// pending. So none of them may wait on something only the host can provide (an answer to a
/// request it raised, a later event being consumed): answer as soon as the engine accepted or
/// refused, and report later outcomes as events (e.g. OpenCode accepts, sends once background
/// work is idle, and reports a failed send as `TurnFinished` failed).
/// Outcome of [EngineSession::goal_control].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineGoalControlResult {
    /// Updated provider goal when still set (redacted and bounded).
    pub goal: Option<goat2_contracts::ProviderGoal>,
    /// Whether `Clear` removed an existing goal.
    pub cleared: bool,
    /// When `Resume` armed a run-hold slot to adopt Codex's server-initiated goal turn
    /// (`start_goal_turn_if_idle`), the host-facing turn id under which `TurnStarted`, items,
    /// and `TurnFinished` will be emitted.
    pub resumed_turn_id: Option<String>,
}

#[async_trait]
pub trait EngineSession: Send + Sync {
    /// Live negotiated capabilities, or None to use the factory's static capabilities.
    fn live_capabilities(&self) -> Option<goat2_contracts::ProviderCapabilities> {
        None
    }
    /// Provider-owned invocable skills that must not be expanded by the host's skill injector.
    /// Paths remain in the driver. Other drivers retain their existing behavior.
    async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<std::sync::Arc<NativeSkillSnapshot>>, EngineError> {
        Ok(None)
    }
    /// A goal event was durably recorded, already matched the card, or failed to record. A
    /// driver may use the result to suppress only confirmed changes and retry a failed one.
    /// The host must call this after handling each session-level GoalUpdated event.
    fn goal_recorded(&self, _goal: Option<goat2_contracts::ProviderGoal>, _recorded: bool) {}
    /// Start a turn. `settings` carries the thread's current model and runtime mode, so a
    /// `change_thread` takes effect from the next run (Codex accepts both per turn).
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult;
    /// Whether [Self::start_turn_gated] and [Self::start_continuation_gated] pass the input
    /// through their gate ([EngineFactory::send_gate_support]). Default false.
    fn send_gate_support(&self) -> bool {
        false
    }
    /// [Self::start_turn] whose input carries GOAT memory: the driver passes its write of the
    /// input to the provider through `gate` ([SendGate]). The default ignores the gate.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<std::sync::Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _ = gate;
        self.start_turn(inputs, settings).await
    }
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult;
    /// Run a continuation the engine offered ([EngineEvent::ContinuationRequested]): resume the
    /// turn it holds under `key`, with `inputs` (the continuation's own input). A driver that
    /// no longer holds `key` (a restart, a later offer replaced it, the workflow ended) answers
    /// `Declined`; the host then drops that input and never sends its text as a fresh prompt.
    /// The default declines, for engines that never offer continuations.
    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        let _ = (key, inputs, settings);
        TurnStartResult::Declined {
            reason: "continuation no longer available".into(),
        }
    }
    /// [Self::start_continuation] whose input carries GOAT memory ([Self::start_turn_gated]).
    async fn start_continuation_gated(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<std::sync::Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _ = gate;
        self.start_continuation(key, inputs, settings).await
    }
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError>;
    /// Stop a specific unowned native turn that holds a pending start on this session, without
    /// cancelling the pending start itself (so the held message starts once that foreign turn
    /// ends). Default returns `None` for drivers without unowned native-turn start holds.
    async fn stop_held_turn(
        &self,
        native_turn_id: &str,
    ) -> Result<goat2_contracts::StopHeldTurnOutcome, EngineError> {
        let _ = native_turn_id;
        Ok(goat2_contracts::StopHeldTurnOutcome::None)
    }
    /// Direct non-chat 1-click control of the provider's native thread goal (ChatGPT.app parity:
    /// `thread/goal/set { origin: "user", status: "active" | "paused" }` and
    /// `thread/goal/clear { origin: "user" }` on Codex). Default returns `EngineError::Unsupported`.
    async fn goal_control(
        &self,
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
    ) -> Result<EngineGoalControlResult, EngineError> {
        let _ = (action, run_id);
        Err(EngineError::Unsupported(
            "native thread goal control".into(),
        ))
    }
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError>;
    /// P0-01.8 (GOAT 1 #3973): memory was turned off, or this thread's memory ceiling changed,
    /// after the session started with GOAT memory in its instructions. Replace any session
    /// instructions the engine keeps outside its own writes (state a provider or server reads
    /// on its own, e.g. OpenCode 2's server-side instructions entry; instructions the driver
    /// holds to send with later prompts) with `replacement`: the session's instructions
    /// recomposed without `<goat_memory>` (None: no instructions at all). Instructions the
    /// engine already sent stay in its history; the host still restarts the session before its
    /// next turn. The host calls it once per session, outside the memory send fence, bounded
    /// (it stops the session when this fails or does not answer in time), possibly while a turn
    /// or another call runs. Default Ok(()): the engine keeps no such copy (its instructions go
    /// out only with writes the send gate fences, or only at its start).
    async fn withdraw_memory(&self, replacement: Option<Instructions>) -> Result<(), EngineError> {
        let _ = replacement;
        Ok(())
    }
    /// Change model or runtime mode inside the running session (Claude `set_model` /
    /// `set_permission_mode`, ACP `session/set_mode` / `set_model`). The host calls it only when
    /// the capabilities allow a switch in session; otherwise settings apply from the next turn.
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        let _ = settings;
        Err(EngineError::Unsupported("set_config".into()))
    }
    /// Read one finished item back from the engine's own record (lazy details: tool output,
    /// diffs). The host calls it through a live or resumed session, with the locator recorded on
    /// `item.completed`.
    async fn read_item(&self, locator: &EngineItemLocator) -> Result<TurnItem, EngineError> {
        let _ = locator;
        Err(EngineError::Unsupported("read_item".into()))
    }
    /// G25 2C: what the engine can read about the run of native subagent item `item_id` (its
    /// child's transcript), for get_turn_item. Ok(None): nothing to read (not a subagent of this
    /// session, no transcript, an engine without the reader). Bounded and redacted by the driver;
    /// never logged or sent live (C5-40 `CommandValue.subagentActivity`). Default Ok(None).
    /// Item ids are run-unique: an ACP subagent's is "<turn id>:subagent:<native task id>", and
    /// its turn id carries a per-launch nonce; a driver answers only from its current session.
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<SubagentDetail>, EngineError> {
        let _ = item_id;
        Ok(None)
    }
    /// true: sends [EngineEvent::TurnStarted] for every GOAT-started turn whose `start_turn`
    /// carried a `run_id` (the host always fills it) and that ran, before that turn's first
    /// item, request, delta or subagent update, so the host can bind the agent's GOAT calls to
    /// that run; a turn that ends without having run can finish with no TurnStarted, and the
    /// calls themselves can reach the host just before the event (see
    /// [EngineEvent::TurnStarted]). The host then holds a call that arrives while a start is in
    /// flight (bounded) until the event binds the run or the start or turn ends. false
    /// (default): no such event; the host binds calls when it starts the turn. This is an
    /// engine-api promise, separate from the v1 `emitsTurnStarted` capability flag.
    fn reports_turn_started(&self) -> bool {
        false
    }
    /// Resident memory of the engine's whole process group, when the driver can measure it
    /// (lane B `ChildProcess::group_rss_bytes()`). Sampled by the host's memory policy.
    fn group_rss_bytes(&self) -> Option<u64> {
        None
    }
    /// True when `group_rss_bytes()` reads the OS process table for `process_group_id()`.
    /// Lets `Host::sample_memory()` resolve every live Unix engine session from one O(1)
    /// process-table snapshot per tick instead of spawning `/bin/ps` once per session.
    fn uses_os_group_rss(&self) -> bool {
        false
    }
    /// The engine's process group id, recorded in `host.json` so the next start can kill it
    /// if this host dies.
    fn process_group_id(&self) -> Option<i32> {
        None
    }
    /// The program this session's process was started with, recorded at spawn (no I/O):
    /// its display path (a path inside an instance's private home is redacted) and the version
    /// the engine reported when it started. None (default): the driver does not track it. The
    /// host aggregates it per provider instance for runningPrograms ("N threads still run
    /// vX · Restart them").
    fn running_program(&self) -> Option<RunningProgram> {
        None
    }
    /// Whether a process started now would run another program than this session's: the
    /// identity recorded at spawn (resolved path, canonical path, dev/inode/size/mtime of the
    /// native target) against a fresh resolve. Cheap and synchronous: file metadata only, no
    /// process spawn, no version read, nothing awaited. The host calls it right before
    /// `start_turn` on a reused session whose thread has no active run; on `Stale` it stops the
    /// session as the idle stop does and starts a new one (resume, new process_generation,
    /// current provider settings) before the turn. A running turn is never interrupted for it,
    /// and a steer is unaffected. `Unknown` (default; also when the program cannot be resolved
    /// now, e.g. mid-update): the host keeps the session.
    fn program_status(&self) -> ProgramStatus {
        ProgramStatus::Unknown
    }
    /// True once this session has exited or begun shutting down after a turn that required a fresh
    /// process, so it cannot accept another turn. The host checks this before calling `start_turn`
    /// on a cached session so a queued follow-up never races an in-flight `EngineEvent::Exited`
    /// and falls into a manual resend hold.
    fn is_exited(&self) -> bool {
        false
    }
    /// Part 4 P4-D: a process started later from this session's engine reference continues the
    /// same conversation (Codex thread/resume, Claude --resume, ACP session/load or
    /// session/resume, Pi --session, a helper's resume). Only then may the host stop the idle
    /// process early and resume it on the next turn; false (default) keeps it for as long as the
    /// thread lives, since its context exists only in the process.
    fn is_resumable(&self) -> bool {
        false
    }
    /// Part 4 P4-D: process-bound background work (background commands, async subagents, a held
    /// wake turn) still runs inside this idle process and would die with it. The host never
    /// stops an idle process while this is true, however long the work runs. Default false.
    fn has_pending_background_work(&self) -> bool {
        false
    }
    /// Stop the process group (lane B `kill_group()`). Idempotent.
    async fn shutdown(&self);
}

/// What [EngineSession::running_program] reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProgram {
    /// Display path of the program as resolved at spawn (redacted inside a private home).
    pub path: String,
    /// The version the engine reported at start (Codex: initialize.userAgent), when known.
    pub version: Option<String>,
}

/// [EngineSession::program_status]: whether a new process would run the same program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramStatus {
    /// A fresh resolve finds the program this session runs.
    Current,
    /// A fresh resolve finds another program (updated or replaced): restart before the next
    /// turn.
    Stale,
    /// Cannot tell (the driver does not track it, or the program does not resolve now): keep
    /// the session.
    Unknown,
}

#[cfg(test)]
mod launch_spec_tests {
    use super::{ExternalMcpTransport, LaunchSpec, ProviderTarget, ResolvedExternalMcpServer};

    #[test]
    fn debug_never_prints_environment_values() {
        let spec = LaunchSpec {
            binary: Some("/usr/local/bin/codex".into()),
            args: vec!["--profile".into(), "work".into()],
            env: [("OPENAI_API_KEY".to_owned(), "sk-SECRET-VALUE".to_owned())].into(),
        };
        let target = ProviderTarget {
            instance_id: "codex".into(),
            launch: Some(spec.clone()),
            home: Some("/data/provider-homes/codex-2".into()),
            shared_home: Some("/Users/someone/.codex-work".into()),
            server_url: None,
            server_password: None,
        };
        for printed in [
            format!("{spec:?}"),
            format!("{target:?}"),
            format!("{target:#?}"),
        ] {
            assert!(!printed.contains("sk-SECRET-VALUE"), "{printed}");
            assert!(printed.contains("OPENAI_API_KEY"), "{printed}");
            assert!(printed.contains("/usr/local/bin/codex"), "{printed}");
        }
        for printed in [format!("{target:?}"), format!("{target:#?}")] {
            assert!(!printed.contains("provider-homes"), "{printed}");
            assert!(!printed.contains(".codex-work"), "{printed}");
        }
    }

    #[test]
    fn debug_redacts_server_password() {
        let with_pw = ProviderTarget {
            instance_id: "opencode".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: Some("http://127.0.0.1:4096".into()),
            server_password: Some("super-secret-opencode-pw-99".into()),
        };
        for printed in [format!("{with_pw:?}"), format!("{with_pw:#?}")] {
            assert!(
                !printed.contains("super-secret-opencode-pw-99"),
                "server_password leaked in Debug: {printed}"
            );
            assert!(printed.contains("http://127.0.0.1:4096"), "{printed}");
            assert!(printed.contains("<redacted>"), "{printed}");
        }

        let without_pw = ProviderTarget {
            server_password: None,
            ..with_pw
        };
        let printed = format!("{without_pw:?}");
        assert!(printed.contains("server_password: \"<none>\""), "{printed}");
    }

    #[test]
    fn external_mcp_debug_redacts_secrets_and_secret_values_skips_empty() {
        let stdio = ResolvedExternalMcpServer {
            name: "filesystem".into(),
            provider_name: "filesystem_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-fs".into()],
                env: [
                    ("API_KEY".to_owned(), "sk-stdio-canary-12345".to_owned()),
                    ("EMPTY_VAR".to_owned(), String::new()),
                ]
                .into(),
            },
        };
        let http = ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [
                    (
                        "Authorization".to_owned(),
                        "Bearer http-canary-67890".to_owned(),
                    ),
                    ("X-Empty".to_owned(), String::new()),
                ]
                .into(),
            },
        };

        for printed in [format!("{stdio:?}"), format!("{stdio:#?}")] {
            assert!(!printed.contains("sk-stdio-canary-12345"), "{printed}");
            assert!(printed.contains("filesystem_goat"), "{printed}");
            assert!(printed.contains("API_KEY"), "{printed}");
            assert!(printed.contains("EMPTY_VAR"), "{printed}");
            assert!(printed.contains("<redacted>"), "{printed}");
        }
        let transport_printed = format!("{:?}", stdio.transport);
        assert!(
            !transport_printed.contains("sk-stdio-canary-12345"),
            "{transport_printed}"
        );
        assert!(transport_printed.contains("API_KEY"), "{transport_printed}");
        assert!(
            transport_printed.contains("<redacted>"),
            "{transport_printed}"
        );

        for printed in [format!("{http:?}"), format!("{http:#?}")] {
            assert!(!printed.contains("http-canary-67890"), "{printed}");
            assert!(printed.contains("linear_goat"), "{printed}");
            assert!(printed.contains("Authorization"), "{printed}");
            assert!(printed.contains("X-Empty"), "{printed}");
            assert!(printed.contains("<redacted>"), "{printed}");
        }
        let http_transport_printed = format!("{:?}", http.transport);
        assert!(
            !http_transport_printed.contains("http-canary-67890"),
            "{http_transport_printed}"
        );
        assert!(
            http_transport_printed.contains("Authorization"),
            "{http_transport_printed}"
        );
        assert!(
            http_transport_printed.contains("<redacted>"),
            "{http_transport_printed}"
        );

        let stdio_secrets: Vec<&str> = stdio.secret_values().collect();
        assert_eq!(stdio_secrets, vec!["sk-stdio-canary-12345"]);

        let http_secrets: Vec<&str> = http.secret_values().collect();
        assert_eq!(http_secrets, vec!["Bearer http-canary-67890"]);
    }

    #[test]
    fn redactable_secret_values_filters_benign_and_short_env_vars() {
        let stdio = ResolvedExternalMcpServer {
            name: "filesystem".into(),
            provider_name: "filesystem_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec![],
                env: [
                    ("DEBUG".to_owned(), "1".to_owned()),
                    ("NODE_ENV".to_owned(), "production".to_owned()),
                    ("AUTHOR".to_owned(), "Christopher Nolan".to_owned()),
                    ("API_KEY".to_owned(), "short".to_owned()),
                    ("GITHUB_TOKEN".to_owned(), "   1234567   ".to_owned()),
                    (
                        "OPENAI_API_KEY".to_owned(),
                        "sk-stdio-canary-12345".to_owned(),
                    ),
                    ("AUTH".to_owned(), "auth-secret-99999".to_owned()),
                    ("DB_PASSWORD".to_owned(), "pw-secret-abcdef".to_owned()),
                ]
                .into(),
            },
        };
        let http = ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [
                    ("X-Flag".to_owned(), "1".to_owned()),
                    (
                        "X-Custom-Header".to_owned(),
                        "custom-header-secret".to_owned(),
                    ),
                    (
                        "Authorization".to_owned(),
                        "Bearer http-canary-67890".to_owned(),
                    ),
                ]
                .into(),
            },
        };

        let stdio_redacted: Vec<&str> = stdio.redactable_secret_values().collect();
        assert_eq!(
            stdio_redacted,
            vec![
                "auth-secret-99999",
                "pw-secret-abcdef",
                "sk-stdio-canary-12345",
            ]
        );
        let http_redacted: Vec<&str> = http.redactable_secret_values().collect();
        assert_eq!(
            http_redacted,
            vec!["Bearer http-canary-67890", "custom-header-secret"]
        );
    }

    #[test]
    fn session_skills_safe_env_enforces_allowlist_and_redacts_debug() {
        let mut skills = super::SessionSkills {
            code_mode_skill_path: Some(std::path::PathBuf::from(
                "/data/builtin-skills/code-mode/SKILL.md",
            )),
            ..Default::default()
        };
        assert!(skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on"));
        assert!(skills.set_safe_env("GOAT_BROWSER_TOOLS", "off"));
        assert!(skills.set_safe_env("GOAT_CUA_SKILL_PATH", "/tmp/computer-use/SKILL.md"));
        assert!(skills.set_safe_env("GOAT_CODE_MODE_SKILL", "on"));
        assert!(skills.set_safe_env("GOAT_CODE_MODE_SKILL_PATH", "/tmp/code-mode/SKILL.md"));
        // Rejects non-allowlisted / secret keys and NUL bytes.
        assert!(!skills.set_safe_env("GOAT_CUA_LEASE_AUTHORIZATION", "Bearer secret"));
        assert!(!skills.set_safe_env("OPENAI_API_KEY", "sk-secret-123"));
        assert!(!skills.set_safe_env("GOAT_MCP_BEARER_TOKEN", "tok-secret"));
        assert!(!skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on\0bad"));
        assert!(!skills.set_safe_env("GOAT_CODE_MODE_SKILL", "on\0bad"));

        // Even if inserted directly into runtime_env, safe_env filters them out.
        skills
            .runtime_env
            .insert("AWS_SECRET_ACCESS_KEY".to_owned(), "aws-secret".to_owned());
        skills
            .runtime_env
            .insert("GOAT_CUA_LEASE_AUTHORIZATION".to_owned(), "leak".to_owned());

        let safe = skills.safe_env();
        assert_eq!(
            safe,
            vec![
                ("GOAT_BROWSER_TOOLS".to_owned(), "off".to_owned()),
                ("GOAT_CODE_MODE_SKILL".to_owned(), "on".to_owned()),
                (
                    "GOAT_CODE_MODE_SKILL_PATH".to_owned(),
                    "/tmp/code-mode/SKILL.md".to_owned()
                ),
                (
                    "GOAT_CUA_SKILL_PATH".to_owned(),
                    "/tmp/computer-use/SKILL.md".to_owned()
                ),
                ("GOAT_SCREEN_CODE_SKILL".to_owned(), "on".to_owned()),
            ]
        );

        let dbg = format!("{skills:?}");
        assert!(dbg.contains("GOAT_SCREEN_CODE_SKILL"));
        assert!(dbg.contains("GOAT_CODE_MODE_SKILL"));
        assert!(dbg.contains("code_mode_skill_path"));
        assert!(dbg.contains("/data/builtin-skills/code-mode/SKILL.md"));
        assert!(dbg.contains("<redacted>"));
        assert!(!dbg.contains("aws-secret"));
        assert!(!dbg.contains("/tmp/computer-use/SKILL.md"));
        assert!(!dbg.contains("/tmp/code-mode/SKILL.md"));
    }
}
