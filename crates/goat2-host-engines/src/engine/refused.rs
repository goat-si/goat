//! An engine that keeps its place in the provider list but never runs: [RefusedEngine]. The host
//! registers one in place of an engine it must not start: an SDK engine whose retired
//! `GOAT2_*_NATIVE` switch asks for the removed engine helper ([super::sdk]), or Claude when GOAT 2's
//! Claude home cannot be made private ([super::claude::claude_engine]).

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    ProviderAuthMethod, ProviderAuthState, ProviderCapabilities, ProviderProbeResult, ProviderSetup,
};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, ProbeOptions, ProbeOutcome, ProviderTarget, SendGate,
    SessionSpec, TextGenerationRequest,
};

/// Keeps the inner engine's identity (capabilities, screen identity, install setup) so the provider
/// list still shows it, offers no sign-in, and answers every probe, session, sign-in and text
/// generation with its message. Everything else answers the trait's `Unsupported` defaults.
pub struct RefusedEngine {
    inner: Arc<dyn EngineFactory>,
    message: String,
}

impl RefusedEngine {
    pub fn new(inner: Arc<dyn EngineFactory>, message: String) -> Self {
        Self { inner, message }
    }

    fn refused(&self) -> EngineError {
        EngineError::Unavailable(self.message.clone())
    }
}

#[async_trait]
impl EngineFactory for RefusedEngine {
    async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        Err(self.refused())
    }
    async fn start_gated(
        &self,
        _spec: SessionSpec,
        _gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        Err(self.refused())
    }
    fn send_gate_support(&self) -> bool {
        self.inner.send_gate_support()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }
    fn screen_approval_identity(&self) -> bool {
        self.inner.screen_approval_identity()
    }
    fn setup(&self) -> ProviderSetup {
        ProviderSetup {
            can_authenticate: false,
            ..self.inner.setup()
        }
    }
    async fn auth_methods(
        &self,
        _target: &ProviderTarget,
    ) -> Result<Vec<ProviderAuthMethod>, EngineError> {
        Err(self.refused())
    }
    async fn auth_start(
        &self,
        _target: &ProviderTarget,
        _method_id: Option<String>,
        _updates: tokio::sync::mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        Err(self.refused())
    }
    async fn generate_text(
        &self,
        _target: &ProviderTarget,
        _request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        Err(self.refused())
    }
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        Err(self.refused())
    }
    async fn probe_instance(
        &self,
        _target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        Err(self.refused())
    }
    async fn probe_instance_with(
        &self,
        _target: &ProviderTarget,
        _options: &ProbeOptions,
    ) -> Result<ProviderProbeResult, EngineError> {
        Err(self.refused())
    }
    async fn probe_instance_full(
        &self,
        _target: &ProviderTarget,
        _options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        Err(self.refused())
    }
}
