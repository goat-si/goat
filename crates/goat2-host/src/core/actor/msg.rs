use goat2_contracts::{
    ChatAttachment, CreationSource, InputId, InputKind, InputMode, InputSource, MergeBackSource,
    RequestId, RequestOutcome, RunId, ThreadCursor, ThreadId,
};
use tokio::sync::{mpsc, oneshot};

use crate::api::Reason;
use crate::core::ChildOutcome;
use crate::core::sched::RunPermit;
use crate::engine::{EngineEvent, EngineHandle};
use crate::terminal::TerminalInfo;
use crate::util::new_id;

/// A new input for a thread.
#[derive(Debug, Clone)]
pub struct NewInput {
    pub(crate) caller_run: Option<crate::core::commands::CallerRun>,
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
    /// `None` = the thread's follow-up mode.
    pub mode: Option<InputMode>,
    pub client_request_id: String,
    pub kind: Option<InputKind>,
    pub source: Option<MergeBackSource>,
    pub request_hash: Option<String>,
    /// The durable lower boundary of the target incarnation for checked admission.
    pub target_boundary: Option<ThreadCursor>,
}

/// Why an actor refused a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: Reason,
    pub message: String,
    /// Set only by [Refusal::passing]: a refusal of a passing condition, given before the
    /// request wrote or sent anything, that the command dedupe lets a repeat run again
    /// (`core::commands::Refused`). A refusal made with [Refusal::new] is replayed.
    pub passing: bool,
}

impl Refusal {
    pub fn new(code: Reason, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            passing: false,
        }
    }

    /// A refusal of a passing condition (the terminal UI holds the thread, a service is
    /// momentarily unavailable), given before anything was written or sent. Use it only where
    /// both hold: the command dedupe then runs a repeat again instead of replaying it.
    pub fn passing(code: Reason, message: impl Into<String>) -> Self {
        Self {
            passing: true,
            ..Self::new(code, message)
        }
    }
}

pub type Reply<T> = oneshot::Sender<Result<T, Refusal>>;

/// Answer to an accepted input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputAck {
    pub input_id: InputId,
    pub run_id: Option<RunId>,
}

/// Queue edits (`input.changed`).
#[derive(Debug, Clone)]
pub enum QueueEdit {
    Edit { input_id: InputId, text: String },
    Cancel { input_id: InputId },
    Reorder { input_ids: Vec<InputId> },
    PromoteToSteer { input_id: InputId },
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

pub enum Msg {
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
    /// A host-internal wake (a lost child result found at restart): queued like a child's
    /// report, also while the session's terminal UI holds the thread, so it is never lost.
    Wake(NewInput, Reply<InputAck>),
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
    /// P5-W A4: stop a warm idle engine session before restoring or rebinding a worktree so the
    /// next turn never runs inside an old or deleted folder. Refused if the thread is not idle.
    StopIdleForWorkspace(Reply<()>),
    /// One run, fenced ([Host::interrupt_thread]): interrupts the active run when it is
    /// `run_id` (or any active run when `run_id` is none), never its wait-mode children; with
    /// `hold` the queue is held as a Stop holds it.
    Interrupt {
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        reply: Reply<crate::api::InterruptOutcome>,
    },
    /// `hold`: the Stop button (holds the queue). Without hold: `thread.stop` from a parent.
    Stop {
        hold: bool,
        reply: Option<Reply<Option<RunId>>>,
    },
    ResumeQueue(Reply<()>),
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
    /// The thread's own agent settles it during its turn: arm a settle for when `run_id` ends
    /// (v1 ThreadManagementService.ts:1661-1673). Answers false when that run is not active.
    ArmSettleAfter {
        run_id: RunId,
        reply: Reply<bool>,
    },
    /// The thread is being deleted (v1 ThreadDeletion.ts:57-88): its run ends, its engine stops,
    /// and from here the actor refuses everything (the store delete follows, [Host::delete_thread]).
    Delete(Reply<()>),
    /// After [Msg::Delete]: the store delete is done (or failed) and the host forgets this actor;
    /// it ends once no engine start is still to be answered.
    Forget,
    ChildResult {
        outcome: ChildOutcome,
        delivered_in_wait: bool,
    },
    Permit(RunPermit),
    Started {
        pgen: u64,
        /// The host's record of this start (`Host::admit_start`), settled when it is handled.
        start: u64,
        result: Result<EngineHandle, String>,
        /// The instance's usage epoch read before its settings were (rate limits from a
        /// session started under older settings or another account are dropped).
        usage_epoch: u64,
        /// Approval-redaction guards for resolved external MCP server secrets; transferred into
        /// [Session] on success and dropped immediately on any failed, cancelled, or fenced start.
        approval_guards: Vec<crate::secrets::approval_values::ApprovalValueRegistration>,
    },
    Engine {
        pgen: u64,
        event: EngineEvent,
    },
    Tick,
    /// The workspace preparation task finished (P5-W).
    Prepared(
        Result<crate::worktree::prepare::Prepared, crate::worktree::prepare::PreparationFailure>,
    ),
    /// The running preparation made its worktree (before the setup script): record it.
    PreparationCreated(crate::worktree::prepare::CreatedCheckout),
    /// `retry_thread`: prepare a failed workspace again, without a new message.
    RetryPreparation(Reply<()>),
    IdleCheck(u64),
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
}

impl std::fmt::Debug for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Msg::AcquireForkHead { .. } => "acquire_fork_head",
            Msg::ReleaseForkHead { .. } => "release_fork_head",
            Msg::Input(..) => "input",
            Msg::Wake(..) => "wake",
            Msg::OpenTui(..) => "open_tui",
            Msg::TuiReleased => "tui_released",
            Msg::SwitchProvider { .. } => "switch_provider",
            Msg::Stop { .. } => "stop",
            Msg::Interrupt { .. } => "interrupt",
            Msg::ResumeQueue(_) => "resume_queue",
            Msg::StartQueued(..) => "start_queued",
            Msg::Resolve(..) => "resolve",
            Msg::Queue(..) => "queue",
            Msg::Organize(..) => "organize",
            Msg::ArmSettleAfter { .. } => "arm_settle_after",
            Msg::Delete(_) => "delete",
            Msg::Forget => "forget",
            Msg::ChildResult { .. } => "child_result",
            Msg::Permit(_) => "permit",
            Msg::Started { .. } => "started",
            Msg::Engine { .. } => "engine",
            Msg::Tick => "tick",
            Msg::Prepared(_) => "prepared",
            Msg::PreparationCreated(_) => "preparation_created",
            Msg::RetryPreparation(_) => "retry_preparation",
            Msg::IdleCheck(_) => "idle_check",
            Msg::RestartIfStale(_) => "restart_if_stale",
            Msg::StopIdleForWorkspace(_) => "stop_idle_for_workspace",
            Msg::Settled => "settled",
            Msg::MemoryLimit { .. } => "memory_limit",
        })
    }
}

/// Keeps source admission paused until the native fork has finished or its caller is cancelled.
pub(crate) struct ForkHeadGuard {
    tx: mpsc::UnboundedSender<Msg>,
    id: String,
}

impl Drop for ForkHeadGuard {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::ReleaseForkHead {
            id: self.id.clone(),
        });
    }
}

pub(crate) async fn acquire_fork_head(
    tx: mpsc::UnboundedSender<Msg>,
    expected_engine_ref: goat2_contracts::EngineRef,
    expected_seq: u64,
) -> Result<ForkHeadGuard, Refusal> {
    let guard = ForkHeadGuard {
        tx,
        id: new_id("fork_hold"),
    };
    let (reply, received) = oneshot::channel();
    guard
        .tx
        .send(Msg::AcquireForkHead {
            id: guard.id.clone(),
            expected_engine_ref,
            expected_seq,
            reply,
        })
        .map_err(|_| Refusal::new(Reason::NotAvailable, "source actor unavailable"))?;
    received
        .await
        .map_err(|_| Refusal::new(Reason::NotAvailable, "source actor unavailable"))??;
    Ok(guard)
}
