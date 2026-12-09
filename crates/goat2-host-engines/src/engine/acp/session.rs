//! A registry agent's session wrapper ([OnLaunch]) and the detached-probe bookkeeping.

use super::*;

/// A registry agent's session with the launch it started from: the launch (and its temp folder
/// lease) stays until the session is dropped.
pub(super) struct OnLaunch {
    pub(super) session: Box<dyn EngineSession>,
    pub(super) _launch: Arc<RegistryAgentFactory>,
}

#[async_trait]
impl EngineSession for OnLaunch {
    fn live_capabilities(&self) -> Option<goat2_contracts::ProviderCapabilities> {
        self.session.live_capabilities()
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.session.start_turn(inputs, settings).await
    }
    fn send_gate_support(&self) -> bool {
        self.session.send_gate_support()
    }
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.session.start_turn_gated(inputs, settings, gate).await
    }
    async fn start_continuation_gated(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.session
            .start_continuation_gated(key, inputs, settings, gate)
            .await
    }
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        self.session.steer(turn_id, inputs).await
    }
    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.session.start_continuation(key, inputs, settings).await
    }
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.session.interrupt(turn_id).await
    }
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        self.session.answer_request(key, answer).await
    }
    async fn withdraw_memory(
        &self,
        replacement: Option<goat2_engine_api::Instructions>,
    ) -> Result<(), EngineError> {
        self.session.withdraw_memory(replacement).await
    }
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        self.session.set_config(settings).await
    }
    async fn read_item(&self, locator: &EngineItemLocator) -> Result<TurnItem, EngineError> {
        self.session.read_item(locator).await
    }
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        self.session.read_subagent_detail(item_id).await
    }
    fn group_rss_bytes(&self) -> Option<u64> {
        self.session.group_rss_bytes()
    }
    fn uses_os_group_rss(&self) -> bool {
        self.session.uses_os_group_rss()
    }
    fn process_group_id(&self) -> Option<i32> {
        self.session.process_group_id()
    }
    fn is_exited(&self) -> bool {
        self.session.is_exited()
    }
    async fn shutdown(&self) {
        self.session.shutdown().await
    }
}

/// A probe of one instance that went on after it asked for the person's consent.
pub(super) enum Detached {
    Running {
        abort: tokio::task::AbortHandle,
        /// What the list shows meanwhile.
        row: Box<ProviderProbeResult>,
    },
    Done {
        status: Box<Result<RegistryStatus, EngineError>>,
        usage_epoch: u64,
    },
}

/// Aborts the task unless taken.
pub(super) struct AbortOnDrop(pub(super) Option<tokio::task::AbortHandle>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}
