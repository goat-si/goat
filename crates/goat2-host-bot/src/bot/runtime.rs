//! [BotService]: the bot services behind host-core's [BotRuntime] seam. Each method calls the
//! function that was host-core's hook or bot module function, with the same arguments; host-core
//! forwards to it from the same `crate::bot::<module>::<fn>` paths it always called.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;
use goat2_contracts::pool_replica::{PoolReplica, PoolReplicaAck};
use goat2_contracts::{
    BotChatTabAction, BotId, BotProposal, BotWorkRow, CommandError, CommandValue, EngineRef,
    InputId, InputSource, LogLine, NotifyKind, PoolBrainStatus, PoolMainBot, PoolPrimaryResult,
    QueuedInput, RunId, RunOutcome, ThreadCard, ThreadId, ThreadKind,
};
use goat2_host_core::bot::runtime::{
    BoardWakeAdmit, BoardWakeTicket, BotRuntime, BotRuntimeFactory, BriefHandle, ChildLane,
    PendingBrief, RemoteLane,
};

use super::brief::HandoffContext;
use super::fast_tier::TurnTier;
use super::pool_brain::{BrainPermit, BrainRefusal, PeerFenceRefusal};
use super::pool_sync::ReplicaRefusal;
use super::pool_view::PrimarySetError;
use super::{
    BotState, alerts, attention, chat_tabs, expiry, guards, mcp, models, pool, pool_brain,
    pool_sync, pool_view, proactive, proposals, routing, waits, watchdog, work_ledger,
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
    board_wake_locks: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
}

impl BotService {
    /// The factory the facade puts in `HostOptions.bot_runtime`.
    pub const FACTORY: BotRuntimeFactory = Self::install;

    /// A fresh runtime for one host.
    pub fn install() -> Arc<dyn BotRuntime> {
        let service = Self::default();
        // This crate's unit tests write a Pool role with pool::remember_role, never take one from
        // the env they run in (a headless lane machine may set GOAT2_POOL_ROLE).
        #[cfg(test)]
        let _ = service.state.pool_role.set(None);
        Arc::new(service)
    }
}

/// Whether this host runs [BotService] (a test host may run without bot services).
pub(crate) fn installed(host: &Host) -> bool {
    host.bot_runtime()
        .as_any()
        .downcast_ref::<BotService>()
        .is_some()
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

struct BoardWakeGuard {
    prepared: Option<Box<dyn BoardWakeTicket>>,
    _lock: tokio::sync::OwnedMutexGuard<()>,
}

impl BoardWakeTicket for BoardWakeGuard {
    fn sent(self: Box<Self>, input: &InputId) {
        if let Some(prepared) = self.prepared {
            prepared.sent(input);
        }
    }
}

impl BoardWakeTicket for super::board_collab::Prepared {
    fn sent(self: Box<Self>, input: &InputId) {
        (*self).sent(input);
    }
}

#[async_trait]
impl BotRuntime for BotService {
    async fn board_wake_admit(
        &self,
        host: &Host,
        wake: &goat2_host_ports::thread_rules::BoardWake,
    ) -> BoardWakeAdmit {
        // Only a bot's conversation takes board work through a flow. Every other thread only gets its place, with no lock
        // (the actor's own request-id check keeps it one input).
        if !super::board_collab::is_bot_conversation(host, &wake.thread) {
            return super::board_collab::admit_board_wake(host, wake).await;
        }
        let lock = {
            let mut locks = self
                .board_wake_locks
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            locks.retain(|_, lock| lock.strong_count() != 0);
            match locks.get(&wake.request_id).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(tokio::sync::Mutex::new(()));
                    locks.insert(wake.request_id.clone(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        let guard = lock.lock_owned().await;
        let store = host.store().clone();
        let thread = wake.thread.clone();
        let request = wake.request_id.clone();
        let prior = tokio::task::spawn_blocking(move || store.read_after(&thread, 0).map(|lines| {
            lines.iter().any(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(input) if input.client_request_id == request))
        })).await;
        let admitted = match prior {
            Ok(Ok(true)) => BoardWakeAdmit::Deliver(None),
            Ok(Ok(false)) => super::board_collab::admit_board_wake(host, wake).await,
            _ => BoardWakeAdmit::Hold,
        };
        match admitted {
            BoardWakeAdmit::Deliver(prepared) => {
                BoardWakeAdmit::Deliver(Some(Box::new(BoardWakeGuard {
                    prepared,
                    _lock: guard,
                })))
            }
            other => other,
        }
    }

    async fn switch_hub(
        &self,
        host: &Host,
        request: crate::control_plane::SetHubRequest,
    ) -> Result<crate::control_plane::HubMutationOutcome, String> {
        super::auto_hub::switch_hub(host, request).await
    }

    async fn set_hub_voters(
        &self,
        host: &Host,
        request: crate::control_plane::SetVotersRequest,
    ) -> Result<crate::control_plane::VoterMutationOutcome, crate::control_plane::HubOpError> {
        super::auto_hub::set_voters(host, request).await
    }

    fn fleet_hub_enabled(&self, host: &Host) -> bool {
        super::auto_hub::enabled(host)
    }

    async fn fleet_hub_request(
        &self,
        host: &Host,
        peer_device_id: &str,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        super::auto_hub::receive(host, peer_device_id, request)
            .await
            .inspect_err(|reason| tracing::debug!(%reason, "Hub request declined"))
    }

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
        super::auto_hub::start(host);
        super::board_collab::start(host);
        guards::start(host);
        watchdog::start(host);
        // Before the loop reads its settings.
        proactive::migrate_defaults(host);
        proactive::start(host);
        super::cache_lifecycle::start(host);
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
        proactive::shutdown(host);
        super::cache_lifecycle::shutdown(host);
    }

    fn input_accepted(
        &self,
        host: &Host,
        card: &ThreadCard,
        input: &InputId,
        from: &InputSource,
        text: &str,
    ) {
        super::input_accepted(host, card, input, from, text);
        super::cache_lifecycle::activity(host, card);
        if card.kind == ThreadKind::Bot
            && *from == InputSource::System
            && text.starts_with(goat2_board::wake::BOARD_WAKE_TEXT_PREFIX)
        {
            super::board_collab::input_accepted(host, &card.id, input);
        }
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

    fn receive_exchange(
        &self,
        host: &Host,
        message: &goat2_host_core::bot::runtime::PeerMessage<'_>,
    ) -> Result<
        Option<Box<dyn goat2_host_core::bot::runtime::BoardWakeTicket>>,
        crate::api::SurfaceResult,
    > {
        super::board_collab::receive(host, message)
    }

    fn thread_gone(&self, host: &Host, thread: &ThreadId) {
        super::board_collab::thread_gone(host, thread)
    }

    fn work_ended(&self, host: &Host, work: &str) {
        super::board_collab::work_ended(host, work)
    }

    fn routine_fires(&self, host: &Host, task: &str, firing: &str) {
        super::board_collab::routine_fires(host, task, firing)
    }

    fn place_elsewhere(
        &self,
        host: &Host,
        thread: &ThreadId,
        run: &RunId,
        node: &str,
        correlation: &str,
    ) -> Option<goat2_host_peer::rpc::PeerExchange> {
        super::board_collab::launch_place(host, thread, run, node, correlation)
    }

    fn routine_arrives(
        &self,
        host: &Host,
        node: &str,
        caller: &ThreadId,
        task: &str,
        change: goat2_host_core::bot::runtime::RoutineChange,
        place: &goat2_host_peer::rpc::PeerExchange,
    ) {
        super::board_collab::routine_arrives(host, node, caller, task, change, place)
    }

    fn routine_is_persons(&self, host: &Host, task: &str) {
        super::board_collab::routine_is_persons(host, task)
    }

    fn routine_ran(&self, host: &Host, task: &str) {
        super::board_collab::routine_ran(host, task)
    }

    fn launch_arrives(
        &self,
        host: &Host,
        node: &str,
        caller: &ThreadId,
        correlation: &str,
        place: &goat2_host_peer::rpc::PeerExchange,
    ) -> Result<(), crate::api::SurfaceResult> {
        super::board_collab::launch_arrives(host, node, caller, correlation, place)
            .map_err(|refusal| super::board_collab::surface(&refusal))
    }

    fn approved_hand_off(
        &self,
        host: &Host,
        pending: &goat2_host_core::bot::escalation::Pending,
    ) -> Result<
        Option<Box<dyn goat2_host_core::bot::runtime::BoardWakeTicket>>,
        crate::api::SurfaceResult,
    > {
        super::board_collab::approved_hand_off(
            host,
            (&pending.sender, &pending.run),
            &pending.recipient,
            &pending.digest,
            &pending.text,
            pending.purpose,
            pending.subject.as_deref(),
        )
    }

    fn approval_refused(&self, host: &Host, digest: &str) {
        super::board_collab::approval_refused(host, digest)
    }

    async fn exchange_result(
        &self,
        host: &Host,
        node: &str,
        result: goat2_host_peer::rpc::PeerExchangeResult,
    ) -> crate::api::SurfaceResult {
        match super::board_collab::take_result(host, node, result).await {
            Ok(ack) => crate::api::SurfaceResult::ok(serde_json::json!(ack)),
            Err(refused) => refused,
        }
    }

    async fn exchange_stop(
        &self,
        host: &Host,
        node: &str,
        exchange: &str,
    ) -> crate::api::SurfaceResult {
        let ack = super::board_collab::take_stop(host, node, exchange).await;
        crate::api::SurfaceResult::ok(serde_json::json!(ack))
    }

    fn shows_exchanges(&self) -> bool {
        true
    }

    fn exchanges(&self, host: &Host, thread: &ThreadId) -> goat2_contracts::BotExchangeList {
        super::board_collab::list(host, thread)
    }

    fn exchange_page(
        &self,
        host: &Host,
        thread: &ThreadId,
        exchange: &str,
        after: Option<&str>,
    ) -> Result<goat2_contracts::BotExchangePage, crate::api::CommandError> {
        super::board_collab::read(host, thread, exchange, after)
    }

    async fn exchange_act(
        &self,
        host: &Host,
        thread: &ThreadId,
        exchange: &str,
        action: goat2_contracts::BotExchangeActionKnown,
        revision: Option<u64>,
        leg: Option<&str>,
    ) -> Result<goat2_contracts::BotExchangeSummary, crate::api::CommandError> {
        super::board_collab::act(host, thread, exchange, action, revision, leg).await
    }

    fn may_join(&self, host: &Host, run: &RunId, input: &InputId) -> bool {
        super::board_collab::may_join(host, run, input)
    }

    fn batch_len(&self, host: &Host, inputs: &[InputId]) -> usize {
        super::board_collab::batch_len(host, inputs)
    }

    fn work_started(&self, host: &Host, thread: &ThreadId, run: Option<&RunId>, work: &str) {
        super::board_collab::work_started(host, thread, run, work)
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

    fn forget_brief_record(
        &self,
        host: &Host,
        bot: &goat2_contracts::BotProfile,
    ) -> std::io::Result<()> {
        super::brief::forget_record(host, bot)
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

    fn fast_route(
        &self,
        host: &Host,
        card: &ThreadCard,
        batch: &[QueuedInput],
        briefed: bool,
        planned: Option<&goat2_contracts::ModelSelection>,
    ) -> Option<goat2_host_ports::bot::fast_route::FastPick> {
        let primary = planned.unwrap_or(&card.engine.model_selection);
        let route = super::fast_route::fast_route(host, card, batch, briefed, primary)?;
        let why = goat2_contracts::FallbackReason {
            kind: goat2_contracts::FallbackKind::FastRoute,
            default_selection: card.engine.model_selection.clone(),
            unavailable: None,
        };
        Some((route.selection, why))
    }

    fn cache_keepwarm_supported(&self, host: &Host) -> bool {
        super::cache_lifecycle::supported(host)
    }

    fn cache_keepwarm_status(
        &self,
        thread: &ThreadId,
    ) -> Option<goat2_contracts::CacheKeepWarmStatus> {
        super::cache_lifecycle::status(&self.state, thread)
    }

    fn cache_policy_changed(&self, host: &Host, bot: &goat2_contracts::BotProfile) {
        super::cache_lifecycle::policy_changed(host, bot);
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
        let bot = card_kind == ThreadKind::Bot;
        super::run_finished(host, card_kind, thread, run, outcome, last_answer);
        if bot {
            super::cache_lifecycle::run_finished(host, thread, run, outcome);
        }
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
        super::board_collab::observed(host, thread, lines);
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

    fn list_waits_for_ui(
        &self,
        host: &Host,
        bot_id: Option<&BotId>,
    ) -> Result<goat2_contracts::BotWaitsSnapshot, crate::api::CommandError> {
        waits::list_waits_for_ui(host, bot_id)
    }

    fn cancel_wait_for_ui(
        &self,
        host: &Host,
        wait_id: &str,
    ) -> Result<goat2_contracts::BotWaitCancelResult, crate::api::CommandError> {
        waits::cancel_wait_for_ui(host, wait_id)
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

    async fn confirm_own_fence(
        &self,
        host: &Host,
        fence: &goat2_host_peer::rpc::PeerBrainFence,
    ) -> Result<serde_json::Value, PeerFenceRefusal> {
        pool_brain::confirm_own_fence(host, fence).await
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

    async fn proposals_forget_creation(&self, host: &Host, bot_id: &BotId) -> Result<(), String> {
        proposals::forget_creation(host, bot_id).await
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

    async fn bot_chat_tab(
        &self,
        host: &Host,
        bot_id: &BotId,
        action: BotChatTabAction,
    ) -> CommandReply {
        chat_tabs::bot_chat_tab(host, bot_id, action).await
    }

    async fn proactive_action(
        &self,
        host: &Host,
        action: goat2_contracts::ProactiveAction,
    ) -> CommandReply {
        proactive::handle_action(host, action).await
    }

    fn proactive_status(
        &self,
        host: &Host,
    ) -> Option<std::sync::Arc<goat2_contracts::ProactiveStatusSnapshot>> {
        crate::bot::HostBots::bot_services(host)
            .proactive
            .last_status()
    }

    async fn begin_bot_write(
        &self,
        host: &Host,
    ) -> Result<goat2_host_core::bot::runtime::BotWrite, String> {
        super::auto_hub::barrier::begin(host).await
    }

    async fn claim_bot_timers(
        &self,
        host: &Host,
        claim: &mut (dyn FnMut() + Send),
        release: &mut (dyn for<'r> FnMut(&'r str) + Send),
    ) -> Result<(), String> {
        super::auto_hub::barrier::claim_timers(host, claim, release).await
    }

    async fn finish_bot_write(&self, host: &Host, seal: bool) -> Result<(), String> {
        if seal {
            super::auto_hub::barrier::flush(host).await?;
        }
        Ok(())
    }
}
