//! B-08: the factory a fenced thread's engine starts with. A thread fenced with
//! [goat2_contracts::bot_api::ExecutionFence::BotApiConfined] (an external bot API turn without the owner grant) starts only
//! through [EngineFactory::start_bot_api_confined], with no MCP servers, no skills, no native
//! subagents, approval-required and only the confined instructions; an engine that cannot run
//! without tools refuses before anything starts. It never takes a warmed process and never
//! offers the memory send gate (a confined session carries no memory).

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::RuntimeMode;
use goat2_contracts::bot_api::{BOT_API_CONFINED_INSTRUCTIONS, BOT_API_ENGINE_UNSUPPORTED};

use crate::engine::{
    EngineError, EngineFactory, EngineHandle, Instructions, ProviderTarget, SessionSkills,
    SessionSpec,
};

impl super::Providers {
    /// [Self::factory_for_start] for the thread `card`. A thread an external bot API call started
    /// gets [ApiGateFactory] (its stamp is checked again at the launch itself), and a confined one
    /// also [ConfinedFactory] around that.
    pub fn start_factory(
        &self,
        instance_id: &str,
        card: Option<goat2_contracts::ThreadCard>,
    ) -> Result<(Arc<dyn EngineFactory>, ProviderTarget, String), String> {
        let (factory, target, driver) = self.factory_for_start(instance_id)?;
        let Some(card) =
            card.filter(|c| c.bot_api_origin.is_some() || c.execution_fence.is_confined())
        else {
            return Ok((factory, target, driver));
        };
        let confined = card.execution_fence.is_confined();
        let gated: Arc<dyn EngineFactory> = Arc::new(ApiGateFactory {
            inner: factory,
            data_dir: self.data_dir.clone(),
            card,
        });
        if confined {
            return Ok((Arc::new(ConfinedFactory::new(gated)), target, driver));
        }
        Ok((gated, target, driver))
    }
}

/// Checks an API thread's stamp (key generation and owner grant) at the launch itself, so a key
/// replaced or a grant withdrawn while the session was being prepared starts nothing. Never hands
/// out a warmed process (it would start without this check).
pub struct ApiGateFactory {
    inner: Arc<dyn EngineFactory>,
    data_dir: std::path::PathBuf,
    card: goat2_contracts::ThreadCard,
}

impl ApiGateFactory {
    fn refusal(&self) -> Result<(), EngineError> {
        match goat2_host_gateway::gateway::bot_api::run_refusal(&self.data_dir, &self.card) {
            Some(why) => Err(EngineError::NotAllowed(why)),
            None => Ok(()),
        }
    }
}

#[async_trait]
impl EngineFactory for ApiGateFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.refusal()?;
        self.inner.start(spec).await
    }

    fn send_gate_support(&self) -> bool {
        self.inner.send_gate_support()
    }

    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn crate::engine::SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        self.refusal()?;
        self.inner.start_gated(spec, gate).await
    }

    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        self.inner.capabilities()
    }

    fn supports_plan_mode(&self, probe: &goat2_contracts::ProviderProbeResult) -> bool {
        self.inner.supports_plan_mode(probe)
    }

    fn supports_plan_mode_for(
        &self,
        instance_id: &str,
        probe: &goat2_contracts::ProviderProbeResult,
    ) -> bool {
        self.inner.supports_plan_mode_for(instance_id, probe)
    }

    fn screen_approval_identity(&self) -> bool {
        self.inner.screen_approval_identity()
    }

    fn vault_fence_support(
        &self,
        target: &ProviderTarget,
    ) -> goat2_engine_api::vault_fence::VaultFenceSupport {
        self.inner.vault_fence_support(target)
    }

    fn account_files(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_engine_api::vault_fence::AccountFiles, String> {
        self.inner.account_files(target)
    }

    fn supports_bot_api_confinement(&self) -> bool {
        self.inner.supports_bot_api_confinement()
    }

    async fn start_bot_api_confined(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.refusal()?;
        self.inner.start_bot_api_confined(spec).await
    }
}

/// Starts every session of its thread as a bot API confined session.
pub struct ConfinedFactory {
    inner: Arc<dyn EngineFactory>,
}

impl ConfinedFactory {
    pub fn new(inner: Arc<dyn EngineFactory>) -> Self {
        Self { inner }
    }
}

/// What a confined session may carry: the host's spec with every tool source removed.
pub fn confine(mut spec: SessionSpec) -> SessionSpec {
    spec.external_mcp_servers.clear();
    spec.mcp.url.clear();
    spec.mcp.bearer_token.clear();
    spec.skills = SessionSkills::default();
    spec.native_subagent_limit = Some(0);
    spec.engine.runtime_mode = RuntimeMode::ApprovalRequired;
    spec.instructions = Some(Instructions {
        append_system_prompt: Some(BOT_API_CONFINED_INSTRUCTIONS.to_owned()),
        first_message_preamble: None,
    });
    spec
}

#[async_trait]
impl EngineFactory for ConfinedFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        if !self.inner.supports_bot_api_confinement() {
            return Err(EngineError::NotAllowed(
                BOT_API_ENGINE_UNSUPPORTED.to_owned(),
            ));
        }
        self.inner.start_bot_api_confined(confine(spec)).await
    }

    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        self.inner.capabilities()
    }

    fn supports_bot_api_confinement(&self) -> bool {
        self.inner.supports_bot_api_confinement()
    }

    async fn start_bot_api_confined(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.start(spec).await
    }

    /// It never has full access and still runs the same program with the same homes.
    fn account_files(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_engine_api::vault_fence::AccountFiles, String> {
        self.inner.account_files(target)
    }
}

#[cfg(test)]
#[path = "bot_api_confined_tests.rs"]
mod tests;
