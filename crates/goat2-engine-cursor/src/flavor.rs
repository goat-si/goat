//! Cursor's ACP flavor. Launch and mode hooks follow the shared fx flavor.
use goat2_contracts::{EngineDriver, ProviderCapabilities, RuntimeMode};
use goat2_engine_acp::flavor::{ExtRequest, TerminalResume};
use goat2_engine_acp::wire::{InitializeInfo, ModeState};
use goat2_engine_acp::{AcpFlavor, FlavorEvent, LaunchCommand, PromptError};
use goat2_engine_api::{EngineError, SessionSpec};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

#[derive(Debug, Default)]
pub struct Cursor {
    pub binary_path: Option<PathBuf>,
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
    /// The coordinator's Cursor corpus uses this flag; it has not been verified on this host.
    /// ACP applies the instance's binary and argument overrides after this hook.
    fn launch(&self, spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let mut command = LaunchCommand::new(
            self.binary_path
                .clone()
                .unwrap_or_else(|| PathBuf::from("cursor-agent")),
            ["--disable-auto-update", "acp"],
        );
        if let Some(home) = spec
            .instance
            .as_ref()
            .and_then(|instance| instance.home.as_ref())
        {
            let dir = home.join("cursor");
            if std::fs::symlink_metadata(&dir)
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
            {
                return Err(EngineError::StartFailed(
                    "Cursor private config directory is a symlink".into(),
                ));
            }
            goat2_engine_api::private_fs::create_private_dir_all(&dir).map_err(|e| {
                EngineError::StartFailed(format!(
                    "Cannot create Cursor private config directory: {e}"
                ))
            })?;
            command = command.env("CURSOR_CONFIG_DIR", dir.to_string_lossy().into_owned());
        }
        Ok(command)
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
    /// Request the parameterized Cursor model picker; no unserved fs or terminal capabilities.
    fn client_capabilities_meta(&self) -> Option<Map<String, Value>> {
        json!({"parameterizedModelPicker": true})
            .as_object()
            .cloned()
    }
    /// Runtime permission policy is separate from Cursor's agent/ask interaction mode.
    fn session_mode_for(&self, _: RuntimeMode, modes: Option<&ModeState>) -> Option<String> {
        modes.filter(|m| m.has("agent")).map(|_| "agent".to_owned())
    }
    fn is_prompt_auth_error(&self, error: &PromptError) -> Option<String> {
        let message = error.message.to_ascii_lowercase();
        (error.code == 401
            || message.contains("401")
            || message.contains("not logged in")
            || message.contains("authentication"))
        .then(|| "Sign in with Cursor or add CURSOR_API_KEY in provider settings.".into())
    }
    fn ext_request_action(&self, method: &str, params: &Value) -> ExtRequest {
        crate::ext::request(method, params)
    }
    fn ext_notification(&self, method: &str, params: &Value) -> Vec<FlavorEvent> {
        crate::ext::notification(method, params)
    }
}

#[cfg(test)]
#[path = "flavor_tests.rs"]
mod tests;
