//! Cursor's ACP flavor. Launch and mode hooks follow the shared fx flavor.
use goat2_contracts::{EngineDriver, ModelSelection, ProviderCapabilities, RuntimeMode};
use goat2_engine_acp::agents::antigravity_transcript::{Scrub, SubagentTranscript};
use goat2_engine_acp::disposable::DisposableOwner;
use goat2_engine_acp::flavor::{
    ExtRequest, ModeContext, ModeWrite, StderrLine, TerminalResume, runtime_set_mode,
};
use goat2_engine_acp::items::ToolState;
use goat2_engine_acp::wire::{InitializeInfo, ModeState, SessionSetup};
use goat2_engine_acp::{
    AcpFlavor, AgentEnv, FlavorEvent, LaunchCommand, ModelWrite, PromptError, PromptOutcomeCheck,
    SubagentSessionEvent, SubagentUpdate,
};
use goat2_engine_api::tool_media::PinnedRoot;
use goat2_engine_api::{EngineError, SessionRemoval, SessionRemoved, SessionSpec};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[derive(Debug, Default)]
pub struct Cursor {
    pub binary_path: Option<PathBuf>,
    /// The host's data dir, where GOAT's stored Cursor browser sign-ins live
    /// (crate::stored_sign_in), shared with the factory that sets it.
    pub data_dir: Arc<OnceLock<PathBuf>>,
    /// The session's todo list (one flavor per session: [AcpFlavor::with_target]).
    pub todos: crate::ext::Todos,
    /// Model ids the person configured beside the ones Cursor lists, shared like the data dir.
    pub custom_models: Arc<OnceLock<Vec<String>>>,
    /// Whether the installed CLI takes `--trust`.
    trust: crate::args::TrustSupport,
    /// Where this instance's CLI keeps its files; None: resolved from the host's environment.
    dirs: Option<crate::args::CursorDirs>,
    /// The session's launch and the one-answer sessions it opened.
    sessions: crate::disposable::Sessions,
    /// The subagents Cursor announced.
    children: crate::subagents::Children,
    /// The edit calls whose diffs are normalized.
    edits: crate::diff_normalize::EditCalls,
    /// The image calls waiting for their file's path.
    images: crate::ext::Images,
    /// The last thing the running prompt said.
    errors: crate::error_watch::ErrorWatch,
}

/// Skills and commands cursor-agent ships with (2026.12.23), used until it lists its own.
const SHIPPED_COMMANDS: &[&str] = &[
    "copy-request-id",
    "canvas",
    "env-setup",
    "subscribe",
    "migrate-to-builds",
    "walkthrough-artifacts",
    "apps-database",
    "apps-identity",
    "agent-sdk-audit",
    "agent-sdk-cli",
    "agent-sdk-create-agent",
    "agent-sdk-debug",
    "agent-sdk-deploy",
    "agent-sdk-evals",
    "agent-sdk-framework-map",
    "agent-sdk-github",
    "agent-sdk-hillclimb",
    "agent-sdk-mcp-auth",
    "agent-sdk-migrate-v2",
    "agent-sdk-otel",
    "agent-sdk-setup-slack",
    "agent-sdk-setup-teams",
];

impl Cursor {
    pub fn new(binary_path: Option<PathBuf>) -> Self {
        Self {
            binary_path,
            ..Self::default()
        }
    }
    fn data_dir(&self) -> Option<&Path> {
        self.data_dir.get().map(PathBuf::as_path)
    }
    fn dirs(&self) -> Option<crate::args::CursorDirs> {
        self.dirs.clone().or_else(|| crate::args::cursor_dirs(None))
    }
    fn custom_models(&self) -> &[String] {
        self.custom_models.get().map_or(&[], Vec::as_slice)
    }
}

impl AcpFlavor for Cursor {
    fn driver(&self) -> &str {
        "cursor"
    }
    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::Cursor
    }
    fn capabilities(&self) -> ProviderCapabilities {
        crate::capabilities::native()
    }
    /// cursor-agent's MCP call and permission shapes are recorded (crate::mcp_identity) and every
    /// approval for a GOAT tool is checked against them (tests/screen_identity.rs).
    fn screen_approval_identity(&self) -> bool {
        true
    }
    /// ACP applies the instance's binary and argument overrides after this hook;
    /// [Self::finish_launch_for] settles the final arguments.
    fn launch(&self, spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let mut command = LaunchCommand::new(
            self.binary_path
                .clone()
                .unwrap_or_else(|| PathBuf::from(crate::args::DEFAULT_PROGRAM)),
            crate::args::acp_args(&[], false),
        );
        self.sessions.launching(Path::new(&spec.engine.cwd));
        command.env_remove.extend(
            crate::args::windows_shell_env(spec.launch())
                .into_iter()
                .map(str::to_owned),
        );
        command.env_remove.extend(
            goat2_engine_api::process::unrelated_provider_auth_env_keys(&[
                "CURSOR_API_KEY",
                "CURSOR_AUTH_TOKEN",
            ])
            .map(str::to_owned),
        );
        if let Some(dir) =
            crate::args::config_dir(spec.instance.as_ref()).map_err(EngineError::StartFailed)?
        {
            command = command.env("CURSOR_CONFIG_DIR", dir.to_string_lossy().into_owned());
        }
        Ok(command)
    }
    /// Validate each PATH candidate before ACP gives it any credentials, including
    /// the next candidate after an early transport exit.
    fn check_candidate<'a>(
        &'a self,
        program: &'a Path,
        spec: &'a SessionSpec,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), EngineError>> + Send + 'a>> {
        Box::pin(crate::selection::check_acp(program, spec))
    }
    /// The instance's launch arguments replaced the whole command line, `acp` included, so it is
    /// built again around them, with `--trust` where GOAT may say so ([crate::args::trusts_workspace]).
    /// Instance environment overrides must not redirect an isolated instance into another home.
    fn finish_launch_for(
        &self,
        spec: &SessionSpec,
        command: &mut LaunchCommand,
    ) -> Result<(), EngineError> {
        let instance_args = spec
            .launch()
            .map_or(&[][..], |launch| launch.args.as_slice());
        command.args = crate::args::acp_args(instance_args, crate::args::trusts_workspace(spec));
        // A session without GOAT's tools is a text generation, which the driver starts only once.
        self.trust
            .settle(&command.program, &mut command.args, spec.mcp.url.is_empty());
        if spec
            .instance
            .as_ref()
            .and_then(|instance| instance.home.as_ref())
            .is_some()
        {
            let isolated = self.launch(spec)?;
            command.env.retain(|(name, _)| name != "CURSOR_CONFIG_DIR");
            command.env.extend(isolated.env);
        }
        // The instance's Cursor credential (crate::stored_sign_in): the host's key or token stay
        // behind for another backend, and GOAT's stored browser sign-in serves an instance without a
        // key, set after the instance's own environment.
        if let Some(target) = spec.instance.as_ref() {
            let scope = crate::stored_sign_in::Scope::from_env(target, self.data_dir());
            command
                .env_remove
                .extend(scope.remove.iter().map(|name| (*name).to_owned()));
            if let Some((name, value)) = scope.child_env() {
                command.env.retain(|(n, _)| n != name);
                command.env.push((name.to_owned(), value.to_owned()));
            }
        }
        Ok(())
    }
    /// None: `cursor-agent --resume` opens the CLI's own chats (`<config>/chats`). An ACP session is
    /// kept apart from them (`<config>/acp-sessions`), so the CLI answers that it does not exist.
    fn terminal_resume(&self, _: &str, _: &RuntimeMode) -> Option<TerminalResume> {
        None
    }
    /// An older CLI ends at `--trust`; [Self::transient_open_retries] starts it again without.
    fn stderr_line(&self, line: &str) -> StderrLine {
        self.trust.stderr_line(line);
        StderrLine::Ignore
    }
    /// One more start after a failed one, for a CLI that does not know `--trust`. The driver has no
    /// narrower switch, so another start that ended early is tried twice as well. A lost session is
    /// never replaced by an empty one ([crate::args::TrustSupport::may_start_again]).
    fn transient_open_retries(&self) -> usize {
        usize::from(self.trust.may_start_again())
    }
    fn session_started(&self, _: &SessionSetup, _: bool, _: Option<&str>) {
        self.trust.opened();
    }
    fn model_write(&self, selection: &ModelSelection, setup: &SessionSetup) -> ModelWrite {
        crate::model_write::cursor_model_write(selection, setup, self.custom_models())
    }
    /// Reject the Grok executable sometimes installed under Cursor's alias.
    fn initialize_refusal(&self, init: &InitializeInfo) -> Option<String> {
        [init.agent_name.as_deref(), init.agent_title.as_deref(), init.agent_version.as_deref()]
            .into_iter().flatten().any(|s| s.to_ascii_lowercase().contains("grok"))
            .then(|| "This program is Grok Build, not the Cursor CLI. Point the Cursor provider at cursor-agent.".into())
    }
    /// Request the parameterized Cursor model picker and the child-session stream of subagents
    /// (cursor-agent turns subagents on only when the client asks: `_meta.subagents`); no unserved
    /// fs or terminal capabilities.
    fn client_capabilities_meta(&self) -> Option<Map<String, Value>> {
        json!({"parameterizedModelPicker": true, "subagents": {}})
            .as_object()
            .cloned()
    }
    /// Runtime permission policy is separate from Cursor's agent/ask interaction mode.
    fn session_mode_for(&self, _: RuntimeMode, modes: Option<&ModeState>) -> Option<String> {
        modes.filter(|m| m.has("agent")).map(|_| "agent".to_owned())
    }
    /// The CLI reports its mode twice, as a session mode and as the `mode` config option, and Plan is
    /// entered through the option. It is left the same way: `session/set_mode` returns no options, so
    /// the option would still read `plan` and the next Plan turn would be skipped as current.
    fn mode_write(&self, mode: RuntimeMode, context: &ModeContext<'_>) -> ModeWrite {
        let (choices, current) =
            goat2_engine_acp::registry::modes::mode_choices(context.modes, context.config_options);
        let offered = ModeState {
            current_mode_id: context
                .modes
                .map(|modes| modes.current_mode_id.clone())
                .or(current)
                .unwrap_or_default(),
            available: choices,
        };
        match self.session_mode_for(mode, Some(&offered)) {
            Some(target) if offered.current_mode_id != target => {
                match runtime_set_mode(&target, context) {
                    ModeWrite::Config(write) => ModeWrite::Config(write.resend_current()),
                    other => other,
                }
            }
            _ => ModeWrite::Keep,
        }
    }
    fn plan_session_mode(&self, choices: &[(String, String)]) -> Option<String> {
        goat2_engine_acp::registry::modes::plan_mode(choices)
            .or_else(|| {
                choices
                    .iter()
                    .find_map(|(id, _)| (id == "ask").then_some(id.as_str()))
            })
            .map(str::to_owned)
    }
    fn is_prompt_auth_error(&self, error: &PromptError) -> Option<String> {
        let message = error.message.to_ascii_lowercase();
        (error.code == 401
            || message.contains("401")
            || message.contains("not logged in")
            || message.contains("authentication"))
        .then(|| "Sign in with Cursor or add CURSOR_API_KEY in provider settings.".into())
    }
    fn prompt_usage_limit(
        &self,
        error: &PromptError,
        extra_secrets: &[String],
    ) -> Option<(String, Option<String>)> {
        if self.is_prompt_auth_error(error).is_some() {
            return None;
        }
        goat2_engine_acp::usage_limit::classify_prompt_usage_limit("Cursor", error, extra_secrets)
    }
    fn ext_request_action(&self, method: &str, params: &Value) -> ExtRequest {
        match method {
            "cursor/update_todos" => crate::ext::update_todos_request(params, &self.todos),
            "cursor/task" => crate::ext::task_request(params, &self.todos),
            "cursor/generate_image" => self.images.request(params, &self.todos),
            _ => crate::ext::request(method, params),
        }
    }
    /// A question asked as a permission goes to the person in every runtime mode.
    fn permission_request_action(&self, request: &Value) -> Option<ExtRequest> {
        crate::ext::permission_question(request)
    }
    fn ext_notification(&self, method: &str, params: &Value) -> Vec<FlavorEvent> {
        crate::ext::notification(method, params, &self.todos)
    }
    /// Remember each tool call's session, so a todo request (which names its tool call but no
    /// session) updates the list of the session, root or subagent, that made it. The other trackers
    /// follow the same frames.
    fn normalize_update(&self, mut params: Value) -> Value {
        self.todos.observe(&params);
        self.children.observe(&params);
        self.errors.observe(&params);
        self.edits.normalize(&mut params);
        self.images.hold(&mut params);
        params
    }
    /// The CLI ends a failed run with `end_turn` and the failure as text ([crate::error_watch]).
    fn watch_prompt_outcome(
        &self,
        session_id: &str,
        env: &AgentEnv,
    ) -> Option<Box<dyn PromptOutcomeCheck>> {
        Some(self.errors.start(session_id, env))
    }
    /// cursor-agent runs a `/skill` named anywhere in a prompt, not only at its start.
    fn defuses_untrusted_slash_commands(&self) -> bool {
        true
    }
    fn untrusted_slash_command_fallbacks(&self) -> &'static [&'static str] {
        SHIPPED_COMMANDS
    }
    fn tool_result_images_in_workspace(
        &self,
        _session_id: &str,
        workspace: Option<(&Path, &PinnedRoot)>,
        tool: &ToolState,
    ) -> Vec<Value> {
        crate::ext::generated_image(tool, workspace)
    }
    fn disposable_session_opened(&self, session_id: &str, owner: &DisposableOwner) {
        self.sessions.opened(session_id, owner);
    }
    fn disposable_session_ended(&self, session_id: &str, owner: &DisposableOwner) {
        if let Some(dirs) = self.dirs() {
            self.sessions.ended(&dirs, session_id, owner);
        }
    }
    fn remove_session(&self, removal: &SessionRemoval) -> Result<SessionRemoved, EngineError> {
        match crate::args::cursor_dirs(Some(&removal.target)) {
            Some(dirs) => crate::disposable::remove(&dirs, removal),
            None => Ok(SessionRemoved::Unsupported),
        }
    }
    /// A fresh flavor for every session the factory starts, so per-session state (the todo list,
    /// the subagents, the running prompt) never crosses sessions.
    fn with_target(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<Option<Arc<dyn AcpFlavor>>, EngineError> {
        Ok(Some(Arc::new(Self {
            binary_path: self.binary_path.clone(),
            data_dir: Arc::clone(&self.data_dir),
            custom_models: Arc::clone(&self.custom_models),
            trust: self.trust.for_session(),
            dirs: crate::args::cursor_dirs(Some(target)),
            ..Self::default()
        })))
    }
    /// Cursor's MCP calls (`rawInput: {providerIdentifier, toolName, args}`) as the driver's MCP
    /// wrapper, so approvals for GOAT's tools name their tool (crate::mcp_identity).
    fn normalize_tool_call(&self, tool: ToolState) -> ToolState {
        crate::mcp_identity::normalize(tool)
    }
    /// Cursor's task tool call (crate::subagents).
    fn extract_subagent(&self, tool: &ToolState) -> Option<SubagentUpdate> {
        self.children.extract(tool)
    }
    /// A background subagent works on after `session/prompt` answered: the turn ends when it does.
    fn defers_finalize_for_background_work(&self) -> bool {
        true
    }
    fn subagent_transcript(&self, child: &str, scrub: Scrub<'_>) -> Option<SubagentTranscript> {
        let launched = self.sessions.launched()?;
        self.children
            .transcript(&self.dirs()?, &launched, child, scrub)
    }
    /// cursor-agent reports subagent child sessions on ACP v1 (`subagent_spawned`).
    fn reports_subagent_sessions(&self) -> bool {
        true
    }
    fn extract_subagent_session_event(&self, params: &Value) -> Option<SubagentSessionEvent> {
        crate::subagents::session_event(params)
    }
}

#[cfg(test)]
#[path = "flavor_tests.rs"]
mod tests;
