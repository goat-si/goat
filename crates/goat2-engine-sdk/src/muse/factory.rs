//! [EngineFactory] for the native Muse driver: what [HelperFactory](crate::HelperFactory) does for the
//! Muse driver, without the Node engine helper.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{EngineRef, ProviderCapabilities, ProviderProbeResult, ProviderSetup};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, ProbeOptions, ProbeOutcome, ProbeUsageUpdate,
    ProviderTarget, SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SessionSpec, TerminalLaunch,
    TextGenerationRequest,
};
use serde_json::Value;

use super::launch::MuseLaunch;
use crate::attachments::AttachmentResolver;

/// Starts, probes and asks native Muse sessions (`muse serve` over MSP), one process per thread.
#[derive(Clone, Default)]
pub struct MuseFactory {
    attachments: Option<AttachmentResolver>,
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
        super::session::start_session(spec, gate, self.attachments.clone()).await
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

    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        Ok(super::probe::probe(&MuseLaunch::default()).await)
    }

    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        Ok(super::probe::probe(&MuseLaunch::from_spec(target.launch.as_ref())).await)
    }

    /// Muse's probe reports no usage limits (the helper probe has no `usage` field).
    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        _options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        Ok(ProbeOutcome {
            probe: self.probe_instance(target).await?,
            usage: ProbeUsageUpdate::Unchanged,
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
