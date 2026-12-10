//! [BotService]: the bot services behind host-core's [BotRuntime] seam. Each method calls the
//! function that was host-core's hook or bot module function, with the same arguments; host-core
//! forwards to it from the same `crate::bot::<module>::<fn>` paths it always called.

use std::any::Any;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::pool_replica::{PoolReplica, PoolReplicaAck};
use goat2_contracts::{
    BotChatTabAction, BotId, BotProposal, BotWorkRow, CommandError, CommandValue, EngineRef,
    InputId, InputSource, LogLine, ModelSelection, NotifyKind, PoolBrainStatus, PoolMainBot,
    PoolPrimaryResult, QueuedInput, RunId, RunOutcome, ThreadCard, ThreadId, ThreadKind,
};
use goat2_host_core::bot::runtime::{
    BotRuntime, BotRuntimeFactory, BriefHandle, ChildLane, PendingBrief, RemoteLane,
};

use super::brief::HandoffContext;
use super::commands::BotChange;
use super::fast_tier::TurnTier;
use super::pool_brain::{BrainPermit, BrainRefusal, PeerFenceRefusal};
use super::pool_sync::ReplicaRefusal;
use super::pool_view::PrimarySetError;
use super::{
    BotState, alerts, attention, chat_tabs, commands, expiry, guards, mcp, models, pool,
    pool_brain, pool_sync, pool_view, proposals, routing, tools, waits, watchdog, work_ledger,
};
use crate::api::{
    BotCancelWaitArgs, BotListWaitsArgs, BotNotesChangeArgs, BotNotesReadArgs, BotProposeArgs,
    BotWaitUntilArgs, Caller, CommandReply, OriginReportStatus, SurfaceResult,
};
use crate::core::{ChildOutcome, Host};
use crate::engine::EngineInput;

/// The bot services of one host: their in-memory state, and the [BotRuntime] host-core calls.
#[derive(Debug, Default)]
pub struct BotService {
    state: BotState,
}

impl BotService {
    /// The factory the facade puts in `HostOptions.bot_runtime`.
    pub const FACTORY: BotRuntimeFactory = Self::install;

    /// A fresh runtime for one host.
    pub fn install() -> Arc<dyn BotRuntime> {
        Arc::new(Self::default())
    }
}

/// This host's bot services state. A host opened without [BotService] (a test host with no bot
/// services) has none: calling a bot service on it is a programming error.
pub(crate) fn state(host: &Host) -> &BotState {
    match host.bot_runtime().as_any().downcast_ref::<BotService>() {
        Some(service) => &service.state,
        None => panic!(
            "this host runs without goat2-host-bot's BotService (HostOptions.bot_runtime is not set)"
        ),
    }
}

impl BriefHandle for super::PendingBrief {
    fn withhold_notes_in(&mut self, input: &mut EngineInput) -> bool {
        super::PendingBrief::withhold_notes_in(self, input)
    }

    fn taken(self: Box<Self>, host: &Host) {
        super::brief_taken(host, *self)
    }

    fn clone_box(&self) -> Box<dyn BriefHandle> {
        Box::new(self.clone())
    }
}

impl ChildLane for work_ledger::LaneHold {
    fn bind(&mut self, child: &ThreadId) {
        work_ledger::LaneHold::bind(self, child)
    }

    fn sending(&mut self) {
        work_ledger::LaneHold::sending(self)
    }

    fn started(self: Box<Self>) {
        work_ledger::LaneHold::started(*self)
    }

    fn failed(self: Box<Self>) {
        work_ledger::LaneHold::failed(*self)
    }
}

impl RemoteLane for work_ledger::RemoteLaneHold {
    fn sending(&mut self, correlation_id: &str) -> Result<(), String> {
        work_ledger::RemoteLaneHold::sending(self, correlation_id)
    }

    fn started(self: Box<Self>, correlation_id: &str, thread: Option<&ThreadId>) {
        work_ledger::RemoteLaneHold::started(*self, correlation_id, thread)
    }

    fn failed(self: Box<Self>) {
        work_ledger::RemoteLaneHold::failed(*self)
    }
}

fn pending(brief: Option<super::PendingBrief>) -> Option<PendingBrief> {
    brief.map(|b| PendingBrief::new(Box::new(b)))
}

fn lane(
    hold: Result<Option<work_ledger::LaneHold>, Box<SurfaceResult>>,
) -> Result<Option<goat2_host_core::bot::work_ledger::LaneHold>, Box<SurfaceResult>> {
    hold.map(|h| h.map(|h| goat2_host_core::bot::work_ledger::LaneHold::new(Box::new(h))))
}

#[async_trait]
impl BotRuntime for BotService {
    fn as_any(&self) -> &dyn Any {
        self
    }

    /// Hook (host start): background work of the bot module, in host-core's order.
    fn start(&self, host: &Host) {
        waits::start(host);
        alerts::preload(host);
        attention::start(host);
        proposals::start(host);
        expiry::start(host);
        models::start(host);
        routing::reconcile(host);
        pool::start(host);
        guards::start(host);
        watchdog::start(host);
    }

    /// Hook (host shutdown): queued attention events and read marks reach the disk.
    fn shutdown(&self, host: &Host) {
        waits::flush(host);
        alerts::settle_for_shutdown(host);
        alerts::flush(host);
        if let Err(err) = attention::flush(host) {
            tracing::warn!(target: "goat2_host_core::bot", %err, "ui-state.json not written at shutdown");
        }
        watchdog::shutdown(host);
    }

    fn input_accepted(
        &self,
        host: &Host,
        card: &ThreadCard,
        input: &InputId,
        from: &InputSource,
        text: &str,
    ) {
        super::input_accepted(host, card, input, from, text)
    }

    async fn output_allowed(&self, host: &Host, thread: &ThreadId) -> Result<(), String> {
        super::output_allowed(host, thread).await
    }

    fn output_still_valid(&self, host: &Host, thread: &ThreadId) -> Result<(), String> {
        super::output_still_valid(host, thread)
    }

    fn inputs_bound(&self, host: &Host, run: &RunId, inputs: &[InputId]) {
        super::inputs_bound(host, run, inputs)
    }

    fn inputs_unbound(&self, host: &Host, run: &RunId, inputs: &[InputId]) {
        super::inputs_unbound(host, run, inputs)
    }

    fn inputs_dropped(&self, host: &Host, run: &RunId, inputs: &[InputId]) {
        super::inputs_dropped(host, run, inputs)
    }

    fn rotation_due(
        &self,
        host: &Host,
        card: &ThreadCard,
        session_ref: Option<&EngineRef>,
    ) -> Option<&'static str> {
        super::rotation_due(host, card, session_ref)
    }

    fn brief_needed(&self, host: &Host, card: &ThreadCard, engine_ref: &EngineRef) -> bool {
        super::brief_needed(host, card, engine_ref)
    }

    fn apply_brief(
        &self,
        host: &Host,
        card: &ThreadCard,
        engine_ref: &EngineRef,
        inputs: &mut [EngineInput],
        raw_query: Option<&str>,
        handoff: Option<&HandoffContext>,
    ) -> Option<PendingBrief> {
        pending(super::apply_brief(
            host, card, engine_ref, inputs, raw_query, handoff,
        ))
    }

    fn apply_restricted_brief(
        &self,
        host: &Host,
        card: &ThreadCard,
        engine_ref: &EngineRef,
        inputs: &mut [EngineInput],
    ) -> Option<PendingBrief> {
        pending(super::apply_restricted_brief(
            host, card, engine_ref, inputs,
        ))
    }

    fn frame_turn(
        &self,
        host: &Host,
        card: &ThreadCard,
        run: &RunId,
        batch: &[QueuedInput],
        inputs: &mut [EngineInput],
        briefed: bool,
    ) -> TurnTier {
        super::frame_turn(host, card, run, batch, inputs, briefed)
    }

    fn run_finished(
        &self,
        host: &Host,
        card_kind: ThreadKind,
        thread: &ThreadId,
        run: &RunId,
        outcome: &RunOutcome,
        last_answer: &str,
    ) {
        super::run_finished(host, card_kind, thread, run, outcome, last_answer)
    }

    fn nudge_is_stale(&self, host: &Host, thread: &ThreadId, run: &RunId) -> bool {
        guards::nudge_is_stale(host, thread, run)
    }

    fn schedule_created(&self, host: &Host, run: &RunId) {
        guards::schedule_created(host, run)
    }

    fn schedule_finished(&self, host: &Host, run: &RunId) {
        guards::schedule_finished(host, run)
    }

    async fn check_promise(&self, host: &Host, thread: &ThreadId, run: &RunId, answer: &str) {
        guards::check_promise(host, thread, run, answer).await
    }

    fn child_reports_answered_by_thread(&self, host: &Host, thread: &ThreadId) {
        guards::child_reports_answered_by_thread(host, thread)
    }

    fn child_reports_stopped(&self, host: &Host, run: &RunId) {
        guards::child_reports_stopped(host, run)
    }

    fn watch_child_report(
        &self,
        host: &Host,
        thread: &ThreadId,
        outcome: &ChildOutcome,
        title: &str,
        input: &InputId,
        run: Option<RunId>,
    ) {
        guards::watch_child_report(host, thread, outcome, title, input, run)
    }

    fn observed(&self, host: &Host, thread: &ThreadId, lines: &[LogLine]) {
        guards::observed(host, thread, lines)
    }

    fn may_send(&self, host: &Host, run: &RunId, kind: NotifyKind) -> bool {
        guards::may_send(host, run, kind)
    }

    fn sent(&self, host: &Host, run: &RunId, kind: NotifyKind, text: &str) {
        guards::sent(host, run, kind, text)
    }

    fn claim_wake_fence(
        &self,
        host: &Host,
        thread: &ThreadId,
        request: &str,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        waits::claim_wake_fence(host, thread, request)
    }

    fn wake_fence_valid(&self, host: &Host, thread: &ThreadId) -> bool {
        waits::wake_fence_valid(host, thread)
    }

    async fn wait_until(
        &self,
        host: &Host,
        caller: &Caller,
        args: BotWaitUntilArgs,
    ) -> SurfaceResult {
        waits::wait_until(host, caller, args).await
    }

    fn list_waits(&self, host: &Host, caller: &Caller, args: BotListWaitsArgs) -> SurfaceResult {
        waits::list_waits(host, caller, args)
    }

    fn cancel_wait(&self, host: &Host, caller: &Caller, args: BotCancelWaitArgs) -> SurfaceResult {
        waits::cancel_wait(host, caller, args)
    }

    fn tool_refusal(&self, host: &Host, card: &ThreadCard) -> Option<String> {
        tools::refusal(host, card)
    }

    fn narrowed_reason(&self, host: &Host, thread: &ThreadId) -> Option<String> {
        tools::narrowed_reason(host, thread)
    }

    fn serves_rows(&self, host: &Host) -> bool {
        watchdog::serves_rows(host)
    }

    fn work_rows(&self, host: &Host, bot_id: &BotId) -> Vec<BotWorkRow> {
        watchdog::work_rows(host, bot_id)
    }

    fn stall_can_stop(
        &self,
        host: &Host,
        thread: &ThreadId,
        run_id: &RunId,
        last_activity_at: &str,
    ) -> bool {
        watchdog::stall_can_stop(host, thread, run_id, last_activity_at)
    }

    fn stall_wait(
        &self,
        host: &Host,
        thread: &ThreadId,
        run_id: &RunId,
        last_activity_at: &str,
    ) -> bool {
        watchdog::stall_wait(host, thread, run_id, last_activity_at)
    }

    fn admit_child_start(
        &self,
        host: &Host,
        caller_thread: &ThreadId,
        title: &str,
        task: &str,
        client_request_id: Option<&str>,
    ) -> Result<Option<goat2_host_core::bot::work_ledger::LaneHold>, Box<SurfaceResult>> {
        lane(work_ledger::admit_child_start(
            host,
            caller_thread,
            title,
            task,
            client_request_id,
        ))
    }

    fn admit_replayed_child(
        &self,
        host: &Host,
        caller_thread: &ThreadId,
        child: &ThreadCard,
        task: &str,
        client_request_id: Option<&str>,
    ) -> Result<Option<goat2_host_core::bot::work_ledger::LaneHold>, Box<SurfaceResult>> {
        lane(work_ledger::admit_replayed_child(
            host,
            caller_thread,
            child,
            task,
            client_request_id,
        ))
    }

    fn admit_remote_start(
        &self,
        host: &Host,
        caller_thread: &ThreadId,
        title: &str,
        task: &str,
        client_request_id: Option<&str>,
        remote_host: &str,
    ) -> Result<Option<goat2_host_core::bot::work_ledger::RemoteLaneHold>, Box<SurfaceResult>> {
        work_ledger::admit_remote_start(
            host,
            caller_thread,
            title,
            task,
            client_request_id,
            remote_host,
        )
        .map(|h| h.map(|h| goat2_host_core::bot::work_ledger::RemoteLaneHold::new(Box::new(h))))
    }

    fn remote_reported(
        &self,
        host: &Host,
        correlation_id: &str,
        remote_thread: &ThreadId,
        status: OriginReportStatus,
    ) {
        work_ledger::remote_reported(host, correlation_id, remote_thread, status)
    }

    fn remember_role_from_env(&self, host: &Host) {
        pool::remember_role_from_env(host)
    }

    fn blocks_local_main(&self, host: &Host) -> Option<&'static str> {
        pool::blocks_local_main(host)
    }

    fn output_permit(
        &self,
        host: &Host,
        thread: &ThreadId,
    ) -> Result<Option<BrainPermit>, BrainRefusal> {
        pool_brain::output_permit(host, thread)
    }

    fn dispatch_fence(
        &self,
        host: &Host,
        thread: &ThreadId,
    ) -> Result<Option<goat2_host_peer::rpc::PeerBrainFence>, BrainRefusal> {
        pool_brain::dispatch_fence(host, thread)
    }

    async fn verify_peer_fence(
        &self,
        host: &Host,
        peer: &str,
        fence: Option<&goat2_host_peer::rpc::PeerBrainFence>,
    ) -> Result<Option<goat2_host_ports::brain_deadline::BrainDeadline>, PeerFenceRefusal> {
        pool_brain::verify_peer_fence(host, peer, fence).await
    }

    async fn receive_replica(
        &self,
        host: &Host,
        peer: &str,
        replica: PoolReplica,
    ) -> Result<PoolReplicaAck, ReplicaRefusal> {
        pool_sync::receive(host, peer, replica).await
    }

    fn pool_main_for_clients(&self, host: &Host) -> Option<PoolMainBot> {
        pool_view::for_clients(host)
    }

    fn pool_brain_for_clients(&self, host: &Host) -> Option<PoolBrainStatus> {
        pool_view::brain_for_clients(host)
    }

    async fn set_pool_primary(
        &self,
        host: &Host,
        machine: Option<String>,
    ) -> Result<PoolPrimaryResult, PrimarySetError> {
        pool_view::set_primary(host, machine).await
    }

    async fn proposals_list(&self, host: &Host) -> Result<CommandValue, CommandError> {
        proposals::list(host).await
    }

    async fn proposals_resolve(
        &self,
        host: &Host,
        id: &str,
        accept: bool,
    ) -> Result<CommandValue, CommandError> {
        proposals::resolve(host, id, accept).await
    }

    async fn propose(&self, host: &Host, caller: &Caller, args: BotProposeArgs) -> SurfaceResult {
        proposals::propose(host, caller, args).await
    }

    async fn proposals_for_bot(
        &self,
        host: &Host,
        caller: &Caller,
        key: &str,
    ) -> Result<Vec<BotProposal>, CommandError> {
        proposals::list_for_bot(host, caller, key).await
    }

    async fn proposals_expire(&self, host: &Host) -> Result<(), String> {
        proposals::expire(host).await
    }

    async fn notes_read(
        &self,
        host: &Host,
        caller: &Caller,
        args: BotNotesReadArgs,
    ) -> SurfaceResult {
        mcp::notes_read(host, caller, args).await
    }

    async fn notes_change(
        &self,
        host: &Host,
        caller: &Caller,
        args: BotNotesChangeArgs,
    ) -> SurfaceResult {
        mcp::notes_change(host, caller, args).await
    }

    async fn apply_bot_model_selection(
        &self,
        host: &Host,
        thread_id: &ThreadId,
        selection: &ModelSelection,
    ) -> Result<ModelSelection, CommandError> {
        commands::apply_bot_model_selection(host, thread_id, selection).await
    }

    async fn update_bot_with_memory_isolation(
        &self,
        host: &Host,
        bot_id: &BotId,
        change: BotChange,
        exclude_shared_memory: Option<bool>,
    ) -> CommandReply {
        commands::update_bot_with_memory_isolation(host, bot_id, change, exclude_shared_memory)
            .await
    }

    async fn archive_bot(&self, host: &Host, bot_id: &BotId) -> CommandReply {
        commands::archive_bot(host, bot_id).await
    }

    async fn restore_bot(&self, host: &Host, bot_id: &BotId) -> CommandReply {
        commands::restore_bot(host, bot_id).await
    }

    async fn delete_bot(&self, host: &Host, bot_id: &BotId) -> CommandReply {
        commands::delete_bot(host, bot_id).await
    }

    async fn list_bot_notes(&self, host: &Host, bot_id: &BotId) -> CommandReply {
        commands::list_bot_notes(host, bot_id).await
    }

    async fn write_bot_notes(
        &self,
        host: &Host,
        bot_id: &BotId,
        text: String,
        expected_revision: Option<String>,
    ) -> CommandReply {
        commands::write_bot_notes(host, bot_id, text, expected_revision).await
    }

    async fn bot_chat_tab(
        &self,
        host: &Host,
        bot_id: &BotId,
        action: BotChatTabAction,
    ) -> CommandReply {
        chat_tabs::bot_chat_tab(host, bot_id, action).await
    }
}
