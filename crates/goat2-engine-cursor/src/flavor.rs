//! Cursor's ACP flavor. Launch and mode hooks follow the shared fx flavor.
use goat2_contracts::{EngineDriver, ProviderCapabilities, RuntimeMode};
use goat2_engine_acp::flavor::{ExtRequest, TerminalResume};
use goat2_engine_acp::items::ToolState;
use goat2_engine_acp::wire::{InitializeInfo, ModeState};
use goat2_engine_acp::{
    AcpFlavor, FlavorEvent, LaunchCommand, PromptError, SubagentSessionEvent, SubagentUpdate,
};
use goat2_engine_api::{EngineError, SessionSpec};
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
}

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
    /// The coordinator's Cursor corpus uses this flag; it has not been verified on this host.
    /// ACP applies the instance's binary and argument overrides after this hook.
    fn launch(&self, spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let mut command = LaunchCommand::new(
            self.binary_path
                .clone()
                .unwrap_or_else(|| PathBuf::from(crate::args::DEFAULT_PROGRAM)),
            ["--disable-auto-update", "acp"],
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
    /// Instance environment overrides must not redirect an isolated instance into another home.
    fn finish_launch_for(
        &self,
        spec: &SessionSpec,
        command: &mut LaunchCommand,
    ) -> Result<(), EngineError> {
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
    /// The interactive Cursor CLI can reopen an ACP session.
    fn terminal_resume(&self, session_id: &str, _: &RuntimeMode) -> Option<TerminalResume> {
        let args = vec!["--resume".into(), session_id.into()];
        Some(TerminalResume {
            display_args: args.clone(),
            args,
        })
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
            _ => crate::ext::request(method, params),
        }
    }
    fn ext_notification(&self, method: &str, params: &Value) -> Vec<FlavorEvent> {
        crate::ext::notification(method, params, &self.todos)
    }
    /// Remember each tool call's session, so a todo request (which names its tool call but no
    /// session) updates the list of the session, root or subagent, that made it.
    fn normalize_update(&self, params: Value) -> Value {
        self.todos.observe(&params);
        params
    }
    /// A fresh flavor for every session the factory starts, so per-session state (the todo list)
    /// never crosses sessions.
    fn with_target(
        &self,
        _target: &goat2_engine_api::ProviderTarget,
    ) -> Result<Option<Arc<dyn AcpFlavor>>, EngineError> {
        Ok(Some(Arc::new(Self {
            binary_path: self.binary_path.clone(),
            data_dir: Arc::clone(&self.data_dir),
            todos: crate::ext::Todos::default(),
        })))
    }
    /// Cursor's MCP calls (`rawInput: {providerIdentifier, toolName, args}`) as the driver's MCP
    /// wrapper, so approvals for GOAT's tools name their tool (crate::mcp_identity).
    fn normalize_tool_call(&self, tool: ToolState) -> ToolState {
        crate::mcp_identity::normalize(tool)
    }
    /// Cursor's task tool call (crate::subagents).
    fn extract_subagent(&self, tool: &ToolState) -> Option<SubagentUpdate> {
        crate::subagents::extract(tool)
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
