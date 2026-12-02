use std::sync::Arc;
use std::time::Instant;

use goat2_contracts::{
    FollowUpMode, InputId, InputMode, InputSource, LogEvent, QueuedInput, RequestId, RequestKind,
    RequestOpened, RunId,
};

use super::msg::{NewInput, Refusal};
use crate::api::Reason;
use crate::core::sched::{Priority, RunPermit};
use crate::core::{ChildOutcome, Host};
use crate::engine::EngineSession;

/// Settles an admitted engine start when dropped (`Host::settle_start`; idempotent).
pub(super) struct SettleStart(pub(super) Host, pub(super) u64);

impl Drop for SettleStart {
    fn drop(&mut self) {
        self.0.settle_start(self.1);
    }
}

/// Codex and Claude by name; other drivers through EngineFactory::screen_approval_identity (P2-B).
pub(super) fn screen_capable_driver(driver: &str) -> bool {
    matches!(driver, "codex" | "claudeAgent")
}

/// What keeps a started thread from moving to another provider now (the store's
/// `provider.switched` rules, C5-24 / lane A), as the person reads it; None when it can move.
/// `runless`: also the open runless engine requests (checked after the old session ended, which
/// closes its own).
pub(super) fn switch_blocker(fold: &goat2_contracts::Fold, runless: bool) -> Option<&'static str> {
    if fold.active_run_id.is_some()
        || !fold.pending_steers.is_empty()
        || !fold.starting_input_ids.is_empty()
    {
        return Some("The thread is running; switch providers once it is idle.");
    }
    if !fold.held_inputs.is_empty()
        || fold
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend)
    {
        return Some("Resend or drop the unconfirmed message before switching providers.");
    }
    if runless
        && fold.open_requests.iter().any(|r| {
            r.run_id.is_none()
                && !matches!(r.kind, RequestKind::Resend | RequestKind::UsageLimit)
                && !matches!(r.origin, Some(goat2_contracts::RequestOrigin::Agent))
        })
    {
        return Some("Answer the open request before switching providers.");
    }
    None
}

pub(super) enum Phase {
    Idle,
    WaitingPermit,
    Starting(RunPermit),
    Running(ActiveRun),
}

pub(super) struct ActiveRun {
    pub(super) run_id: RunId,
    pub(super) turn_id: String,
    pub(super) permit: RunPermit,
    /// Set when an engine request id must map back (key -> request).
    pub(super) engine_requests: Vec<(String, RequestId)>,
    /// Inputs this run's turn accepted as steers and the engine has not settled yet: a later
    /// `SteerUpdated` Cancelled may requeue only these, each once.
    pub(super) steered: Vec<InputId>,
    /// Steers this run accepted and which of them the engine read (an end-of-turn settle
    /// checks both; `steered` shrinks as the engine reads them).
    pub(super) steers: RunSteers,
    /// `signin` requests opened for this run, closed when the run ends. Engine handles are
    /// tracked separately in `signin_keys`.
    pub(super) signins: Vec<RequestId>,
    pub(super) usage: Option<Box<goat2_contracts::ThreadTokenUsageSnapshot>>,
    /// A Stop (or an interrupt-mode input) was sent to this turn and the engine has not answered
    /// yet: nothing is steered into it, and a person's send starts the next run once it ends
    /// (v1 Orchestrator.ts:5563-5571, no steer into a run a Stop reached).
    pub(super) stopping: bool,
    /// Interrupted on its own ([Host::interrupt_thread]): its wait-mode children are not stopped
    /// when it ends, only released from their waits.
    pub(super) no_cascade: bool,
    /// Why and by whom it was interrupted ([Host::interrupt_thread], or a person's Stop, which
    /// records stoppedBy person), written on its run.finished only when it ends interrupted.
    /// The only source of run.finished stoppedBy. Boxed: rare, and Phase stays small.
    pub(super) interrupted_by: Option<Box<InterruptedBy>>,
}

/// [ActiveRun::interrupted_by].
pub(super) struct InterruptedBy {
    pub(super) reason: Option<String>,
    pub(super) stopped_by: Option<goat2_contracts::StoppedBy>,
}

pub(super) struct Session {
    pub(super) pgen: u64,
    pub(super) session: Arc<dyn EngineSession>,
    /// The engine driver this session runs (from its EngineRef at start): recorded on each
    /// run.accepted.
    pub(super) driver: goat2_contracts::EngineDriver,
    /// The instance's usage epoch when this session's settings were read.
    pub(super) usage_epoch: u64,
    /// Approval-redaction guards for resolved external MCP server secrets injected into this
    /// engine process; dropped automatically in [Actor::drop_session].
    pub(super) _secret_guards: Vec<crate::secrets::approval_values::ApprovalValueRegistration>,
}

/// An armed end-of-turn settle (v1 ThreadSettlementAfterRun.ts `make` / `settleAfterRun`).
pub(super) struct SettleAfter {
    /// The run the agent asked from; it settles once, after that run.
    pub(super) run_id: RunId,
    /// Steers that run had accepted when the settle was asked: a later one leaves the thread
    /// active (v1 :124-133, a steer completed after `requestedAt`).
    pub(super) steers: usize,
    /// Steers accepted before the request and not read yet: the engine reading one after the
    /// request also leaves the thread active (v1 judges by when the engine completed it).
    pub(super) unread: Vec<InputId>,
    /// The asked run ended completed; from here only automatic follow-ups may run before the
    /// settle (v1 :37-73).
    pub(super) run_done: bool,
    /// v1 gives up after `SETTLE_AFTER_RUN_WAIT_MS` (24 h, ThreadManagementService.ts:464).
    pub(super) deadline: Instant,
}

/// A run's steers: how many it accepted (never decreases; a cancelled steer goes back to the
/// queue) and which ones the engine reported read (`SteerUpdated` Completed).
#[derive(Debug, Clone, Default)]
pub(super) struct RunSteers {
    pub(super) accepted: usize,
    pub(super) read: Vec<InputId>,
}

pub(super) const SETTLE_AFTER_RUN_WAIT: std::time::Duration =
    std::time::Duration::from_secs(24 * 60 * 60);

/// The refusal a fenced thread answers every write with (shown to the person as a command error).
pub(super) fn fenced_refusal() -> Refusal {
    Refusal::new(
        Reason::RestartRequired,
        "this thread could not save its log; restart GOAT to continue",
    )
}

/// `not_allowed` while the session's terminal UI holds the thread, before anything is written.
/// It passes when the terminal exits, so it is a [Refusal::passing] (P3-T).
pub(crate) const TUI_HOLDS: &str =
    "This session is open in the terminal. Close it or send from there.";
/// `not_allowed` from `open_tui` while a run or queued/background work is going, before
/// anything is done. It passes when that work ends, so it is a [Refusal::passing].
pub(crate) const TUI_WAITS_FOR_WORK: &str = "Wait for the current run and queued or background work to finish before opening the session in the terminal.";
/// `not_available` from `open_tui` after the engine session was stopped (its sign-ins declined):
/// given after something was done, so it is an unmarked [Refusal::new] and the command dedupe
/// replays it.
pub(crate) const TUI_OPEN_FAILED: &str = "Could not open the session's terminal UI.";

/// Whose run waits for a slot: a person's input goes first, a child's result next, the rest last.
pub(super) fn priority_of(source: &InputSource) -> Priority {
    match source {
        InputSource::User | InputSource::Slack { .. } => Priority::Human,
        InputSource::Child { .. } => Priority::Child,
        InputSource::System => Priority::Background,
    }
}

pub(super) fn input_mode_for(mode: FollowUpMode) -> InputMode {
    match mode {
        FollowUpMode::Steer => InputMode::Steer,
        FollowUpMode::Followup | FollowUpMode::Unknown(_) => InputMode::Followup,
        FollowUpMode::Collect => InputMode::Collect,
    }
}

/// The persisted `request.opened` summary of a sign-in. It is constant: an engine message can
/// carry codes or tokens in forms no redaction reliably finds (URL paths, `mailto:`, brackets in
/// a path, bare codes), so none of it goes to `goat.jsonl`. The message and link stay in memory
/// only ([crate::core::SigninLink]).
pub(super) const SIGNIN_SUMMARY: &str = "Sign in to continue";
/// Least time between two provider re-probes an engine's AuthRequired triggers on one thread.
pub(super) const AUTH_REPROBE_EVERY: std::time::Duration = std::time::Duration::from_secs(5);
/// Queued work held by the session's terminal UI looks again this often when no terminal event
/// arrives (core offline or an event missed); normally a `finished` event wakes it at once.
pub(super) const TUI_RECHECK: std::time::Duration = std::time::Duration::from_secs(30);
/// Item id prefix of a runless engine request (`SessionRequestOpened`): marks it across a
/// restart, when the session that raised it is gone.
pub(crate) const SESSION_REQUEST_ITEM_PREFIX: &str = "engine-session:";
/// `clientRequestId` prefix of an engine continuation input (`continuation:<key>`).
pub(super) const CONTINUATION_PREFIX: &str = "continuation:";

/// Turns of one engine session remembered for late items.
pub(super) const TURN_RUNS_KEPT: usize = 64;

/// An engine-native subagent of the session: the turn it came from (unknown = `None`) and
/// when it reported its end, if it did.
pub(super) struct LiveSubagent {
    pub(super) origin: Option<String>,
    pub(super) ended: Option<Instant>,
}

/// A subagent status after which nothing more happens.
pub(super) fn is_terminal(status: goat2_contracts::TurnItemStatus) -> bool {
    use goat2_contracts::TurnItemStatus as S;
    matches!(
        status,
        S::Completed | S::Failed | S::Cancelled | S::Interrupted
    )
}

/// The parent's wake input for a child result. The clientRequestId names (child, child run).
pub(crate) fn wake_input(outcome: &ChildOutcome, child_title: &str) -> NewInput {
    let status = serde_json::to_value(&outcome.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let text = format!(
        "[child thread {} \"{}\" finished: {}]\n{}",
        outcome.child_thread_id, child_title, status, outcome.summary
    );
    NewInput {
        caller_run: None,
        from: InputSource::Child {
            thread_id: outcome.child_thread_id.clone(),
        },
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text,
        attachments: Vec::new(),
        mode: None,
        client_request_id: format!(
            "child:{}:{}",
            outcome.child_thread_id,
            outcome
                .child_run_id
                .as_ref()
                .map_or("restart", |r| r.as_str())
        ),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
    }
}

/// The reason a failed engine start records: one "engine start failed:" prefix whatever the
/// error (a StartFailed error already names it in its Display).
pub(super) fn start_failure(error: &crate::engine::EngineError) -> String {
    match error {
        crate::engine::EngineError::StartFailed(reason) => format!("engine start failed: {reason}"),
        other => format!("engine start failed: {other}"),
    }
}

/// The resend request a run that never reached the engine opens (an engine start that failed
/// or was declined). Written before that run's run.finished in the same append: the store then
/// holds the run's still-queued inputs behind it (structure: Fold resend rule), and the person
/// chooses resend (safe, nothing was sent) or drop.
pub(super) fn start_failed_hold(run_id: &RunId) -> LogEvent {
    LogEvent::RequestOpened(RequestOpened {
        computer_use_app: None,
        opened_at: None,
        request_id: crate::store::resend_request_id(run_id),
        run_id: Some(run_id.clone()),
        item_id: None,
        kind: RequestKind::Resend,
        summary: "The engine could not start. Retry or drop?".to_owned(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    })
}

/// v1's worker profile `maxLanes` (packages/contracts/src/permissionProfiles.ts:43 @ 916b5ccc1b2):
/// a worker's native subagents may research and review (RoleTemplates.ts:64), although it cannot
/// start GOAT children.
pub(super) const WORKER_NATIVE_SUBAGENTS: u32 = 3;

/// The most engine-native subagents a thread's engine may run (GOAT v1 goatclaw `maxLanes` as
/// `nativeSubagentLimit`, apps/server/src/orchestration-v2/goatSessionConfig.ts:10-26 @
/// 916b5ccc1b2), as v1 with goatclaw on (lane E): a person's thread gets its child budget (4,
/// between v1's worker 3 and manager 6); a worker gets v1's worker profile
/// ([WORKER_NATIVE_SUBAGENTS]); a bot thread none, as v1's bot session (`sessionNativeSubagentLimit`
/// 0), and delegates through workers; a kind this build does not know none (fail closed).
pub(super) fn native_subagent_limit(
    kind: &goat2_contracts::ThreadKind,
    max_children: usize,
) -> u32 {
    match kind {
        goat2_contracts::ThreadKind::User => u32::try_from(max_children).unwrap_or(u32::MAX),
        goat2_contracts::ThreadKind::Worker => WORKER_NATIVE_SUBAGENTS,
        _ => 0,
    }
}

/// Queued inputs no run carries yet.
pub(super) fn pending_in(fold: &goat2_contracts::Fold) -> Vec<QueuedInput> {
    fold.queued_inputs
        .iter()
        .filter(|q| !fold.active_run_input_ids.contains(&q.input_id))
        .cloned()
        .collect()
}

/// Ambiguous deliveries wait for a person (a resend request or held inputs).
pub(super) fn resend_blocked_in(fold: &goat2_contracts::Fold) -> bool {
    !fold.held_inputs.is_empty()
        || fold
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend)
}

/// Inputs for the next run: an interrupt input alone; else the head, plus following child
/// results (coalesced wake) or following collect inputs.
pub(super) fn take_batch(pending: &[QueuedInput]) -> Vec<QueuedInput> {
    if let Some(q) = pending.iter().find(|q| q.mode == InputMode::Interrupt) {
        return vec![q.clone()];
    }
    let Some(head) = pending.first() else {
        return Vec::new();
    };
    let same: fn(&QueuedInput, &QueuedInput) -> bool = match (&head.source, &head.mode) {
        (InputSource::Child { .. }, _) => |_, q| matches!(q.source, InputSource::Child { .. }),
        (_, InputMode::Collect) => |_, q| q.mode == InputMode::Collect,
        _ => return vec![head.clone()],
    };
    pending
        .iter()
        .take_while(|q| same(head, q))
        .cloned()
        .collect()
}
