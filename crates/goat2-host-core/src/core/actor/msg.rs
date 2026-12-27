//! The actor's mailbox: inputs, replies, refusals and the `Msg` enum.

use super::*;

/// A new input for a thread.
#[derive(Debug, Clone)]
pub struct NewInput {
    pub caller_run: Option<crate::core::commands::CallerRun>,
    pub from: InputSource,
    /// Authenticated caller attribution (`Actor::Agent` for MCP/inter-agent sends, `None` for
    /// user UI sends; persisted in `InputAccepted` and folded into `QueuedInput`).
    pub created_by: Option<goat2_contracts::Actor>,
    /// Calling thread id when an agent sent this message via GOAT tools.
    pub sender_thread_id: Option<ThreadId>,
    /// How the message entered GOAT (`CreationSource::Mcp`, etc.).
    pub creation_source: Option<CreationSource>,
    pub text: String,
    pub attachments: Vec<ChatAttachment>,
    pub context_records: Vec<goat2_contracts::ComposerContextRecord>,
    /// `None` = the thread's follow-up mode.
    pub mode: Option<InputMode>,
    pub client_request_id: String,
    pub kind: Option<InputKind>,
    pub source: Option<MergeBackSource>,
    pub request_hash: Option<String>,
    /// The durable lower boundary of the target incarnation for checked admission.
    pub target_boundary: Option<ThreadCursor>,
    /// `send_input.modelOverride`, admitted by the command (bot model policy).
    pub model_override: Option<Box<goat2_contracts::ReplyModelOverride>>,
    /// `send_input.quotedMessage`, checked by the command.
    pub quoted_message: Option<Box<goat2_contracts::QuotedMessage>>,
    /// The background work an engine continuation comes from.
    pub trigger: Option<Box<goat2_contracts::ContinuationTrigger>>,
}

impl NewInput {
    /// A host-generated message with the thread's normal follow-up mode and no caller attribution.
    pub fn system(text: String, client_request_id: String) -> Self {
        Self {
            from: InputSource::System,
            text,
            client_request_id,
            caller_run: None,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            attachments: Vec::new(),
            context_records: Vec::new(),
            mode: None,
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
            quoted_message: None,
            trigger: None,
        }
    }
}

/// Why an actor refused a request (defined in `goat2-host-api`).
pub use crate::api::Refusal;
use goat2_host_ports::core::chat_approval::ChatApprovalCommand as ChatApproval;

pub type Reply<T> = oneshot::Sender<Result<T, Refusal>>;

/// Answer to an accepted input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputAck {
    pub input_id: InputId,
    pub run_id: Option<RunId>,
    /// The thread already had this input: a redelivery, answered from its log.
    pub repeated: bool,
}

impl InputAck {
    pub(super) fn prior(input_id: InputId) -> Self {
        Self {
            input_id,
            run_id: None,
            repeated: true,
        }
    }
}

/// Queue edits (`input.changed`).
#[derive(Debug, Clone)]
pub enum QueueEdit {
    Edit {
        input_id: InputId,
        text: String,
        expected_queue_revision: Option<u64>,
    },
    Cancel {
        input_id: InputId,
        expected_queue_revision: Option<u64>,
    },
    Reorder {
        input_ids: Vec<InputId>,
        expected_queue_revision: Option<u64>,
    },
    PromoteToSteer {
        input_id: InputId,
    },
}

/// A person's answer to an open request.
#[derive(Debug, Clone)]
pub struct Resolution {
    pub request_id: RequestId,
    pub outcome: RequestOutcome,
    pub option_id: Option<String>,
    pub text: Option<String>,
    pub answers: Option<serde_json::Map<String, serde_json::Value>>,
    /// Who answered, for an agent's own ask (None = the person in the app).
    pub answered_by: Option<String>,
}

/// The host's one-use delivery after a person approves a pending escalation.
pub struct ApprovedDelivery {
    pub input: NewInput,
    pub pending: Box<crate::bot::escalation::Pending>,
    pub grant: crate::bot::escalation::Grant,
}

/// Result of `task.cancel` on an actor across running, starting, slot-wait, preparing, and idle phases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelTaskOutcome {
    pub cancelled: bool,
    pub status: &'static str,
    pub stopped_run_id: Option<RunId>,
}

/// The reason and approval details of the workspace refusal a person saw.
pub(super) type ObservedRefusal = (
    Option<goat2_contracts::PreparationFailureReason>,
    Option<goat2_contracts::SetupScriptApproval>,
);

/// Only UI SendInput (including remote UI control) carries this admission check.
/// Preserve an absent expectation through the mailbox in case enrollment finishes in flight.
pub struct UiSend {
    pub expected_pool_owner: Option<Box<goat2_contracts::ExpectedPoolOwner>>,
}

pub enum Msg {
    /// Askers of a bot wait for the protected write to flush as well as for
    /// the handler's typed reply. A command may already own the guard.
    BotReceipt(
        oneshot::Sender<Result<(), String>>,
        Option<crate::bot::runtime::BotWrite>,
        Box<Msg>,
    ),
    /// A message sent inside an MCP call of the Pool's main bot (GOAT2_POOL=1, [crate::core::commands::ask]
    /// wraps it): handled inside that call's brain deadline, and dropped unanswered (the asker then
    /// refuses it as fenced) when it is dequeued after the deadline.
    Fenced(goat2_host_ports::brain_deadline::BrainDeadline, Box<Msg>),
    /// A message of another machine's write ([goat2_host_ports::remote_symmetry::with_call_ceiling]
    /// wraps it): refused unhandled when the thread's live runtime mode is above the ceiling.
    Ceiling(goat2_contracts::RuntimeMode, Box<Msg>),
    AcquireForkHead {
        id: String,
        expected_engine_ref: goat2_contracts::EngineRef,
        expected_seq: u64,
        reply: Reply<()>,
    },
    ReleaseForkHead {
        id: String,
    },
    Input(NewInput, Reply<InputAck>),
    /// A `freshSession` scheduled run (B-14): admitted on an idle thread with a fresh session.
    FreshSessionInput(NewInput, Reply<InputAck>),
    /// Like [`Msg::Input`], enforcing `runtime_mode_ceiling` atomically against the target card's
    /// live `runtime_mode` under the card's write lock at admission time.
    InputWithCeiling(NewInput, goat2_contracts::RuntimeMode, Reply<InputAck>),
    /// Internal delivery of a specific person-approved message.
    ApprovedInput(Box<ApprovedDelivery>, Reply<InputAck>),
    /// Like [`Msg::Resolve`], refused when the thread's live `runtime_mode` is above the ceiling:
    /// checked here, so a runtime-mode change ([`Msg::ChangeThread`]) cannot race it
    /// (`thread.resend`).
    ResolveWithCeiling(Resolution, goat2_contracts::RuntimeMode, Reply<()>),
    /// Host-only settlement after a person has decided a pending escalation.
    ResolveEscalation(Resolution, Reply<()>),
    TracedInput(NewInput, Reply<InputAck>, crate::send_trace::SendTrace),
    /// A typed "yes"/"no" to the one approval card shown (W2-B12): no input, no turn.
    ChatApproval(Box<ChatApproval>, Reply<goat2_contracts::RequestOutcome>),
    UiInput(
        NewInput,
        Reply<InputAck>,
        UiSend,
        Option<crate::send_trace::SendTrace>,
    ),
    /// A host-internal wake (a lost child result found at restart): queued like a child's
    /// report, also while the session's terminal UI holds the thread, so it is never lost.
    Wake(NewInput, Reply<InputAck>),
    /// A trusted automatic board wake (P0-02, [board_wake]); the flag is the typed fast path.
    BoardWake(NewInput, bool, Reply<InputAck>),
    CancelWatchWakes(Vec<String>, Reply<()>),
    /// These queued inputs carry work of a bot-to-bot exchange a person stopped: they go.
    Withdraw(Vec<InputId>, Reply<()>),
    OpenTui((u16, u16), Reply<TerminalInfo>),
    /// A terminal of this host may have finished, or the hold's fallback re-check is due: queued
    /// work waiting for the session's terminal UI tries again.
    TuiReleased,
    /// G16: move this started thread to another provider instance through a context handoff
    /// (the caller checked [crate::core::commands::provider_switch]). Regular threads support idle,
    /// consecutive and active-run switches (an active run is interrupted first) and apply any
    /// accompanying runtime/follow-up mode atomically; bot threads (`defer_if_busy`) defer a
    /// switch made while busy until the active run finishes (see [Actor::switch_provider]).
    SwitchProvider {
        selection: goat2_contracts::ModelSelection,
        defer_if_busy: bool,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
        reply: Reply<()>,
    },
    /// The host moves this thread to another account of its provider, where it goes on ([account_move]).
    MoveAccount(goat2_contracts::ModelSelection, Reply<()>),
    /// The thread that stopped at its limit does not go on by itself: whoever waits for it is told.
    TellUntold,
    /// A bot provider reconciliation decided outside the command lock: switches (deferring while
    /// busy, as [Msg::SwitchProvider] with `defer_if_busy`) only if, when it reaches the mailbox,
    /// the host is not shutting down, the bot still owns this thread with `expected_profile` as
    /// its default, the thread still runs `expected`, and the target provider is still usable.
    ReconcileBotProvider {
        bot_id: goat2_contracts::BotId,
        selection: goat2_contracts::ModelSelection,
        expected_profile: goat2_contracts::ModelSelection,
        expected: goat2_contracts::ModelSelection,
        reply: Reply<()>,
    },
    /// P5-W A4: stop a warm idle engine session before restoring or rebinding a worktree so the
    /// next turn never runs inside an old or deleted folder. Refused if the thread is not idle.
    StopIdleForWorkspace(Option<u64>, Reply<()>),
    /// Interrupt any active run, hold queued follow-ups, and tear down the live engine process so
    /// a provider sign-out cannot race with an in-flight token refresh.
    StopForProviderLogout(oneshot::Sender<bool>),
    /// `thread.force_stop`: a sign-out's stop after a hard engine teardown; with a run id, only that run.
    ForceStop(String, Option<RunId>, oneshot::Sender<bool>),
    StopForProviderAuthChange {
        mode: goat2_host_engines::AuthStopMode,
        reply: oneshot::Sender<bool>,
    },
    StopForCapabilityChange(String, Reply<()>),
    /// One run, fenced ([Host::interrupt_thread] or internal cascading `stop_agents`):
    /// interrupts the active run when it is `run_id` (or any active run when `run_id` is none);
    /// with `cascade` = false (MCP `thread.interrupt`), wait-mode children are released rather than
    /// stopped; with `hold` the queue is held as a Stop holds it.
    Interrupt {
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        cascade: bool,
        reply: Reply<crate::api::InterruptOutcome>,
    },
    StopStalled {
        run_id: RunId,
        last_activity_at: String,
        reply: Reply<Option<RunId>>,
    },
    /// Like [`Msg::Interrupt`], enforcing `ceiling` against the target card's live `runtime_mode`
    /// inside the target actor before interrupting.
    InterruptWithCeiling {
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        ceiling: goat2_contracts::RuntimeMode,
        reply: Reply<crate::api::InterruptOutcome>,
    },
    PersistenceControl {
        action: goat2_contracts::PersistenceControlAction,
        expected: RunId,
        reply: Reply<Option<InputId>>,
    },
    /// Direct non-chat 1-click thread goal control (Resume / Pause / Clear).
    GoalControl {
        action: goat2_contracts::GoalControlAction,
        reply: Reply<goat2_contracts::GoalControlResult>,
    },
    /// `hold`: the Stop button (holds the queue). Without hold: `thread.stop` from a parent.
    Stop {
        hold: bool,
        fence: Option<StopFence>,
        reply: Option<Reply<Option<RunId>>>,
    },
    /// Internal cascading stop from `stop_agents`: stops the thread and propagates `hold`
    /// atomically to every nested wait-mode descendant without marking `StoppedBy::Person`.
    StopCascade {
        hold: bool,
    },
    /// `task.cancel`: cancels running, starting, slot-waiting, preparing, or unheld queued work,
    /// preserving wait-child cascade and recording `reason` on `run.finished`.
    CancelTask {
        reason: Option<String>,
        /// Recorded as `run.finished` `stoppedBy` on a running run; a typed host cancel
        /// (`tools_changed`) also holds the queue, like a Stop. None for MCP `task.cancel`.
        stopped_by: Option<goat2_contracts::StoppedBy>,
        /// Hold the queue without a stopper too (`thread.interrupt` stopCascade).
        hold: bool,
        reply: Reply<CancelTaskOutcome>,
    },
    ResumeQueue(Reply<()>),
    HoldQueue {
        held: bool,
        expected_queue_revision: Option<u64>,
        reply: Reply<()>,
    },
    /// `queued_run.start`: start this queued input now, alone, while the thread is stopped.
    /// Answered with the run once its run.started is written, or with none when the start waits
    /// or does not happen ([Actor::answer_queued_start]).
    StartQueued(InputId, Reply<Option<RunId>>),
    Resolve(Resolution, Reply<()>),
    Queue(QueueEdit, Reply<()>),
    /// A thread action (settle, snooze, ...) decided against the actor's own run state
    /// (`crate::thread_actions`).
    Organize(
        crate::thread_actions::OrganizeOp,
        Reply<goat2_contracts::ThreadCard>,
    ),
    /// Like [`Msg::Organize`], enforcing `ceiling` atomically against the target card's live
    /// `runtime_mode` under the card's write lock.
    OrganizeWithCeiling(
        crate::thread_actions::OrganizeOp,
        goat2_contracts::RuntimeMode,
        Reply<goat2_contracts::ThreadCard>,
    ),
    /// Serializes a `ThreadChanged` update that changes `runtime_mode` through the target thread
    /// actor so it cannot race with an in-flight `InterruptWithCeiling` / `InputWithCeiling` /
    /// `OrganizeWithCeiling`.
    ChangeThread(Box<goat2_contracts::ThreadChanged>, Reply<()>),
    /// Cut the thread off its parent or launcher, never above the ceiling ([Host::detach_thread]).
    Detach(
        Option<goat2_contracts::RuntimeMode>,
        Reply<goat2_contracts::ThreadCard>,
    ),
    /// The thread's own agent settles it during its turn: arm a settle for when `run_id` ends
    /// (v1 ThreadManagementService.ts:1661-1673). Answers false when that run is not active.
    ArmSettleAfter {
        run_id: RunId,
        reply: Reply<bool>,
    },
    /// The thread is being deleted (v1 ThreadDeletion.ts:57-88): its run ends, its engine stops,
    /// and from here the actor refuses everything (the store delete follows, [Host::delete_thread]).
    Delete(Reply<()>),
    /// Person or MCP deletion: refuse while work is live, or once the thread changed.
    DeleteIdle(crate::thread_actions::IdleDelete, Reply<()>),
    /// A confirmed connector disconnect rewrites this thread next: end its run and its engine
    /// session. With `clear` the thread no longer names that session.
    StopForPurge {
        clear: bool,
        reply: Reply<()>,
    },
    /// After [Msg::Delete]: the store delete is done (or failed) and the host forgets this actor;
    /// it ends once no engine start is still to be answered.
    Forget,
    ChildResult {
        outcome: ChildOutcome,
        /// Found by a restart or a recovery, not sent by the child: dropped when the parent's log
        /// has the child's result by the time this is taken.
        only_if_running: bool,
    },
    Permit(RunPermit),
    DiskPermit {
        generation: u64,
        permit: RunPermit,
        inputs: Vec<InputId>,
        cwd: String,
        fresh: bool,
    },
    DiskStartSlot {
        pgen: u64,
        inputs: Vec<InputId>,
        cwd: String,
        fresh: bool,
        reply: tokio::sync::oneshot::Sender<bool>,
    },
    OverflowDuringStart {
        pgen: u64,
    },
    PlanPermit {
        generation: u64,
        permit: RunPermit,
        engine: goat2_contracts::EngineConfig,
        reason: Option<String>,
    },
    Started {
        pgen: u64,
        /// The host's record of this start (`Host::admit_start`), settled when it is handled.
        start: u64,
        /// The effective workspace cwd this engine session was launched in.
        cwd: String,
        result: Result<EngineHandle, String>,
        /// The instance's usage epoch read before its settings were (rate limits from a
        /// session started under older settings or another account are dropped).
        usage_epoch: u64,
        /// Capability metadata captured at engine launch for mid-thread delta injection.
        capabilities: StartedSessionCapabilities,
        /// Approval-redaction guards for resolved external MCP server secrets; transferred into
        /// [Session] on success and dropped immediately on any failed, cancelled, or fenced start.
        approval_guards: Vec<crate::secrets::approval_values::ApprovalValueRegistration>,
        /// Frozen session-start L1 `<goat_memory>` snapshot (Memory v2 §4.1, Invariant #6).
        frozen_l1: Option<crate::memory::context::FrozenL1Context>,
        /// Restored session memory state when resuming an existing `EngineRef` after idle stop /
        /// restart (preserves `l1_hash`, `recalled_chunks`, and `provided_receipt_recorded`).
        resumed_memory_state: Option<crate::memory::context::PersistedSessionMemoryState>,
        /// P0-01.8: the memory policy `frozen_l1` was built under (see [Session::memory_policy]).
        memory_policy: Option<MemoryPolicy>,
        /// P0-01.8: the session's instructions built without `<goat_memory>` (Some only with
        /// `frozen_l1`; see [Session::memory_free_instructions]).
        memory_free_instructions: Option<crate::engine::Instructions>,
    },
    Engine {
        pgen: u64,
        event: EngineEvent,
    },
    Tick,
    /// The restore of a missing worktree the thread's start asked for ended: the notice for the
    /// thread, or why it could not be restored ([Actor::restore_missing_worktree]).
    WorkspaceRecreated(Result<String, String>),
    /// The workspace preparation task finished (P5-W). Carries the attempt's generation: a
    /// stopped attempt that ends after a Retry started another is ignored.
    Prepared(
        u64,
        Result<crate::worktree::prepare::Prepared, crate::worktree::prepare::PreparationFailure>,
    ),
    /// The running preparation made its worktree (before the setup script): record it.
    PreparationCreated(u64, crate::worktree::prepare::CreatedCheckout),
    /// Runs a closure on the actor (unit tests of the preparation fence).
    #[cfg(test)]
    #[allow(private_interfaces)]
    InspectPreparation(Box<dyn FnOnce(&mut Actor) + Send>),
    /// `retry_thread`: prepare a failed workspace again, without a new message.
    RetryPreparation(bool, Option<RunId>, Reply<()>),
    /// `approve_worktree_script`: approve the shown setup script or hook (run, digest), then retry.
    ApproveWorktreeScript(RunId, String, Reply<()>),
    IdleCheck(u64),
    /// The run's wait on its model is due a look ([crate::core::provider_wait]).
    ProviderWaitCheck,
    /// Timer-driven auto-resume for a usage-limited thread after its `reset_at` has passed.
    AutoResumeUsageLimited {
        request_id: RequestId,
        /// The request's stored `expires_at` the timer saw (None: written without one).
        reset_at: Option<String>,
        reply: oneshot::Sender<AutoResumeOutcome>,
    },
    /// [Host::restart_stale_sessions]: stop this thread's engine session if it is idle (no run,
    /// no start in flight) and runs a program that changed since it started, under the idle
    /// stop's conditions (see [Actor::stale_session_restartable]). Answers whether it stopped.
    RestartIfStale(Reply<bool>),
    /// The auto-settle sweep settled this thread: stop its idle engine session as a settle does
    /// (v1 dispatches `thread.settle` for an automatic settlement, which detaches the provider
    /// sessions, ThreadSettlementService.ts:505, Orchestrator.ts:2884-2888).
    Settled,
    MemoryLimit {
        pgen: u64,
        bytes: u64,
    },
    /// P0-01.8: memory went off, or this thread's memory ceiling changed, and that change has
    /// committed: withdraw the live session's memory if its policy no longer holds
    /// ([crate::core::memory_withdraw]).
    WithdrawMemory,
    /// Unconditionally withdraw any injected memory from the live session, fence any in-flight
    /// start, and reply once withdrawal has completed (used by `reset_bot_memory`).
    ForceWithdrawMemory {
        reply: oneshot::Sender<Result<bool, String>>,
    },
    /// Reset the thread or bot conversation's active provider context window (`/clear` / Bot Session Reset).
    ClearSession {
        reason: goat2_contracts::SessionClearReason,
        reply: oneshot::Sender<Result<goat2_contracts::SessionClearedResult, Refusal>>,
    },
    RewindBranch {
        req: super::clear_session::RewindBranchReq,
        reply: oneshot::Sender<Result<super::clear_session::RewindBranchOut, Refusal>>,
    },
    SwitchBranch {
        target_run_id: RunId,
        /// The remote caller's live access, read again before the session ends and before the write.
        authority: Option<goat2_host_mesh::caller_authority::CallerAuthority>,
        reply: oneshot::Sender<Result<goat2_contracts::BranchSwitchedResult, Refusal>>,
    },
    /// P0-01.8: the withdrawal of session `pgen` failed or timed out: stop that session.
    MemoryWithdrawalFailed {
        pgen: u64,
    },
}

impl std::fmt::Debug for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Msg::StopForPurge { .. } => "stop_for_purge",
            Msg::AcquireForkHead { .. } => "acquire_fork_head",
            Msg::ReleaseForkHead { .. } => "release_fork_head",
            Msg::Input(..)
            | Msg::FreshSessionInput(..)
            | Msg::InputWithCeiling(..)
            | Msg::ApprovedInput(..)
            | Msg::UiInput(..)
            | Msg::TracedInput(..) => "input",
            Msg::ChatApproval(..) => "chat_approval",
            Msg::BotReceipt(_, _, inner) | Msg::Fenced(_, inner) => {
                return std::fmt::Debug::fmt(inner.as_ref(), f);
            }
            Msg::Ceiling(_, inner) => return std::fmt::Debug::fmt(inner.as_ref(), f),
            Msg::Wake(..) => "wake",
            Msg::BoardWake(..) => "board_wake",
            Msg::CancelWatchWakes(..) => "cancel_watch_wakes",
            Msg::Withdraw(..) => "withdraw",
            Msg::OpenTui(..) => "open_tui",
            Msg::TuiReleased => "tui_released",
            Msg::SwitchProvider { .. } => "switch_provider",
            Msg::MoveAccount(..) => "move_account",
            Msg::TellUntold => "tell_untold",
            Msg::ReconcileBotProvider { .. } => "reconcile_bot_provider",
            Msg::Stop { .. } | Msg::StopCascade { .. } | Msg::StopStalled { .. } => "stop",
            Msg::PersistenceControl { .. } => "persistence_control",
            Msg::GoalControl { .. } => "goal_control",
            Msg::CancelTask { .. } => "cancel_task",
            Msg::Interrupt { .. } | Msg::InterruptWithCeiling { .. } => "interrupt",
            Msg::ResumeQueue(_) => "resume_queue",
            Msg::HoldQueue { .. } => "hold_queue",
            Msg::StartQueued(..) => "start_queued",
            Msg::Resolve(..) | Msg::ResolveEscalation(..) => "resolve",
            Msg::ResolveWithCeiling(..) => "resolve",
            Msg::Queue(..) => "queue",
            Msg::Organize(..) | Msg::OrganizeWithCeiling(..) => "organize",
            Msg::ChangeThread(..) => "change_thread",
            Msg::Detach(..) => "detach",
            Msg::ArmSettleAfter { .. } => "arm_settle_after",
            Msg::Delete(_) | Msg::DeleteIdle(..) => "delete",
            Msg::Forget => "forget",
            Msg::ChildResult { .. } => "child_result",
            Msg::Permit(_) => "permit",
            Msg::DiskPermit { .. } => "disk_permit",
            Msg::DiskStartSlot { .. } => "disk_start_slot",
            Msg::OverflowDuringStart { .. } => "overflow_during_start",
            Msg::PlanPermit { .. } => "plan_permit",
            Msg::Started { .. } => "started",
            Msg::Engine { .. } => "engine",
            Msg::Tick => "tick",
            Msg::WorkspaceRecreated(_) => "workspace_recreated",
            Msg::Prepared(..) => "prepared",
            Msg::PreparationCreated(..) => "preparation_created",
            #[cfg(test)]
            Msg::InspectPreparation(_) => "inspect_preparation",
            Msg::RetryPreparation(_, _, _) => "retry_preparation",
            Msg::ApproveWorktreeScript(..) => "approve_worktree_script",
            Msg::IdleCheck(_) => "idle_check",
            Msg::ProviderWaitCheck => "provider_wait_check",
            Msg::AutoResumeUsageLimited { .. } => "auto_resume_usage_limited",
            Msg::RestartIfStale(_) => "restart_if_stale",
            Msg::StopIdleForWorkspace(_, _) => "stop_idle_for_workspace",
            Msg::StopForProviderLogout(_) => "stop_for_provider_logout",
            Msg::ForceStop(..) => "force_stop",
            Msg::StopForProviderAuthChange { .. } => "stop_for_provider_auth_change",
            Msg::StopForCapabilityChange(..) => "stop_for_capability_change",
            Msg::Settled => "settled",
            Msg::MemoryLimit { .. } => "memory_limit",
            Msg::WithdrawMemory => "withdraw_memory",
            Msg::ForceWithdrawMemory { .. } => "force_withdraw_memory",
            Msg::ClearSession { .. } => "clear_session",
            Msg::RewindBranch { .. } => "rewind_branch",
            Msg::SwitchBranch { .. } => "switch_branch",
            Msg::MemoryWithdrawalFailed { .. } => "memory_withdrawal_failed",
        })
    }
}
