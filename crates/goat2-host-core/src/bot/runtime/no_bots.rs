//! [NoBots]: the answers of a host with no bot services installed (test hosts only). Every hook
//! answers as it does today for a thread that is not a bot's; the bot-only surfaces refuse with
//! `not_available`. Start and shutdown still run the kernel's host-wide work in today's order.

use std::any::Any;

use async_trait::async_trait;
use goat2_contracts::pool_replica::{PoolReplica, PoolReplicaAck};
use goat2_contracts::{
    BotChatTabAction, BotId, BotProposal, CommandError, CommandValue, EngineRef, InputId,
    InputSource, LogLine, NotifyKind, PoolBrainStatus, PoolMainBot, PoolPrimaryResult, QueuedInput,
    RunId, RunOutcome, ThreadCard, ThreadId, ThreadKind,
};

use super::super::brief::HandoffContext;
use super::super::fast_tier::TurnTier;
use super::super::pool_brain::{BrainPermit, BrainRefusal, PeerFenceRefusal};
use super::super::pool_sync::ReplicaRefusal;
use super::super::pool_view::PrimarySetError;
use super::super::work_ledger::{LaneHold, RemoteLaneHold};
use super::{BotRuntime, PendingBrief};
use crate::api::{
    BotCancelWaitArgs, BotListWaitsArgs, BotNotesChangeArgs, BotNotesReadArgs, BotProposeArgs,
    BotWaitUntilArgs, Caller, CommandReply, ErrorCode, OriginReportStatus, SurfaceResult,
};
use crate::core::{ChildOutcome, Host};
use crate::engine::EngineInput;

/// The no-bot runtime (see the module docs).
#[derive(Debug, Default)]
pub struct NoBots;

const NOT_RUNNING: &str = "bot services are not running on this host";

fn refused() -> CommandError {
    CommandError {
        code: ErrorCode::Unavailable,
        reason: "not_available".into(),
        message: NOT_RUNNING.into(),
        retryable: false,
        details: None,
    }
}

fn surface_refused() -> SurfaceResult {
    SurfaceResult::err(ErrorCode::Unavailable, "not_available", NOT_RUNNING, false)
}

#[async_trait]
impl BotRuntime for NoBots {
    #[cfg(test)]
    async fn begin_bot_write(&self, host: &Host) -> Result<super::BotWrite, String> {
        let mut write = super::BotWrite::admit(host)?;
        match host.bot_admission().stall.get() {
            Some(super::Stall::Admission) => {
                host.bot_admission().stalled.notify_one();
                std::future::pending().await
            }
            Some(_) => write.protect(()),
            None => {}
        }
        Ok(write)
    }

    #[cfg(test)]
    async fn finish_bot_write(&self, host: &Host, seal: bool) -> Result<(), String> {
        if matches!(host.bot_admission().stall.get(), Some(super::Stall::Finish)) {
            host.bot_admission().stalled.notify_one();
            std::future::pending().await
        }
        if matches!(
            host.bot_admission().stall.get(),
            Some(super::Stall::Receipt)
        ) {
            return Ok(());
        }
        if matches!(host.bot_admission().stall.get(), Some(super::Stall::Busy)) {
            return if seal {
                Err("Hub writes still active".into())
            } else {
                Ok(())
            };
        }
        Err("Hub transfer runtime is unavailable".into())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn start(&self, host: &Host) {
        crate::bot::alerts::preload(host);
        crate::bot::attention::start(host);
        crate::bot::expiry::start(host);
        crate::bot::models::start(host);
        crate::bot::routing::reconcile(host);
    }

    fn shutdown(&self, host: &Host) {
        crate::bot::alerts::settle_for_shutdown(host);
        crate::bot::alerts::flush(host);
        if let Err(err) = crate::bot::attention::flush(host) {
            tracing::warn!(target: "goat2_host_core::bot", %err, "ui-state.json not written at shutdown");
        }
    }

    fn input_accepted(
        &self,
        _: &Host,
        _: &ThreadCard,
        _: &InputId,
        _: u64,
        _: &InputSource,
        _: &str,
    ) {
    }

    async fn output_allowed(&self, _: &Host, _: &ThreadId) -> Result<(), String> {
        Ok(())
    }

    fn output_still_valid(&self, _: &Host, _: &ThreadId) -> Result<(), String> {
        Ok(())
    }

    fn inputs_bound(&self, _: &Host, _: &RunId, _: &[InputId]) {}
    fn inputs_unbound(&self, _: &Host, _: &RunId, _: &[InputId]) {}
    fn inputs_dropped(&self, _: &Host, _: &RunId, _: &[InputId]) {}

    fn rotation_due(
        &self,
        _: &Host,
        _: &ThreadCard,
        _: Option<&EngineRef>,
    ) -> Option<&'static str> {
        None
    }

    fn brief_needed(&self, _: &Host, _: &ThreadCard, _: &EngineRef) -> bool {
        false
    }

    fn apply_brief(
        &self,
        _: &Host,
        _: &ThreadCard,
        _: &EngineRef,
        _: &mut [EngineInput],
        _: Option<&str>,
        _: Option<&HandoffContext>,
    ) -> Option<PendingBrief> {
        None
    }

    fn apply_restricted_brief(
        &self,
        _: &Host,
        _: &ThreadCard,
        _: &EngineRef,
        _: &mut [EngineInput],
    ) -> Option<PendingBrief> {
        None
    }

    fn forget_brief_record(
        &self,
        _: &Host,
        _: &goat2_contracts::BotProfile,
    ) -> std::io::Result<()> {
        Ok(())
    }

    fn frame_turn(
        &self,
        _: &Host,
        _: &ThreadCard,
        _: &RunId,
        _: &[QueuedInput],
        _: &mut [EngineInput],
        _: bool,
    ) -> TurnTier {
        TurnTier::Standard
    }

    fn run_finished(
        &self,
        _: &Host,
        _: ThreadKind,
        _: &ThreadId,
        _: &RunId,
        _: &RunOutcome,
        _: &str,
    ) {
    }

    fn nudge_is_stale(&self, _: &Host, _: &ThreadId, _: &RunId) -> bool {
        false
    }

    fn schedule_created(&self, _: &Host, _: &RunId) {}
    fn schedule_finished(&self, _: &Host, _: &RunId) {}
    async fn check_promise(&self, _: &Host, _: &ThreadId, _: &RunId, _: &str) {}
    fn held_results_stopped(&self, _: &Host, _: &ThreadId) {}
    fn held_results_asked(&self, _: &Host, _: &ThreadId, _: &RunId) {}
    fn withdrawn_held_wakes(&self, _: &Host, _: &ThreadId, _: &[QueuedInput]) -> Vec<InputId> {
        Vec::new()
    }
    fn held_wake_is_stale(&self, _: &Host, _: &str) -> bool {
        false
    }

    fn watch_child_report(
        &self,
        _: &Host,
        _: &ThreadId,
        _: &ChildOutcome,
        _: &str,
        _: &InputId,
        _: Option<RunId>,
    ) {
    }

    fn observed(&self, _: &Host, _: &ThreadId, _: &[LogLine]) {}

    fn may_send(&self, _: &Host, _: &RunId, _: NotifyKind) -> bool {
        true
    }

    fn sent(&self, _: &Host, _: &ThreadId, _: &RunId, _: NotifyKind, _: &str) {}

    fn claim_wake_fence(
        &self,
        _: &Host,
        _: &ThreadId,
        _: &str,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        None
    }

    fn wake_fence_valid(&self, _: &Host, _: &ThreadId) -> bool {
        true
    }

    async fn wait_until(&self, _: &Host, _: &Caller, _: BotWaitUntilArgs) -> SurfaceResult {
        surface_refused()
    }

    fn list_waits(&self, _: &Host, _: &Caller, _: BotListWaitsArgs) -> SurfaceResult {
        surface_refused()
    }

    fn cancel_wait(&self, _: &Host, _: &Caller, _: BotCancelWaitArgs) -> SurfaceResult {
        surface_refused()
    }

    fn serves_rows(&self, _: &Host) -> bool {
        false
    }

    fn work_rows(&self, _: &Host, _: &BotId) -> Vec<goat2_contracts::BotWorkRow> {
        Vec::new()
    }

    fn stall_can_stop(&self, _: &Host, _: &ThreadId, _: &RunId, _: &str) -> bool {
        false
    }

    fn stall_wait(&self, _: &Host, _: &ThreadId, _: &RunId, _: &str) -> bool {
        false
    }

    fn admit_child_start(
        &self,
        _: &Host,
        _: &ThreadId,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<LaneHold>, Box<SurfaceResult>> {
        Ok(None)
    }

    fn admit_replayed_child(
        &self,
        _: &Host,
        _: &ThreadId,
        _: &ThreadCard,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<LaneHold>, Box<SurfaceResult>> {
        Ok(None)
    }

    fn admit_remote_start(
        &self,
        _: &Host,
        _: &ThreadId,
        _: &str,
        _: &str,
        _: Option<&str>,
        _: &str,
    ) -> Result<Option<RemoteLaneHold>, Box<SurfaceResult>> {
        Ok(None)
    }

    fn remote_reported(&self, _: &Host, _: &str, _: &ThreadId, _: OriginReportStatus) {}

    fn remember_role_from_env(&self, _: &Host) {}

    fn blocks_local_main(&self, _: &Host) -> Option<&'static str> {
        None
    }

    fn output_permit(&self, _: &Host, _: &ThreadId) -> Result<Option<BrainPermit>, BrainRefusal> {
        Ok(None)
    }

    fn dispatch_fence(
        &self,
        _: &Host,
        _: &ThreadId,
    ) -> Result<Option<goat2_host_peer::rpc::PeerBrainFence>, BrainRefusal> {
        Ok(None)
    }

    async fn verify_peer_fence(
        &self,
        _: &Host,
        _: &str,
        fence: Option<&goat2_host_peer::rpc::PeerBrainFence>,
    ) -> Result<Option<goat2_host_ports::brain_deadline::BrainDeadline>, PeerFenceRefusal> {
        match fence {
            None => Ok(None),
            Some(_) => Err(PeerFenceRefusal::PoolOff),
        }
    }

    async fn receive_replica(
        &self,
        _: &Host,
        _: &str,
        _: PoolReplica,
    ) -> Result<PoolReplicaAck, ReplicaRefusal> {
        Err(ReplicaRefusal::PoolOff)
    }

    async fn fleet_hub_request(
        &self,
        _: &Host,
        _: &str,
        _: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        Err(NOT_RUNNING.into())
    }

    fn pool_main_for_clients(&self, _: &Host) -> Option<PoolMainBot> {
        None
    }

    fn pool_brain_for_clients(&self, _: &Host) -> Option<PoolBrainStatus> {
        None
    }

    async fn set_pool_primary(
        &self,
        _: &Host,
        _: Option<String>,
    ) -> Result<PoolPrimaryResult, PrimarySetError> {
        Err(PrimarySetError::Unavailable(NOT_RUNNING.into()))
    }

    async fn proposals_list(&self, _: &Host) -> Result<CommandValue, CommandError> {
        Err(refused())
    }

    async fn proposals_resolve(
        &self,
        _: &Host,
        _: &str,
        _: bool,
    ) -> Result<CommandValue, CommandError> {
        Err(refused())
    }

    async fn propose(&self, _: &Host, _: &Caller, _: BotProposeArgs) -> SurfaceResult {
        surface_refused()
    }

    async fn proposals_for_bot(
        &self,
        _: &Host,
        _: &Caller,
        _: &str,
    ) -> Result<Vec<BotProposal>, CommandError> {
        Err(refused())
    }

    async fn proposals_expire(&self, _: &Host) -> Result<(), String> {
        Ok(())
    }

    async fn proposals_forget_creation(&self, _: &Host, _: &BotId) -> Result<(), String> {
        Ok(())
    }

    async fn notes_read(&self, _: &Host, _: &Caller, _: BotNotesReadArgs) -> SurfaceResult {
        surface_refused()
    }

    async fn notes_change(&self, _: &Host, _: &Caller, _: BotNotesChangeArgs) -> SurfaceResult {
        surface_refused()
    }

    async fn bot_chat_tab(&self, _: &Host, _: &BotId, _: BotChatTabAction) -> CommandReply {
        Err(refused())
    }
}
