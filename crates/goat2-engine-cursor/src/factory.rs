//! Cursor factory: the shared ACP driver with the Cursor flavor for sessions, plus Cursor's own CLI
//! probe, sign-in and account usage limits.
use async_trait::async_trait;
use goat2_contracts::{
    EngineConfig, EngineRef, ProviderAuthMethod, ProviderAuthState, ProviderCapabilities,
    ProviderProbeResult, ProviderSetup, ServerProviderAuthStatus, ServerProviderState,
};
use goat2_engine_acp::{AcpEngineFactory, AcpTimeouts, AttachmentResolver};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, ProbeOptions, ProbeOutcome, ProbeUsageUpdate,
    ProviderTarget, SendGate, SessionSpec, TerminalLaunch, TextGenerationRequest,
    WorkspaceProbeResult,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::mpsc;

pub struct CursorFactory {
    inner: AcpEngineFactory,
    auth: crate::auth::CursorAuth,
    /// The program for instances whose launch names none (`GOAT2_CURSOR_BIN`).
    binary: Option<PathBuf>,
    /// The host's data dir (GOAT's stored Cursor browser sign-ins), shared with the flavor.
    data_dir: Arc<OnceLock<PathBuf>>,
}
impl CursorFactory {
    pub fn new(binary: Option<PathBuf>) -> Self {
        let flavor = crate::flavor::Cursor::new(binary.clone());
        let data_dir = Arc::clone(&flavor.data_dir);
        Self {
            inner: AcpEngineFactory::new(Arc::new(flavor)),
            auth: crate::auth::CursorAuth::new().with_shared_data_dir(Arc::clone(&data_dir)),
            binary,
            data_dir,
        }
    }
    /// The host's private data dir, where the engine helper kept GOAT's Cursor browser sign-ins
    /// (`provider-auth/<instance>/cursor.json`), so they keep working on this driver
    /// (crate::stored_sign_in). Set once; a second call is ignored.
    pub fn with_data_dir(self, data_dir: PathBuf) -> Self {
        let _ = self.data_dir.set(data_dir);
        self
    }
    fn data_dir(&self) -> Option<&Path> {
        self.data_dir.get().map(PathBuf::as_path)
    }
    /// `target` with the factory's program filled in where its launch names none, so the CLI
    /// commands the factory runs itself (probe, sign-in) use the same program as sessions.
    fn effective(&self, target: &ProviderTarget) -> ProviderTarget {
        let mut target = target.clone();
        if let Some(binary) = &self.binary {
            let launch = target.launch.get_or_insert_with(Default::default);
            if launch.binary.is_none() {
                launch.binary = Some(binary.clone());
            }
        }
        target
    }
    pub fn with_attachment_resolver(mut self, resolver: AttachmentResolver) -> Self {
        self.inner = self.inner.with_attachment_resolver(resolver);
        self
    }
    pub fn with_mcp_bridge(mut self, bridge: goat2_engine_acp::McpBridgeCommand) -> Self {
        self.inner = self.inner.with_mcp_bridge(bridge);
        self
    }
    pub fn with_timeouts(mut self, timeouts: AcpTimeouts) -> Self {
        self.inner = self.inner.with_timeouts(timeouts);
        self
    }
}
#[async_trait]
impl EngineFactory for CursorFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.inner.start(spec).await
    }
    fn send_gate_support(&self) -> bool {
        self.inner.send_gate_support()
    }
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        self.inner.start_gated(spec, gate).await
    }
    async fn fork(&self, spec: goat2_engine_api::NativeForkSpec) -> Result<EngineRef, EngineError> {
        self.inner.fork(spec).await
    }
    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        let mut launch = self.inner.terminal_resume(target, session, engine)?;
        crate::selection::pin_terminal(&mut launch, target, Path::new(&engine.cwd))?;
        Ok(launch)
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }
    fn supports_plan_mode(&self, probe: &ProviderProbeResult) -> bool {
        // As the engine helper did: a Plan turn selects the `plan` session mode `cursor-agent acp`
        // advertises (the shared driver's per-turn interaction mode, `shared_prompt.rs`
        // `apply_settings`), and the next default turn restores the mode it replaced.
        let _ = probe;
        true
    }
    fn screen_approval_identity(&self) -> bool {
        self.inner.screen_approval_identity()
    }
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        self.probe_instance(&ProviderTarget {
            instance_id: "cursor".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        })
        .await
    }
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        Ok(crate::probe::probe_with(&self.effective(target), self.data_dir()).await)
    }
    async fn probe_instance_with(
        &self,
        target: &ProviderTarget,
        options: &ProbeOptions,
    ) -> Result<ProviderProbeResult, EngineError> {
        let _ = options;
        self.probe_instance(target).await
    }
    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        let probe = self.probe_instance_with(target, options).await?;
        let usage = if probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
            ProbeUsageUpdate::Clear
        } else if probe.status == ServerProviderState::Error
            || probe.auth.login_state == Some(goat2_contracts::ProviderLoginState::Error)
        {
            ProbeUsageUpdate::Unchanged
        } else {
            crate::usage::read_usage_limits_with(
                target,
                self.data_dir(),
                &probe.checked_at,
                Duration::from_secs(6),
            )
            .await
        };
        Ok(ProbeOutcome { probe, usage })
    }
    async fn probe_workspace(
        &self,
        target: &ProviderTarget,
        cwd: &str,
    ) -> Result<WorkspaceProbeResult, EngineError> {
        self.inner.probe_workspace(target, cwd).await
    }
    fn model_route(&self, target: &ProviderTarget) -> Option<String> {
        self.inner.model_route(target)
    }
    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        self.inner.generate_text(target, request).await
    }
    fn text_completion_isolation(
        &self,
        target: &ProviderTarget,
    ) -> Option<goat2_engine_api::TextCompletionIsolation> {
        self.inner.text_completion_isolation(target)
    }
    async fn generate_text_isolated(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        self.inner.generate_text_isolated(target, request).await
    }
    fn setup(&self) -> ProviderSetup {
        ProviderSetup {
            can_authenticate: true,
            can_install: false,
            documentation_url: Some(crate::INSTALL_DOCS_URL.to_owned()),
        }
    }
    fn set_sign_in_environment_store(
        &self,
        store: Arc<dyn goat2_engine_api::SignInEnvironmentStore>,
    ) {
        self.auth.set_environment_store(store);
    }
    async fn auth_methods(
        &self,
        target: &ProviderTarget,
    ) -> Result<Vec<ProviderAuthMethod>, EngineError> {
        Ok(self.auth.methods(target))
    }
    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        self.auth
            .start(&self.effective(target), method_id, updates)
            .await
    }
    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        self.auth
            .respond(&self.effective(target), flow_id, interaction_id, response)
            .await
    }
    async fn auth_complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        self.auth
            .complete(&self.effective(target), flow_id, callback_url)
            .await
    }
    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        self.auth.cancel(&self.effective(target), flow_id).await
    }
    async fn auth_logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        self.auth
            .logout_with(&self.effective(target), self.data_dir())
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_and_capabilities_are_exposed() {
        let factory = CursorFactory::new(None);
        assert!(factory.setup().can_authenticate);
        assert!(!factory.setup().can_install);
        assert_eq!(
            factory.setup().documentation_url.as_deref(),
            Some(crate::INSTALL_DOCS_URL)
        );
        assert!(factory.send_gate_support());
        assert_eq!(factory.capabilities(), crate::capabilities::native());
    }
}
