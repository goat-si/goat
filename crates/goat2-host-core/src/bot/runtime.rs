//! The bot runtime seam (docs/design/adr-host-core-upward-mcp-bot-split.md, Wave B S3).
//! Services in `goat2-host-bot` are called through [BotRuntime] installed via `HostOptions.bot_runtime`.
//! `NoBots` (tests only) serves non-bot threads when no bot runtime is installed.

use std::any::Any;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::pool_replica::{PoolReplica, PoolReplicaAck};
use goat2_contracts::{
    BotChatTabAction, BotId, BotProfile, BotProposal, CacheKeepWarmStatus, CommandError,
    CommandValue, EngineRef, InputId, InputSource, LogLine, ModelSelection, NotifyKind,
    PoolBrainStatus, PoolMainBot, PoolPrimaryResult, ProactiveAction, ProactiveStatusSnapshot,
    QueuedInput, RunId, RunOutcome, ThreadCard, ThreadId, ThreadKind,
};
use goat2_host_ports::bot::fast_route::FastPick;

use super::brief::HandoffContext;
use super::fast_tier::TurnTier;
use super::pool_brain::{BrainPermit, BrainRefusal, PeerFenceRefusal};
use super::pool_sync::ReplicaRefusal;
use super::pool_view::PrimarySetError;
use super::work_ledger::{LaneHold, RemoteLaneHold};
use crate::api::{
    BotCancelWaitArgs, BotListWaitsArgs, BotNotesChangeArgs, BotNotesReadArgs, BotProposeArgs,
    BotWaitUntilArgs, Caller, CommandReply, OriginReportStatus, SurfaceResult,
};
use crate::core::{ChildOutcome, Host};
use crate::engine::EngineInput;

/// Prefix of the key a bot's result comes back to the asking thread under. The thread takes each such key once, also after
/// a restart.
pub const EXCHANGE_RETURN_KEY: &str = "exchange-return:";

/// Builds one host's bot runtime (`HostOptions.bot_runtime`): every `Host::open` gets its own.
pub type BotRuntimeFactory = fn() -> Arc<dyn BotRuntime>;

pub use goat2_host_ports::thread_rules::{BoardWakeAdmit, BoardWakeTicket};

/// The bot services host-core calls (see the module docs). Implemented by
/// `goat2_host_bot::BotService`.
/// A message an agent on another machine sent to a thread here.
pub struct PeerMessage<'a> {
    pub node: &'a str,
    /// The machine's name.
    pub name: &'a str,
    pub from_thread: &'a ThreadId,
    pub to_thread: &'a ThreadId,
    /// The key of the input it becomes.
    pub key: &'a str,
    pub text: &'a str,
    /// Its place in a bot-to-bot exchange. None: that machine does not keep the count.
    pub exchange: Option<&'a goat2_host_peer::rpc::PeerExchange>,
}

/// What an agent does to a routine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutineChange {
    Created,
    /// It fires at other times from now on.
    Schedule,
    /// Anything else, such as its text or whether it is on.
    Other,
    RunNow,
}

fn no_exchanges() -> crate::api::SurfaceResult {
    crate::api::SurfaceResult::err(
        crate::api::ErrorCode::FailedPrecondition,
        "not_available",
        "bots are not enabled on this host",
        false,
    )
}

#[async_trait]
pub trait BotRuntime: Send + Sync + 'static {
    /// Admit board work before it enters the target actor.
    async fn board_wake_admit(
        &self,
        _host: &Host,
        _wake: &goat2_host_ports::thread_rules::BoardWake,
    ) -> BoardWakeAdmit {
        BoardWakeAdmit::Deliver(None)
    }

    /// The implementing value, for the runtime's own state.
    fn as_any(&self) -> &dyn Any;

    // Lifecycle and the actor's turn hooks (crate::bot::{start, shutdown, ...}).
    fn start(&self, host: &Host);
    fn shutdown(&self, host: &Host);
    fn input_accepted(
        &self,
        host: &Host,
        card: &ThreadCard,
        input: &InputId,
        from: &InputSource,
        text: &str,
    );
    async fn output_allowed(&self, host: &Host, thread: &ThreadId) -> Result<(), String>;
    fn output_still_valid(&self, host: &Host, thread: &ThreadId) -> Result<(), String>;
    fn inputs_bound(&self, host: &Host, run: &RunId, inputs: &[InputId]);
    fn inputs_unbound(&self, host: &Host, run: &RunId, inputs: &[InputId]);
    fn inputs_dropped(&self, host: &Host, run: &RunId, inputs: &[InputId]);
    /// A message of another machine is about to enter a thread here. The ticket is told which input it became. Err: refused.
    #[allow(clippy::result_large_err)] // reason: the caller API returns the shared surface envelope
    fn receive_exchange(
        &self,
        _: &Host,
        _: &PeerMessage<'_>,
    ) -> Result<Option<Box<dyn BoardWakeTicket>>, crate::api::SurfaceResult> {
        Ok(None)
    }
    /// The conversation `thread` was deleted.
    fn thread_gone(&self, _: &Host, _thread: &ThreadId) {}
    /// `work` of [Self::work_started] wakes nobody any more.
    fn work_ended(&self, _: &Host, _work: &str) {}
    /// The routine `task` is about to fire as the input with the key `firing`.
    fn routine_fires(&self, _: &Host, _task: &str, _firing: &str) {}
    /// The place in a bot-to-bot exchange that travels with what `run` of `thread` starts on the machine `node`.
    fn place_elsewhere(
        &self,
        _: &Host,
        _thread: &ThreadId,
        _run: &RunId,
        _node: &str,
        _correlation: &str,
    ) -> Option<goat2_host_peer::rpc::PeerExchange> {
        None
    }
    /// An agent on the machine `node` launches a thread here. Err: refused, nothing is made.
    #[allow(clippy::result_large_err)] // reason: the caller API returns the shared surface envelope
    fn launch_arrives(
        &self,
        _: &Host,
        _node: &str,
        _caller: &ThreadId,
        _correlation: &str,
        _: &goat2_host_peer::rpc::PeerExchange,
    ) -> Result<(), crate::api::SurfaceResult> {
        Ok(())
    }
    /// An agent on the machine `node` set up, changed or is about to start the routine `task` here.
    fn routine_arrives(
        &self,
        _: &Host,
        _node: &str,
        _caller: &ThreadId,
        _task: &str,
        _: RoutineChange,
        _: &goat2_host_peer::rpc::PeerExchange,
    ) {
    }
    /// The person changed the routine `task` in Settings.
    fn routine_is_persons(&self, _: &Host, _task: &str) {}
    /// The call of such an agent to start the routine `task` now is over.
    fn routine_ran(&self, _: &Host, _task: &str) {}
    /// The person approved a message between bots. The ticket is told which input it became. Err: refused.
    #[allow(clippy::result_large_err)] // reason: the caller API returns the shared surface envelope
    fn approved_hand_off(
        &self,
        _: &Host,
        _: &super::escalation::Pending,
    ) -> Result<Option<Box<dyn BoardWakeTicket>>, crate::api::SurfaceResult> {
        Ok(None)
    }
    /// The person said no to the message `digest`, or did not answer in time.
    fn approval_refused(&self, _: &Host, _digest: &str) {}
    /// The machine `node` says how a request ended that this one sent it.
    async fn exchange_result(
        &self,
        _: &Host,
        _node: &str,
        _: goat2_host_peer::rpc::PeerExchangeResult,
    ) -> crate::api::SurfaceResult {
        no_exchanges()
    }
    /// The machine `node` stops the part of an exchange that it passed to this one.
    async fn exchange_stop(
        &self,
        _: &Host,
        _node: &str,
        _exchange: &str,
    ) -> crate::api::SurfaceResult {
        no_exchanges()
    }
    /// Whether this host shows bot-to-bot exchanges ([goat2_contracts::BOT_EXCHANGES_CAPABILITY]).
    fn shows_exchanges(&self) -> bool {
        false
    }
    /// The bot-to-bot exchanges whose card is in `thread`.
    fn exchanges(&self, _: &Host, _: &ThreadId) -> goat2_contracts::BotExchangeList {
        goat2_contracts::BotExchangeList::default()
    }
    #[allow(clippy::result_large_err)] // reason: wire command error envelope
    fn exchange_page(
        &self,
        _: &Host,
        _: &ThreadId,
        _: &str,
        _: Option<&str>,
    ) -> Result<goat2_contracts::BotExchangePage, crate::api::CommandError> {
        Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "bots are not enabled on this host",
        ))
    }
    async fn exchange_act(
        &self,
        _: &Host,
        _: &ThreadId,
        _: &str,
        _: goat2_contracts::BotExchangeActionKnown,
        _: Option<u64>,
        _leg: Option<&str>,
    ) -> Result<goat2_contracts::BotExchangeSummary, crate::api::CommandError> {
        Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "bots are not enabled on this host",
        ))
    }
    /// Whether the queued `input` may go into the turn of `run`. If not, it waits for a run of its own.
    fn may_join(&self, host: &Host, run: &RunId, input: &InputId) -> bool;
    /// How many of the queued `inputs`, from the first, may share a run.
    fn batch_len(&self, host: &Host, inputs: &[InputId]) -> usize;
    /// `work` will wake `thread` later. `run` set it up, or a person did (None).
    fn work_started(&self, host: &Host, thread: &ThreadId, run: Option<&RunId>, work: &str);
    fn rotation_due(
        &self,
        host: &Host,
        card: &ThreadCard,
        session_ref: Option<&EngineRef>,
    ) -> Option<&'static str>;
    fn brief_needed(&self, host: &Host, card: &ThreadCard, engine_ref: &EngineRef) -> bool;
    fn apply_brief(
        &self,
        host: &Host,
        card: &ThreadCard,
        engine_ref: &EngineRef,
        inputs: &mut [EngineInput],
        raw_query: Option<&str>,
        handoff: Option<&HandoffContext>,
    ) -> Option<PendingBrief>;
    fn apply_restricted_brief(
        &self,
        host: &Host,
        card: &ThreadCard,
        engine_ref: &EngineRef,
        inputs: &mut [EngineInput],
    ) -> Option<PendingBrief>;
    /// Forgets the brief the bot's session got, so its next message starts a fresh, briefed
    /// session.
    fn forget_brief_record(
        &self,
        host: &Host,
        bot: &goat2_contracts::BotProfile,
    ) -> std::io::Result<()>;
    fn frame_turn(
        &self,
        host: &Host,
        card: &ThreadCard,
        run: &RunId,
        batch: &[QueuedInput],
        inputs: &mut [EngineInput],
        briefed: bool,
    ) -> TurnTier;
    /// B-13 opt-in fast route of the turn about to start; None keeps `planned` (or the card's).
    fn fast_route(
        &self,
        _host: &Host,
        _card: &ThreadCard,
        _batch: &[QueuedInput],
        _briefed: bool,
        _planned: Option<&ModelSelection>,
    ) -> Option<FastPick> {
        None
    }
    /// B-13: an engine of this host serves cache keepwarm and expiry compaction.
    fn cache_keepwarm_supported(&self, _host: &Host) -> bool {
        false
    }
    /// B-13 wire-only `ThreadCard.cacheKeepWarm` of a bot thread.
    fn cache_keepwarm_status(&self, _thread: &ThreadId) -> Option<CacheKeepWarmStatus> {
        None
    }
    /// B-13: `update_bot.cachePolicy` changed.
    fn cache_policy_changed(&self, _host: &Host, _bot: &BotProfile) {}
    fn run_finished(
        &self,
        host: &Host,
        card_kind: ThreadKind,
        thread: &ThreadId,
        run: &RunId,
        outcome: &RunOutcome,
        last_answer: &str,
    );

    // Receipt guards (crate::bot::guards).
    fn nudge_is_stale(&self, host: &Host, thread: &ThreadId, run: &RunId) -> bool;
    fn schedule_created(&self, host: &Host, run: &RunId);
    fn schedule_finished(&self, host: &Host, run: &RunId);
    async fn check_promise(&self, host: &Host, thread: &ThreadId, run: &RunId, answer: &str);
    fn child_reports_answered_by_thread(&self, host: &Host, thread: &ThreadId);
    fn child_reports_stopped(&self, host: &Host, run: &RunId);
    fn watch_child_report(
        &self,
        host: &Host,
        thread: &ThreadId,
        outcome: &ChildOutcome,
        title: &str,
        input: &InputId,
        run: Option<RunId>,
    );
    fn observed(&self, host: &Host, thread: &ThreadId, lines: &[LogLine]);
    fn may_send(&self, host: &Host, run: &RunId, kind: NotifyKind) -> bool;
    fn sent(&self, host: &Host, run: &RunId, kind: NotifyKind, text: &str);

    // Waits (crate::bot::waits).
    fn claim_wake_fence(
        &self,
        host: &Host,
        thread: &ThreadId,
        request: &str,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>>;
    fn wake_fence_valid(&self, host: &Host, thread: &ThreadId) -> bool;
    async fn wait_until(
        &self,
        host: &Host,
        caller: &Caller,
        args: BotWaitUntilArgs,
    ) -> SurfaceResult;
    fn list_waits(&self, host: &Host, caller: &Caller, args: BotListWaitsArgs) -> SurfaceResult;
    fn cancel_wait(&self, host: &Host, caller: &Caller, args: BotCancelWaitArgs) -> SurfaceResult;
    #[allow(clippy::result_large_err)] // reason: wire command error envelope
    fn list_waits_for_ui(
        &self,
        _: &Host,
        _: Option<&BotId>,
    ) -> Result<goat2_contracts::BotWaitsSnapshot, crate::api::CommandError> {
        Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "bots are not enabled on this host",
        ))
    }
    #[allow(clippy::result_large_err)] // reason: wire command error envelope
    fn cancel_wait_for_ui(
        &self,
        _: &Host,
        _: &str,
    ) -> Result<goat2_contracts::BotWaitCancelResult, crate::api::CommandError> {
        Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "bots are not enabled on this host",
        ))
    }

    // The work ledger and its watchdog (crate::bot::{work_ledger, watchdog}).
    fn serves_rows(&self, host: &Host) -> bool;
    fn work_rows(&self, host: &Host, bot_id: &BotId) -> Vec<goat2_contracts::BotWorkRow>;
    fn stall_can_stop(
        &self,
        host: &Host,
        thread: &ThreadId,
        run_id: &RunId,
        last_activity_at: &str,
    ) -> bool;
    fn stall_wait(
        &self,
        host: &Host,
        thread: &ThreadId,
        run_id: &RunId,
        last_activity_at: &str,
    ) -> bool;
    fn admit_child_start(
        &self,
        host: &Host,
        caller_thread: &ThreadId,
        title: &str,
        task: &str,
        client_request_id: Option<&str>,
    ) -> Result<Option<LaneHold>, Box<SurfaceResult>>;
    fn admit_replayed_child(
        &self,
        host: &Host,
        caller_thread: &ThreadId,
        child: &ThreadCard,
        task: &str,
        client_request_id: Option<&str>,
    ) -> Result<Option<LaneHold>, Box<SurfaceResult>>;
    fn admit_remote_start(
        &self,
        host: &Host,
        caller_thread: &ThreadId,
        title: &str,
        task: &str,
        client_request_id: Option<&str>,
        remote_host: &str,
    ) -> Result<Option<RemoteLaneHold>, Box<SurfaceResult>>;
    fn remote_reported(
        &self,
        host: &Host,
        correlation_id: &str,
        remote_thread: &ThreadId,
        status: OriginReportStatus,
    );

    // The Pool (crate::bot::{pool, pool_brain, pool_sync, pool_view}).
    fn remember_role_from_env(&self, host: &Host);
    fn blocks_local_main(&self, host: &Host) -> Option<&'static str>;
    fn output_permit(
        &self,
        host: &Host,
        thread: &ThreadId,
    ) -> Result<Option<BrainPermit>, BrainRefusal>;
    fn dispatch_fence(
        &self,
        host: &Host,
        thread: &ThreadId,
    ) -> Result<Option<goat2_host_peer::rpc::PeerBrainFence>, BrainRefusal>;
    async fn verify_peer_fence(
        &self,
        host: &Host,
        peer: &str,
        fence: Option<&goat2_host_peer::rpc::PeerBrainFence>,
    ) -> Result<Option<goat2_host_ports::brain_deadline::BrainDeadline>, PeerFenceRefusal>;
    /// This machine's own brain fence, quorum-checked for a machine outside its Pool record
    /// (#6312): a [goat2_host_peer::rpc::BrainFenceConfirmation]. No bot services: Pool off.
    async fn confirm_own_fence(
        &self,
        _: &Host,
        _: &goat2_host_peer::rpc::PeerBrainFence,
    ) -> Result<serde_json::Value, PeerFenceRefusal> {
        Err(PeerFenceRefusal::PoolOff)
    }
    async fn receive_replica(
        &self,
        host: &Host,
        peer: &str,
        replica: PoolReplica,
    ) -> Result<PoolReplicaAck, ReplicaRefusal>;
    async fn switch_hub(
        &self,
        _host: &Host,
        _request: crate::control_plane::SetHubRequest,
    ) -> Result<crate::control_plane::HubMutationOutcome, String> {
        Err("Hub migration unavailable".into())
    }
    async fn set_hub_voters(
        &self,
        _host: &Host,
        _request: crate::control_plane::SetVotersRequest,
    ) -> Result<crate::control_plane::VoterMutationOutcome, crate::control_plane::HubOpError> {
        Err(crate::control_plane::HubOpError::new(
            crate::control_plane::HubOpErrorKind::FailedPrecondition,
            "control_plane_unavailable",
            "Voter changes are unavailable.",
        ))
    }

    fn fleet_hub_enabled(&self, _host: &Host) -> bool {
        false
    }
    /// A Hub message from a currently authorized Pen device, after scope negotiation.
    async fn fleet_hub_request(
        &self,
        host: &Host,
        peer_device_id: &str,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, String>;
    fn pool_main_for_clients(&self, host: &Host) -> Option<PoolMainBot>;
    fn pool_brain_for_clients(&self, host: &Host) -> Option<PoolBrainStatus>;
    async fn set_pool_primary(
        &self,
        host: &Host,
        machine: Option<String>,
    ) -> Result<PoolPrimaryResult, PrimarySetError>;

    // Proposals (crate::bot::proposals).
    async fn proposals_list(&self, host: &Host) -> Result<CommandValue, CommandError>;
    async fn proposals_resolve(
        &self,
        host: &Host,
        id: &str,
        accept: bool,
    ) -> Result<CommandValue, CommandError>;
    async fn propose(&self, host: &Host, caller: &Caller, args: BotProposeArgs) -> SurfaceResult;
    async fn proposals_for_bot(
        &self,
        host: &Host,
        caller: &Caller,
        key: &str,
    ) -> Result<Vec<BotProposal>, CommandError>;
    async fn proposals_expire(&self, host: &Host) -> Result<(), String>;
    async fn proposals_forget_creation(&self, host: &Host, bot_id: &BotId) -> Result<(), String>;

    // Bot notes over MCP (crate::bot::mcp).
    async fn notes_read(
        &self,
        host: &Host,
        caller: &Caller,
        args: BotNotesReadArgs,
    ) -> SurfaceResult;
    async fn notes_change(
        &self,
        host: &Host,
        caller: &Caller,
        args: BotNotesChangeArgs,
    ) -> SurfaceResult;

    // Bot chat tabs from the UI (crate::bot::chat_tabs).
    async fn bot_chat_tab(
        &self,
        host: &Host,
        bot_id: &BotId,
        action: BotChatTabAction,
    ) -> CommandReply;
    async fn proactive_action(&self, _: &Host, _: ProactiveAction) -> CommandReply {
        use crate::api::{Reason::NotAvailable, command_error};
        Err(command_error(NotAvailable, "proactive bot is not running"))
    }
    fn proactive_status(&self, _: &Host) -> Option<Arc<ProactiveStatusSnapshot>> {
        None
    }

    /// The no-bot harness still exercises local freeze and drain semantics.
    async fn begin_bot_write(&self, host: &Host) -> Result<BotWrite, String> {
        BotWrite::admit(host)
    }

    fn bot_writes_frozen(&self, host: &Host) -> bool {
        BotWrite::admit(host).is_err()
    }

    /// `claim` advances the due bot timers. When the claim cannot be sealed afterwards,
    /// `release` runs with the reason before another Hub copy can be taken, so the
    /// occurrences that did not fire become due again (#6215).
    async fn claim_bot_timers(
        &self,
        host: &Host,
        claim: &mut (dyn FnMut() + Send),
        _release: &mut (dyn for<'r> FnMut(&'r str) + Send),
    ) -> Result<(), String> {
        let _ticket = BotWrite::admit(host)?;
        claim();
        Ok(())
    }

    async fn finish_bot_write(&self, _host: &Host, _seal: bool) -> Result<(), String> {
        Err("Hub transfer runtime is unavailable".into())
    }
}

#[cfg(test)]
#[derive(Debug)]
pub(crate) enum Stall {
    Admission,
    Finish,
    Receipt,
    /// Another bot write is active when a delivery seals.
    Busy,
}

mod admission;
pub use admission::{ASSIGNMENT, Admission};

/// The local admission lasts through replication, including when the Raft writer
/// must be released to let the transfer service seal a clean revision.
#[must_use]
#[derive(Clone)]
pub struct BotWrite {
    _ticket: Arc<()>,
    transfer: Option<Arc<dyn Send + Sync>>,
}

impl BotWrite {
    pub fn admit(host: &Host) -> Result<Self, String> {
        if host.hub_unavailable() {
            return Err("Assigned Fleet Hub is unavailable".into());
        }
        Ok(Self {
            _ticket: host.bot_admission().enter(&host.options().data_dir)?,
            transfer: None,
        })
    }

    /// Bot tool calls run under their active turn's revision and run fence.
    /// Re-enter local admission so a frozen turn can drain but cannot issue a
    /// new effect. The coordinator captures the revision after the last writer leaves.
    pub(crate) fn effect(host: &Host, caller: &Caller) -> Result<Option<Self>, Box<SurfaceResult>> {
        if caller.kind != ThreadKind::Bot {
            return Ok(None);
        }
        let refuse = |why: String| {
            Box::new(SurfaceResult::err(
                crate::api::ErrorCode::FailedPrecondition,
                "brain_fenced",
                why,
                false,
            ))
        };
        let ticket = Self::admit(host).map_err(refuse)?;
        if host.hub_managed() {
            if host.runtime_of(&caller.thread_id).is_none_or(|rt| {
                rt.active_run.as_ref() != Some(&caller.run_id)
                    || rt.process_generation != caller.process_generation
            }) {
                return Err(refuse("The bot turn is no longer active".into()));
            }
            crate::bot::output_still_valid(host, &caller.thread_id).map_err(refuse)?;
        }
        Ok(Some(ticket))
    }

    pub fn protect(&mut self, guard: impl Send + Sync + 'static) {
        self.transfer = Some(Arc::new(guard));
    }

    pub(crate) async fn scope<T>(&self, host: &Host, work: impl Future<Output = T>) -> T {
        CURRENT_WRITE
            .scope((host.clone(), self.clone()), work)
            .await
    }

    pub(crate) fn current(host: &Host) -> Option<Self> {
        CURRENT_WRITE
            .try_with(|(owner, write)| {
                Arc::ptr_eq(&host.inner, &owner.inner).then(|| write.clone())
            })
            .ok()
            .flatten()
    }

    pub(crate) fn protected(&self) -> bool {
        self.transfer.is_some()
    }

    /// Admission invalidated Clean. The coordinator copies Dirty off the mailbox.
    pub async fn finish(self, host: &Host) -> Result<(), String> {
        self.complete(host, false).await
    }

    pub async fn seal(self, host: &Host) -> Result<(), String> {
        self.complete(host, true).await
    }

    async fn complete(mut self, host: &Host, seal: bool) -> Result<(), String> {
        if self.transfer.take().is_some() {
            host.bot_runtime().finish_bot_write(host, seal).await?;
        }
        Ok(())
    }
}

tokio::task_local! {
    // The command's actor sub-operations reuse its guard. The outer command
    // owns the clean acknowledgment even for multi-thread profile changes.
    static CURRENT_WRITE: (Host, BotWrite);
}

/// A brief waiting for the first turn of a new bot or worker session ([BotRuntime::apply_brief]):
/// the actor keeps it across the engine start and hands it back to `crate::bot::brief_taken`.
pub trait BriefHandle: std::fmt::Debug + Send + Sync {
    /// P0-01.8: take the bot's notes out of the first engine input; true when notes were taken out.
    fn withhold_notes_in(&mut self, input: &mut EngineInput) -> bool;
    /// The engine accepted the briefed turn: record the brief.
    fn taken(self: Box<Self>, host: &Host);
    fn clone_box(&self) -> Box<dyn BriefHandle>;
}

/// See [BriefHandle].
#[derive(Debug)]
pub struct PendingBrief(Box<dyn BriefHandle>);

impl PendingBrief {
    pub fn new(brief: Box<dyn BriefHandle>) -> Self {
        Self(brief)
    }

    /// [BriefHandle::withhold_notes_in].
    pub fn withhold_notes_in(&mut self, input: &mut EngineInput) -> bool {
        self.0.withhold_notes_in(input)
    }

    pub(crate) fn taken(self, host: &Host) {
        self.0.taken(host)
    }
}

impl Clone for PendingBrief {
    fn clone(&self) -> Self {
        Self(self.0.clone_box())
    }
}

/// The runtime's side of a lane held for a local child start ([BotRuntime::admit_child_start]).
/// Dropping it unsettled runs the runtime's own drop rule.
pub trait ChildLane: Send {
    fn bind(&mut self, child: &ThreadId);
    fn sending(&mut self);
    fn started(self: Box<Self>);
    fn failed(self: Box<Self>);
}

/// The runtime's side of a lane held for a start on another machine
/// ([BotRuntime::admit_remote_start]). Dropping it unsettled runs the runtime's own drop rule:
/// before [RemoteLane::sending] the lane is released; after it, with no answer, only the call is
/// unmarked and the lane waits for the peer's report or the silence bound.
pub trait RemoteLane: Send {
    fn sending(&mut self, correlation_id: &str) -> Result<(), String>;
    fn started(self: Box<Self>, correlation_id: &str, thread: Option<&ThreadId>);
    fn failed(self: Box<Self>);
}

#[cfg(any(test, feature = "test-support"))]
mod no_bots;
#[cfg(any(test, feature = "test-support"))]
pub use no_bots::NoBots;

/// The runtime a host opens with: the facade's factory, or no bot services on a test host. A
/// production host without one refuses to open: its bots would silently do nothing.
pub(crate) fn open(factory: Option<BotRuntimeFactory>) -> std::io::Result<Arc<dyn BotRuntime>> {
    if let Some(make) = factory {
        return Ok(make());
    }
    #[cfg(any(test, feature = "test-support"))]
    {
        Ok(Arc::new(NoBots))
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        Err(std::io::Error::other(
            "no bot runtime installed (HostOptions.bot_runtime): the host cannot open without its bot services",
        ))
    }
}
