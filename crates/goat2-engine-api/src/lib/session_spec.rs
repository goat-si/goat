use goat2_contracts::BotTools;

use super::*;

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
mod skill_scope_tests {
    use super::{BotTools, SkillScope};
    use serde_json::json;

    #[test]
    fn a_change_of_skills_says_whether_one_was_taken_away() {
        let tools = |skills: serde_json::Value| -> BotTools {
            serde_json::from_value(json!({ "mcpServers": "all", "skills": skills })).unwrap()
        };
        for (before, now, expected) in [
            (json!("all"), json!({ "except": [] }), None),
            (json!(["a", "b"]), json!(["b", "a"]), None),
            (json!(["a"]), json!(["a", "b"]), Some(false)),
            (json!(["a"]), json!({ "except": ["b"] }), Some(false)),
            (json!({ "except": ["a"] }), json!("all"), Some(false)),
            (json!(["a", "b"]), json!(["a"]), Some(true)),
            (json!("all"), json!({ "except": ["a"] }), Some(true)),
        ] {
            let (before, now) = (tools(before), tools(now));
            let changed = SkillScope::changed(Some(&before), Some(&now));
            assert_eq!(changed, expected, "{before:?} to {now:?}");
        }
        // A bot without a list has every skill.
        assert_eq!(SkillScope::changed(None, Some(&tools(json!("all")))), None);
    }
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
    /// Ask an engine with native next-prompt suggestions (Claude's `promptSuggestions`) to send
    /// one after each turn ([crate::EngineEvent::PromptSuggestion]); the host's
    /// `HostSettings::prompt_suggestions`. A driver without them ignores it.
    pub prompt_suggestions: bool,
    /// Host-resolved skill directories, active built-in skills, and allowlisted non-secret
    /// runtime env flags (`GOAT_SCREEN_CODE_SKILL`, `GOAT_BROWSER_TOOLS`, `GOAT_CUA_*`,
    /// `GOAT_CODE_MODE_*`).
    pub skills: SessionSkills,
    /// Start the engine behind the Vault fence with this request ([crate::vault_fence]). The host sets it only for an
    /// account whose driver answers [crate::EngineFactory::vault_fence_support] with `Supported`, and keeps a clone to
    /// see what became of it. None = start as without a fence.
    pub vault_fence: Option<crate::vault_fence::FenceRequest>,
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
    HOST_MCP_URL_ENV,
];

/// The address of the host's MCP server that programs outside GOAT use. Agents get another one ([McpEndpoint]).
pub const HOST_MCP_URL_ENV: &str = "GOAT_HOST_MCP_URL";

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
    /// Which skills, by name, the session may load: the owning bot's `tools.skills` (B-14).
    /// Only a driver whose factory says [crate::EngineFactory::enforces_skill_scope] is started
    /// with a narrowed scope; it refuses to start when it cannot apply it.
    pub skill_scope: SkillScope,
    /// The host's GOAT global skills folder (`<data>/skills`). A skill a driver lists from it is
    /// the GOAT skill `goat:<folder>` whatever its own name says (B-14, [Self::allows_listed]).
    pub goat_skills_dir: Option<PathBuf>,
}

/// The skills a session may load, by name (B-14). Neutral of the bot contract so drivers see it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SkillScope {
    /// Every skill.
    #[default]
    All,
    /// Only the named skills.
    Only(std::collections::BTreeSet<String>),
    /// Every skill but the named ones.
    Except(std::collections::BTreeSet<String>),
}

impl SkillScope {
    /// Whether the skill `name` may be loaded.
    pub fn allows(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(names) => names.contains(name),
            Self::Except(names) => !names.contains(name),
        }
    }

    /// Whether a skill known by any of `names` (spellings of one skill, such as `report` and
    /// `goat:report`) may be loaded: listed under any of them for [Self::Only], under none for
    /// [Self::Except].
    pub fn allows_any(&self, names: &[&str]) -> bool {
        match self {
            Self::All => true,
            Self::Only(allowed) => names.iter().any(|n| allowed.contains(*n)),
            Self::Except(denied) => !names.iter().any(|n| denied.contains(*n)),
        }
    }

    /// Whether every skill may be loaded.
    pub fn is_all(&self) -> bool {
        match self {
            Self::All => true,
            Self::Only(_) => false,
            Self::Except(names) => names.is_empty(),
        }
    }

    /// A bot's `tools.skills` as a scope (none: all).
    pub fn from_bot_skills(list: Option<&goat2_contracts::BotToolAllowlist>) -> Self {
        use goat2_contracts::BotToolAllowlist as List;
        match list.filter(|list| !list.is_all()) {
            None | Some(List::All(_)) => Self::All,
            Some(List::Only(names)) => Self::Only(names.iter().cloned().collect()),
            Some(List::Except(deny)) => Self::Except(deny.except.iter().cloned().collect()),
        }
    }

    /// Whether the skills in a bot's tools changed from `before` to `now`, and then whether one was taken away. A driver
    /// keeps a session to the skills it started with (B-14).
    pub fn changed(before: Option<&BotTools>, now: Option<&BotTools>) -> Option<bool> {
        let scope = |tools: Option<&BotTools>| Self::from_bot_skills(tools.map(|t| &t.skills));
        (scope(before) != scope(now)).then(|| BotTools::narrowed(before, now))
    }
}

impl SessionSkills {
    /// Whether the skill a driver lists as `name` with its `SKILL.md` at `path` may be loaded. A
    /// skill in [Self::goat_skills_dir] is checked as the GOAT skill it is (`<folder>` and
    /// `goat:<folder>` are one skill), as the host checks a `$` mention of it (B-14).
    pub fn allows_listed(&self, name: &str, path: &std::path::Path) -> bool {
        let goat_root = self.goat_skills_dir.as_deref();
        match goat_root.and_then(|root| goat_skill_folder(root, path)) {
            Some(folder) => {
                let goat = format!("{}{folder}", goat2_contracts::GOAT_SKILL_NAME_PREFIX);
                self.skill_scope
                    .allows_any(&[folder.as_str(), goat.as_str()])
            }
            None => self.skill_scope.allows(name),
        }
    }
}

/// `<folder>` when `skill_md` is the `SKILL.md` of the GOAT global skill `<goat_root>/<folder>`. The
/// file a path resolves to decides first, so a link (in another root or inside the GOAT root
/// itself) to a GOAT skill is that skill and a scope that keeps it out holds under any alias; the
/// path as written is the fallback when it does not resolve into the GOAT root (B-14).
pub fn goat_skill_folder(
    goat_root: &std::path::Path,
    skill_md: &std::path::Path,
) -> Option<String> {
    let folder_in = |md: &std::path::Path, root: &std::path::Path| {
        let dir = md.parent()?;
        (dir.parent() == Some(root)).then_some(())?;
        dir.file_name()?.to_str().map(str::to_owned)
    };
    let resolved = std::fs::canonicalize(skill_md)
        .ok()
        .zip(std::fs::canonicalize(goat_root).ok())
        .and_then(|(md, root)| folder_in(&md, &root));
    resolved.or_else(|| folder_in(skill_md, goat_root))
}

impl SessionSkills {
    /// Drops the built-in skills [Self::skill_scope] does not allow, so the host never hands the
    /// engine one (B-14).
    pub fn keep_to_scope(&mut self) {
        let scope = self.skill_scope.clone();
        self.built_in_skills.retain(|name| scope.allows(name));
        for (name, path) in [
            ("screen-code", &mut self.screen_code_skill_path),
            ("browser", &mut self.browser_skill_path),
            ("computer-use", &mut self.computer_use_skill_path),
            ("phone-use", &mut self.phone_use_skill_path),
            ("code-mode", &mut self.code_mode_skill_path),
            ("artifacts", &mut self.artifacts_skill_path),
        ] {
            if !scope.allows(name) {
                *path = None;
            }
        }
    }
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
            .field("skill_scope", &self.skill_scope)
            .field("goat_skills_dir", &self.goat_skills_dir)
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
    /// default, no skills and no Vault fence. Tests and drivers build on it with the `with_*` setters (or struct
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
            prompt_suggestions: false,
            skills: SessionSkills::default(),
            vault_fence: None,
        }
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

    /// Ask the engine for its native next-prompt suggestions.
    pub fn with_prompt_suggestions(mut self, on: bool) -> Self {
        self.prompt_suggestions = on;
        self
    }

    /// Set the session's skill directories and runtime flags.
    pub fn with_skills(mut self, skills: SessionSkills) -> Self {
        self.skills = skills;
        self
    }

    /// Start behind the Vault fence with this request.
    pub fn with_vault_fence(mut self, request: Option<crate::vault_fence::FenceRequest>) -> Self {
        self.vault_fence = request;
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
        goat2_contracts::EngineDriver::Pi
        | goat2_contracts::EngineDriver::Omo
        | goat2_contracts::EngineDriver::Mhc => {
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

/// Whether the host trusts a workspace. The policy lives in the host, above engine drivers, so
/// the host hands this handle into drivers that read project-local skills or content.
///
/// A driver without one treats project content it was never allowed to read before as untrusted.
/// `Debug` prints `"WorkspaceTrust"` only so no paths or policy internals leak into logs.
#[derive(Clone)]
pub struct WorkspaceTrust(std::sync::Arc<dyn Fn(&std::path::Path) -> bool + Send + Sync>);

impl WorkspaceTrust {
    /// `trusted` answers true when project content below `path` may be used. It may touch the disk.
    pub fn new(trusted: impl Fn(&std::path::Path) -> bool + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(trusted))
    }

    /// Returns whether project content below `path` is trusted by the host policy.
    pub fn is_trusted(&self, path: &std::path::Path) -> bool {
        (self.0)(path)
    }
}

impl std::fmt::Debug for WorkspaceTrust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorkspaceTrust")
    }
}

#[cfg(test)]
mod workspace_trust_tests {
    use super::WorkspaceTrust;
    use std::path::{Path, PathBuf};

    #[test]
    fn evaluates_predicate_and_redacts_debug() {
        let secret_root = PathBuf::from("/private/secret-workspace-canary-98765");
        let expected = secret_root.clone();
        let trust = WorkspaceTrust::new(move |path: &Path| path.starts_with(&expected));
        let cloned = trust.clone();

        assert!(cloned.is_trusted(&secret_root.join("project")));
        assert!(!cloned.is_trusted(Path::new("/tmp/untrusted")));
        assert_eq!(format!("{trust:?}"), "WorkspaceTrust");
        assert_eq!(format!("{trust:#?}"), "WorkspaceTrust");
        assert!(!format!("{trust:?}").contains("secret-workspace-canary-98765"));
    }
}
