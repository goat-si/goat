//! [EngineFactory] for the native Muse driver: what the former helper did for the
//! Muse driver, without the Node engine helper.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{EngineRef, ProviderCapabilities, ProviderProbeResult, ProviderSetup};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, NativeForkSpec, ProbeOptions, ProbeOutcome,
    ProbeUsageUpdate, ProviderTarget, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SessionSpec,
    TerminalLaunch, TextGenerationRequest, WorkspaceProbeResult, WorkspaceTrust,
};
use serde_json::Value;

use super::launch::MuseLaunch;
use crate::attachments::AttachmentResolver;

/// Starts, probes and asks native Muse sessions (`muse serve` over MSP), one process per thread.
#[derive(Clone, Default)]
pub struct MuseFactory {
    attachments: Option<AttachmentResolver>,
    workspace_trust: Option<WorkspaceTrust>,
}

impl MuseFactory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Where a thread's saved attachment files are (the host's saved-blob rule).
    pub fn with_attachment_resolver(mut self, resolver: AttachmentResolver) -> Self {
        self.attachments = Some(resolver);
        self
    }

    /// The host's workspace policy. Without it, no project skill is listed.
    pub fn with_workspace_trust(mut self, trust: WorkspaceTrust) -> Self {
        self.workspace_trust = Some(trust);
        self
    }
}

#[async_trait]
impl EngineFactory for MuseFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start_gated(spec, None).await
    }

    /// P0-01.8: GOAT's instructions reach Muse only with the first `turn/start` (the session's gate goes
    /// with the session); a gate that already refuses starts nothing.
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        if let Some(gate) = &gate {
            drop(
                gate.acquire()
                    .await
                    .map_err(|goat2_engine_api::SendRefused| {
                        EngineError::NotAllowed(SEND_REFUSED_MEMORY_WITHDRAWN.into())
                    })?,
            );
        }
        super::session::start_session(
            spec,
            gate,
            self.attachments.clone(),
            self.workspace_trust.clone(),
        )
        .await
    }

    async fn fork(&self, spec: NativeForkSpec) -> Result<EngineRef, EngineError> {
        super::fork::fork_session(spec).await
    }

    /// `muse resume <uuid>` with the serve launch and the thread's permission profile.
    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &goat2_contracts::EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        crate::terminal::muse_launch(target, session, engine)
    }

    fn capabilities(&self) -> ProviderCapabilities {
        crate::capabilities::muse()
    }

    /// Every GOAT tool approval names its target from checked sources (screen_approval.rs), as the
    /// helper's Muse engine does.
    fn screen_approval_identity(&self) -> bool {
        true
    }

    async fn checked_program(&self, target: &ProviderTarget) -> Option<std::path::PathBuf> {
        let launch = MuseLaunch::from_spec(target.launch.as_ref());
        launch.command(None, &[]).cli_candidates().next()
    }

    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        Ok(super::probe::probe(&MuseLaunch::default()).await)
    }

    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        Ok(super::probe::probe(&MuseLaunch::from_spec(target.launch.as_ref())).await)
    }

    /// The folder's skills. Its commands are the machine's.
    async fn probe_workspace(
        &self,
        target: &ProviderTarget,
        cwd: &str,
    ) -> Result<WorkspaceProbeResult, EngineError> {
        let launch = MuseLaunch::from_spec(target.launch.as_ref());
        let trust = self.workspace_trust.as_ref();
        let skills = super::skills::discover_in(&launch, Path::new(cwd), trust).await;
        Ok(WorkspaceProbeResult {
            slash_commands: None,
            slash_commands_pending: false,
            skills,
            checked_at: goat2_engine_api::now_rfc3339(),
        })
    }

    /// The probe's host also reads the subscription usage (`usage/read`). A host that observed nothing keeps
    /// what the sessions reported.
    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        _options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        let launch = MuseLaunch::from_spec(target.launch.as_ref());
        let instance_id = target.instance_id.as_str();
        let (probe, usage) = super::probe::probe_with_usage(&launch, Some(instance_id)).await;
        Ok(ProbeOutcome {
            probe,
            usage: usage.map_or(ProbeUsageUpdate::Unchanged, ProbeUsageUpdate::Snapshot),
        })
    }

    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<Value, EngineError> {
        let timeout = request.timeout;
        let launch = MuseLaunch::from_spec(target.launch.as_ref());
        tokio::time::timeout(
            timeout,
            super::text_generation::generate_text(&launch, request),
        )
        .await
        .unwrap_or_else(|_| {
            Err(EngineError::Transport(
                "muse text generation timed out.".into(),
            ))
        })
    }

    fn setup(&self) -> ProviderSetup {
        ProviderSetup {
            can_authenticate: false,
            can_install: false,
            documentation_url: None,
        }
    }
}
