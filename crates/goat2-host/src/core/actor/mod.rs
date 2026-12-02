//! Per-thread actor: the thread's mailbox and lane.
//!
//! One run at a time. Queue state lives in the store's fold (`queuedInputs`, `heldInputs`), so
//! a restart resumes it; the actor keeps only what dies with the process: the engine session,
//! the run slot, the Stop hold and timers.
//!
//! Follow-up semantics follow GOAT v1 (`docs/lanes/PART1.md`, PRD runtime.md):
//! - `steer` into a running turn; a steer the engine declines after admission stays queued and
//!   runs as the next turn with the same inputId (v1 `EffectWorker.ts:310-360`).
//! - `followup` waits for the next turn; `collect` merges inputs within the collect window.
//! - `interrupt` (explicit "stop and send") interrupts the turn and goes first.
//! - Stop interrupts the turn, holds the queue and stops wait-mode children; async children keep
//!   running (v1 `ChildNeedsStop.ts`, `orchestrationV2.ts:3231-3242`). The next user input or
//!   `resume_queue` releases the hold.

mod dispatch;
mod events;
mod finish;
mod msg;
mod phase;
mod prepare;
mod redact;
mod requests;
mod session;
mod start;
mod turn_start;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Instant;

use goat2_contracts::{
    ChildResultStatus, InputId, ItemId, LogEvent, RequestId, RunId, RunOutcome, ThreadCard,
    ThreadId,
};
use tokio::sync::mpsc;

use crate::api::Reason;
use crate::core::Host;

#[allow(unused_imports)]
pub(crate) use msg::{ForkHeadGuard, acquire_fork_head};
pub use msg::{InputAck, Msg, NewInput, QueueEdit, Refusal, Reply, Resolution};
#[allow(unused_imports)]
pub(crate) use phase::{
    SESSION_REQUEST_ITEM_PREFIX, TUI_HOLDS, TUI_OPEN_FAILED, TUI_WAITS_FOR_WORK, wake_input,
};
pub(super) use redact::{
    json_values_occur, json_values_redacted, redact_approval_item, redact_tool_output_values,
};

use phase::{
    LiveSubagent, Phase, RunSteers, SETTLE_AFTER_RUN_WAIT, Session, SettleAfter, fenced_refusal,
    pending_in,
};

struct Actor {
    host: Host,
    id: ThreadId,
    parent: Option<ThreadId>,
    /// A workspace preparation task is running (P5-W).
    preparing: bool,
    phase: Phase,
    session: Option<Session>,
    /// The task waiting for this thread's run slot; aborting it withdraws the request.
    permit_wait: Option<tokio::task::AbortHandle>,
    pgen: u64,
    held: bool,
    fork_holds: std::collections::HashSet<String>,
    /// The run's shared hold on its working folder (worktree/lease.rs): from just before the
    /// engine starts the run until the run ends, so cleanup never moves the folder under it.
    workspace_hold: Option<crate::worktree::lease::SharedHold>,
    portable_delivered: bool,
    /// A queued start picked this input to run alone; the Stop hold stays for the rest. The run
    /// that starts with it consumes it; a Stop clears it.
    start_only: Option<InputId>,
    /// That queued start's answer, until its run.started is written or the start waits.
    start_reply: Option<Reply<Option<RunId>>>,
    /// Inputs admitted to start (`input.accepted startsRun`) may still be waiting for their run;
    /// [Actor::withdraw_starts] reads the fold only while this is set.
    starts_admitted: bool,
    /// The run slot looked free when this start asked for it (a waiting permit otherwise means
    /// the run waits for admission: its inputs are queued, not starting).
    start_admitted: bool,
    /// A cancelled start can still return a live process. Keep the hand-off fenced until reaped.
    pending_starts: usize,
    /// Read the durable TUI marker on the first admission and after every hand-off attempt.
    tui_check_needed: bool,
    /// Queued work waits for the terminal UI: one waiter is armed (see [Msg::TuiReleased]).
    tui_wait_armed: bool,
    not_before: Option<Instant>,
    idle_gen: u64,
    /// When an engine's AuthRequired last re-probed this thread's provider instance.
    auth_reprobed_at: Option<Instant>,
    /// `signin` requests the engine raised outside any turn, closed when the session ends.
    session_signins: Vec<RequestId>,
    /// In-turn `signin` requests preserved across a failed turn (`TurnFinished(Failed)`) so the
    /// person can still see and answer them; closed on a later completed/interrupted run, a
    /// replacement `AuthRequired`, or when the engine session stops.
    preserved_signins: Vec<RequestId>,
    signin_keys: Vec<(RequestId, String)>,
    /// Engine sign-in keys whose decline failed: retried at the next run end and before the
    /// engine stops, so no engine request is left waiting without a retry.
    undeclined_signin_keys: Vec<String>,
    /// Engine sign-in keys already answered or declined in this session. Each key is answered
    /// at most once: later events naming one are ignored.
    settled_signin_keys: std::collections::HashSet<String>,
    /// Runless engine requests of this session (`SessionRequestOpened`): engine key -> request.
    /// Open until the person answers, the engine closes it, or the session ends.
    session_requests: Vec<(String, RequestId)>,
    /// An end-of-turn settle the thread's own agent asked for (`thread.organize` settle during
    /// its turn; v1 ThreadSettlementAfterRun.ts). Kept in memory only, as v1 kept its fiber.
    settle_after: Option<SettleAfter>,
    /// The last run that ended here, its outcome and the steers it took: an end-of-turn settle
    /// asked just as that run ended still applies to it (v1 waits on the run, ended or not).
    last_run_end: Option<(RunId, RunOutcome, RunSteers)>,
    /// Set by [Msg::Delete]: every later message is refused (the thread is gone).
    deleted: bool,
    /// Set by [Msg::Forget]: the host no longer routes to this actor.
    forgotten: bool,
    /// Session request keys already answered or closed in this session (each at most once).
    settled_session_keys: std::collections::HashSet<String>,
    /// Continuation inputs of this session (`ContinuationRequested`): input -> engine key.
    continuations: Vec<(InputId, String)>,
    /// Set when a write to this thread's log fails. A failed write can leave the store refusing
    /// writes until restart, and an engine request nobody can see must not wait: the fenced
    /// thread stops its engine session and starts no run until the host restarts.
    fenced: std::sync::atomic::AtomicBool,
    /// Turns accepted in the current engine session and their runs (newest last, at most
    /// [TURN_RUNS_KEPT] settled ones): items a driver delivers after their turn ended
    /// (background subagents) go to their origin run. A turn with a live subagent is never
    /// evicted, so its subagent's late item always finds its run.
    turn_runs: std::collections::VecDeque<(String, RunId)>,
    /// Items ended runs streamed but never completed, stored as interrupted by
    /// [Actor::finish_run], with their turn: the engine's own item.completed for one of them
    /// arriving late (also after a later run) is not stored a second time. Kept as long as their
    /// turn is in [Actor::turn_runs] (a late item of a forgotten turn is dropped anyway).
    cut_items: std::collections::HashMap<ItemId, String>,
    /// Engine-native subagents still running in this session (non-terminal SubagentUpdate):
    /// subagent id -> the turn it belongs to. The engine is not idle-stopped while any runs
    /// (v1 keeps background subagents alive).
    live_subagents: std::collections::HashMap<String, LiveSubagent>,
    tx: mpsc::UnboundedSender<Msg>,
    /// A new engine session of a bot thread: its first turn carries the brief.
    brief_due: Option<goat2_contracts::EngineRef>,
    /// A bot provider switch requested while the bot thread was busy: running work keeps its
    /// current model, and the switch is applied as soon as the thread becomes idle.
    deferred_bot_switch: Option<goat2_contracts::ModelSelection>,
}

pub(crate) fn spawn(host: Host, card: ThreadCard) -> mpsc::UnboundedSender<Msg> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let parent = card.parent.as_ref().map(|p| p.thread_id.clone());
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(card.kind);
        rt.parent = parent.clone();
    });
    let tracker = host.clone();
    // Only keep a persisted Stop hold when the thread actually has queued inputs waiting across
    // the restart; a Stop pressed on an empty queue leaves no held queue behind.
    let held = if host.is_queue_held(&card.id) {
        let has_queued = host
            .inner
            .store
            .fold(&card.id)
            .is_some_and(|f| !pending_in(&f).is_empty());
        if !has_queued {
            host.set_queue_held(&card.id, false);
        }
        has_queued
    } else {
        false
    };
    let mut actor = Actor {
        host,
        id: card.id.clone(),
        parent,
        preparing: false,
        phase: Phase::Idle,
        session: None,
        permit_wait: None,
        pgen: 0,
        held,
        fork_holds: std::collections::HashSet::new(),
        workspace_hold: None,
        portable_delivered: false,
        start_only: None,
        start_reply: None,
        starts_admitted: false,
        start_admitted: false,
        pending_starts: 0,
        tui_check_needed: true,
        tui_wait_armed: false,
        not_before: None,
        idle_gen: 0,
        auth_reprobed_at: None,
        session_signins: Vec::new(),
        preserved_signins: Vec::new(),
        signin_keys: Vec::new(),
        undeclined_signin_keys: Vec::new(),
        settled_signin_keys: std::collections::HashSet::new(),
        fenced: std::sync::atomic::AtomicBool::new(false),
        turn_runs: std::collections::VecDeque::new(),
        cut_items: std::collections::HashMap::new(),
        live_subagents: std::collections::HashMap::new(),
        session_requests: Vec::new(),
        settled_session_keys: std::collections::HashSet::new(),
        settle_after: None,
        last_run_end: None,
        deleted: false,
        forgotten: false,
        continuations: Vec::new(),
        tx: tx.clone(),
        brief_due: None,
        deferred_bot_switch: None,
    };
    let task = tokio::spawn(async move {
        actor.settle_interrupted_preparation();
        actor.close_stale_session_signins();
        actor.close_stale_session_work().await;
        while let Some(msg) = rx.recv().await {
            let started = Instant::now();
            let label = format!("{msg:?}");
            actor.handle(msg).await;
            // A start that did not become a run (an engine start error, an unstarted run) lets its
            // workspace hold go here, whatever path set the phase back (lane E P3).
            if matches!(actor.phase, Phase::Idle | Phase::WaitingPermit) {
                actor.workspace_hold = None;
            }
            // A deleted thread's actor stays (refusing everything) until the host has deleted the
            // store thread and forgotten it, so no command can find a closed mailbox while the card
            // still exists and spawn a replacement; then it ends once no engine start is still to
            // be answered.
            if actor.deleted {
                if actor.forgotten && actor.pending_starts == 0 {
                    break;
                }
                continue;
            }
            actor.withdraw_stale_starts();
            if actor.deferred_bot_switch.is_some()
                && matches!(actor.phase, Phase::Idle)
                && actor.apply_deferred_bot_switch().await
            {
                actor.maybe_start();
            }
            if actor.is_fenced() {
                actor.settle_fenced().await;
            }
            actor.answer_queued_start();
            actor.sync_runtime();
            let took = started.elapsed();
            if took >= crate::stall::STALL_THRESHOLD {
                actor.host.inner.stall.record(
                    "actor",
                    took.as_millis() as u64,
                    serde_json::json!({ "thread": actor.id, "msg": label }),
                );
            }
        }
    });
    tracker.track(&task);
    tx
}

/// After [Msg::Delete]: every request is answered "thread not found"; engine and timer messages
/// are dropped.
fn refuse_deleted(msg: Msg) {
    let gone = || Refusal::new(Reason::ThreadNotFound, "thread not found");
    match msg {
        Msg::Input(_, reply) => drop(reply.send(Err(gone()))),
        Msg::SwitchProvider { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Stop {
            reply: Some(reply), ..
        } => drop(reply.send(Err(gone()))),
        Msg::ResumeQueue(reply) => drop(reply.send(Err(gone()))),
        Msg::Resolve(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Queue(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Organize(_, reply) => drop(reply.send(Err(gone()))),
        Msg::ArmSettleAfter { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Delete(reply) => drop(reply.send(Err(gone()))),
        Msg::StartQueued(_, reply) => drop(reply.send(Err(gone()))),
        _ => {}
    }
}

impl Actor {
    fn append(&self, events: Vec<LogEvent>) -> Option<crate::store::Appended> {
        match self.host.append(&self.id, events) {
            Ok(a) => Some(a),
            Err(err) => {
                tracing::error!(thread = %self.id, %err, "append failed: fencing the thread");
                self.trip_fence();
                None
            }
        }
    }

    /// A write a command or the run depends on: refused while the thread is fenced, and a
    /// failure fences it (every actor write goes through [Self::append], this, or
    /// [Self::write_durable]).
    fn write(&self, events: Vec<LogEvent>) -> Result<crate::store::Appended, Refusal> {
        self.write_with(events, false)
    }

    /// [Self::write] flushed to disk before it returns (the send boundary `run.started`).
    fn write_durable(&self, events: Vec<LogEvent>) -> Result<crate::store::Appended, Refusal> {
        self.write_with(events, true)
    }

    fn write_with(
        &self,
        events: Vec<LogEvent>,
        durable: bool,
    ) -> Result<crate::store::Appended, Refusal> {
        self.write_with_inner(events, durable)
    }

    /// A write built from the thread's current card and committed only on that card (another
    /// task may write between the read and the write: the auto-settle sweep, a pin, a rename);
    /// built again on the newer card otherwise. Fails like [Self::write].
    fn write_on_card(
        &self,
        build: impl Fn(&ThreadCard) -> Vec<LogEvent>,
    ) -> Result<crate::store::Appended, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        // The read and the append are one step under the thread's write lock: never retried,
        // never lost to another writer (the auto-settle sweep, a pin, a rename).
        match self.host.append_decided(&self.id, |card| build(card)) {
            Ok(Some(appended)) => Ok(appended),
            Ok(None) => Err(Refusal::new(Reason::Internal, "nothing to write")),
            Err(err) => {
                tracing::error!(thread = %self.id, %err, "write failed: fencing the thread");
                self.trip_fence();
                Err(fenced_refusal())
            }
        }
    }

    fn write_with_inner(
        &self,
        events: Vec<LogEvent>,
        durable: bool,
    ) -> Result<crate::store::Appended, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let written = if durable {
            self.host.append_durable(&self.id, events)
        } else {
            self.host.append(&self.id, events)
        };
        written.map_err(|err| {
            tracing::error!(thread = %self.id, %err, "write failed: fencing the thread");
            self.trip_fence();
            fenced_refusal()
        })
    }

    /// Persist and update the Stop-held queue flag so queued messages stay held across restarts
    /// until explicitly resumed, superseded by a new send, or emptied.
    fn set_held(&mut self, held: bool) {
        if self.held == held {
            return;
        }
        self.held = held;
        self.host.set_queue_held(&self.id, held);
    }

    /// Fence the thread: no further write or run until the host restarts. Shown to callers
    /// through the runtime snapshot; the actor loop stops the engine and settles the phase.
    /// Every caller is a failed log write. Tripping writes nothing, so the card is republished
    /// at the same cardSeq with `fenced` set (C5-3); the first trip's time and reason stay.
    fn trip_fence(&self) {
        self.fenced.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut first = false;
        self.host.runtime_update(&self.id, |rt| {
            if rt.fenced.is_none() {
                first = true;
                rt.fenced = Some(goat2_contracts::ThreadFence {
                    at: goat2_contracts::IsoDateTime(crate::util::now_rfc3339()),
                    reason: goat2_contracts::FenceReason::LogWriteFailed,
                });
            }
        });
        // Read after the fence is recorded: a card published meanwhile is served with it too.
        if first && let Some(card) = self.host.inner.store.card(&self.id) {
            let _ = self
                .host
                .inner
                .cards_tx
                .send(crate::api::CardUpdate::Refreshed(Arc::new(
                    self.host.with_fence(card),
                )));
        }
    }

    fn active_run_id(&self) -> Option<RunId> {
        match &self.phase {
            Phase::Running(run) => Some(run.run_id.clone()),
            _ => None,
        }
    }

    fn sync_runtime(&self) {
        let busy = !matches!(self.phase, Phase::Idle) || !self.pending().is_empty();
        let running = self.active_run_id();
        let stopping = matches!(&self.phase, Phase::Running(run) if run.stopping);
        let run_slot = match &self.phase {
            Phase::Running(run) => Some(run.permit.slot()),
            _ => None,
        };
        let alive = self.session.is_some();
        let pgen = self.pgen;
        let live_subagents = self
            .live_subagents
            .values()
            .filter(|s| s.ended.is_none())
            .count();
        self.host.runtime_update(&self.id, |rt| {
            rt.busy = busy;
            // A run whose start gate is not bound yet (engine reports TurnStarted) is not the
            // active run for GOAT calls; once no run is running, a leftover gate is refused.
            let active = match (&running, &rt.start_gate) {
                (Some(run), Some(gate)) if gate.run_id == *run => {
                    (gate.current() == crate::core::GateState::Bound).then(|| run.clone())
                }
                (Some(run), _) => Some(run.clone()),
                (None, _) => {
                    if let Some(gate) = rt.start_gate.take() {
                        gate.state.send_if_modified(crate::core::refuse);
                    }
                    None
                }
            };
            if rt.active_run != active {
                rt.report = None;
                rt.notified.clear();
                rt.last_answer.clear();
            }
            let bound = active.is_some();
            if let Some(turn) = match &self.phase {
                Phase::Running(run) if bound && !run.turn_id.is_empty() => {
                    Some(run.turn_id.clone())
                }
                _ => None,
            } {
                rt.screen_turn_id = Some(turn);
            }
            if !bound {
                rt.screen_turn_id = None;
            }
            rt.active_run = active;
            rt.stopping = stopping;
            rt.run_slot = if bound { run_slot } else { None };
            rt.session_alive = alive;
            rt.process_generation = pgen;
            rt.live_subagents = live_subagents;
        });
    }

    async fn handle(&mut self, msg: Msg) {
        if self.deleted {
            match msg {
                // A start answered after the delete: on_started sees the old pgen, shuts the engine
                // down and settles the host's start record (never left holding a process group).
                Msg::Started {
                    pgen,
                    start,
                    result,
                    usage_epoch,
                    approval_guards,
                } => {
                    self.on_started(pgen, start, result, usage_epoch, approval_guards)
                        .await;
                    self.pending_starts -= 1;
                }
                Msg::Forget => self.forgotten = true,
                other => refuse_deleted(other),
            }
            return;
        }
        match msg {
            Msg::Delete(reply) => {
                // v1 cancels queued, starting and active runs (ThreadDeletion.ts:70-88). A run
                // going ends as interrupted, so a waiting parent hears the child ended
                // (after_run); a slot wait is withdrawn and a start in progress is fenced, as
                // stop() does.
                self.settle_after = None;
                match self.phase {
                    Phase::Running(_) => {
                        self.finish_run(
                            RunOutcome::Interrupted,
                            Some("the thread was deleted".to_owned()),
                        )
                        .await;
                    }
                    Phase::WaitingPermit | Phase::Starting(_) => {
                        self.stop(true).await;
                    }
                    Phase::Idle => {}
                }
                self.stop_session("deleted").await;
                self.set_held(false);
                // A queued start still deciding (its engine start admitted) never starts now:
                // answer it here, since a deleted actor answers nothing else until it ends, which
                // waits for that engine start.
                self.start_only = None;
                if let Some(reply) = self.start_reply.take() {
                    let _ = reply.send(Err(Refusal::new(
                        Reason::ThreadNotFound,
                        "the thread was deleted",
                    )));
                }
                self.deleted = true;
                let _ = reply.send(Ok(()));
            }
            // Only sent after Msg::Delete (handled above for a deleted actor).
            Msg::Forget => {}
            Msg::AcquireForkHead {
                id,
                expected_engine_ref,
                expected_seq,
                reply,
            } => {
                let valid = matches!(self.phase, Phase::Idle)
                        && !self.held
                        && !self.is_fenced()
                        && !self.resend_blocked()
                        && self.fork_holds.is_empty()
                        // Queued input could otherwise advance the native head while it is held.
                        && self.pending().is_empty()
                        && self.host.inner.store.card(&self.id).is_some_and(|card| {
                            card.engine_ref.as_ref() == Some(&expected_engine_ref)
                        })
                        && self.host.inner.store.last_seq(&self.id) == Some(expected_seq);
                if valid {
                    self.fork_holds.insert(id.clone());
                    if reply.send(Ok(())).is_err() {
                        self.fork_holds.remove(&id);
                        self.maybe_start();
                    }
                } else {
                    let _ = reply.send(Err(Refusal::new(
                        Reason::NotAvailable,
                        "source head is busy or changed",
                    )));
                }
            }
            Msg::ReleaseForkHead { id } => {
                if self.fork_holds.remove(&id) {
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
            }
            Msg::Input(input, reply) => {
                let result = match self.check_tui_free().await {
                    Ok(()) => self.accept(input).await,
                    Err(refusal) => Err(refusal),
                };
                let _ = reply.send(result);
            }
            Msg::Wake(input, reply) => {
                let result = self.accept(input).await;
                let _ = reply.send(result);
            }
            Msg::TuiReleased => {
                self.tui_wait_armed = false;
                self.maybe_start();
            }
            Msg::SwitchProvider {
                selection,
                defer_if_busy,
                runtime_mode,
                follow_up_mode,
                reply,
            } => {
                let result = Box::pin(self.switch_provider(
                    selection,
                    defer_if_busy,
                    runtime_mode,
                    follow_up_mode,
                ))
                .await;
                let _ = reply.send(result);
            }
            Msg::OpenTui(size, reply) => {
                let result = self.open_tui(size).await;
                let _ = reply.send(result);
            }
            Msg::Interrupt {
                run_id,
                hold,
                reason,
                stopped_by,
                reply,
            } => {
                let outcome = self.interrupt(run_id, hold, reason, stopped_by).await;
                let _ = reply.send(Ok(outcome));
            }
            Msg::Stop { hold, reply } => {
                let stopped = self.stop(hold).await;
                if let Some(reply) = reply {
                    let _ = reply.send(Ok(stopped));
                }
            }
            Msg::ResumeQueue(reply) => {
                let result = self.check_tui_free().await;
                if result.is_ok() {
                    self.set_held(false);
                    self.apply_deferred_bot_switch().await;
                    self.maybe_start();
                }
                let _ = reply.send(result);
            }
            Msg::StartQueued(input_id, reply) => self.start_queued(input_id, reply).await,
            Msg::Resolve(resolution, reply) => {
                let result = self.resolve(resolution).await;
                let _ = reply.send(result);
                self.apply_deferred_bot_switch().await;
                self.maybe_start();
            }
            Msg::Queue(edit, reply) => {
                let result = self.edit_queue(edit).await;
                let _ = reply.send(result);
                self.apply_deferred_bot_switch().await;
                self.maybe_start();
            }
            Msg::Organize(op, reply) => {
                let result = self.organize(op).await;
                let _ = reply.send(result);
                self.apply_deferred_bot_switch().await;
                self.maybe_start();
            }
            Msg::ArmSettleAfter { run_id, reply } => {
                // The run is going (or published and still starting: no steer yet). A repeat
                // re-arms the same run (v1: it settles that run once however often it is
                // armed); steers count from the newest request.
                let steers = match &self.phase {
                    Phase::Running(run) if run.run_id == run_id => {
                        Some((run.steers.accepted, run.steered.clone()))
                    }
                    _ if self
                        .host
                        .runtime_of(&self.id)
                        .and_then(|rt| rt.active_run)
                        .as_ref()
                        == Some(&run_id) =>
                    {
                        Some((0, Vec::new()))
                    }
                    _ => None,
                };
                let ended = self
                    .last_run_end
                    .clone()
                    .filter(|(ended, ..)| *ended == run_id);
                let armed = if let Some((steers, unread)) = steers {
                    self.settle_after = Some(SettleAfter {
                        run_id,
                        steers,
                        unread,
                        run_done: false,
                        deadline: Instant::now() + SETTLE_AFTER_RUN_WAIT,
                    });
                    true
                } else if let Some((ended, outcome, steers)) = ended {
                    // The run ended just before this reached the actor: decide as at its end
                    // (no steer can follow the request).
                    self.settle_after = Some(SettleAfter {
                        run_id: ended.clone(),
                        steers: steers.accepted,
                        unread: Vec::new(),
                        run_done: false,
                        deadline: Instant::now() + SETTLE_AFTER_RUN_WAIT,
                    });
                    self.settle_after_run_ended(&ended, &outcome, &steers);
                    self.try_settle_after().await;
                    true
                } else {
                    false
                };
                let _ = reply.send(Ok(armed));
            }
            Msg::ChildResult {
                outcome,
                delivered_in_wait,
            } => self.child_result(outcome, delivered_in_wait).await,
            Msg::Permit(permit) => self.on_permit(permit).await,
            Msg::Started {
                pgen,
                start,
                result,
                usage_epoch,
                approval_guards,
            } => {
                self.on_started(pgen, start, result, usage_epoch, approval_guards)
                    .await;
                self.pending_starts -= 1;
            }
            Msg::Engine { pgen, event } => {
                if pgen == self.pgen {
                    self.on_engine(event).await;
                }
            }
            Msg::Tick => self.maybe_start(),
            Msg::Settled => {
                let settled = self.host.inner.store.card(&self.id).is_some_and(|c| {
                    c.settled_override == Some(goat2_contracts::SettledOverride::Settled)
                });
                if settled && matches!(self.phase, Phase::Idle) && self.session.is_some() {
                    self.stop_session("settled").await;
                }
            }
            Msg::Prepared(result) => self.on_prepared(result),
            Msg::PreparationCreated(created) => self.on_preparation_created(&created),
            Msg::RetryPreparation(reply) => {
                let result = self.retry_preparation();
                let _ = reply.send(result);
            }
            Msg::IdleCheck(gen_) => {
                if gen_ == self.idle_gen
                    && matches!(self.phase, Phase::Idle)
                    && self.session.is_some()
                {
                    self.prune_ended_subagents();
                    if !self.session_requests.is_empty() {
                        // An open runless request lives as long as its session: the person may
                        // still answer it, so the engine keeps running. Look again later.
                        self.arm_idle();
                    } else if self.live_subagents.is_empty() {
                        self.stop_session("idle").await;
                    } else if self.live_subagents.values().all(|s| s.ended.is_some()) {
                        // Only finished items are still on the way: look again later.
                        self.arm_idle();
                    }
                }
            }
            Msg::StopIdleForWorkspace(reply) => {
                self.prune_ended_subagents();
                let busy = !matches!(self.phase, Phase::Idle)
                    || self.pending_starts > 0
                    || !self.session_requests.is_empty()
                    || !self.live_subagents.is_empty();
                if busy {
                    let _ = reply.send(Err(Refusal::new(Reason::NotAllowed, "thread is busy")));
                } else {
                    if self.session.is_some() {
                        self.stop_session("workspace restored").await;
                    }
                    let _ = reply.send(Ok(()));
                }
            }
            Msg::RestartIfStale(reply) => {
                // Busy threads are skipped: the check in on_permit catches them before their
                // next turn. An ask read after its deadline (the asker gave up and counted it
                // as not stopped) is skipped too.
                let stop = !reply.is_closed()
                    && matches!(self.phase, Phase::Idle)
                    && self.pending_starts == 0
                    && self.stale_session_restartable();
                if stop {
                    tracing::info!(thread = %self.id, "the provider program changed: stopping the idle engine session");
                    self.stop_session("the provider program changed").await;
                }
                let _ = reply.send(Ok(stop));
            }
            Msg::MemoryLimit { pgen, bytes } => {
                if pgen == self.pgen && self.session.is_some() {
                    self.host.inner.stall.note(
                        "memory_limit",
                        serde_json::json!({ "thread": self.id, "rssBytes": bytes }),
                    );
                    self.stop_session("memory_limit").await;
                    if matches!(self.phase, Phase::Running(_)) {
                        self.finish_run(RunOutcome::Failed, Some("memory_limit".to_owned()))
                            .await;
                    }
                }
            }
        }
    }

    fn is_fenced(&self) -> bool {
        self.fenced.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether the MCP caller's run may still write: for this thread, its running run, not
    /// stopping, same process generation, not fenced; for another thread, the published active
    /// run (which can end right after this read).
    fn caller_live(&self, caller: &crate::core::commands::CallerRun) -> bool {
        let runtime = self.host.runtime_of(&caller.thread_id);
        if caller.thread_id == self.id {
            !self.is_fenced()
                && matches!(&self.phase, Phase::Running(run) if run.run_id == caller.run_id && !run.stopping)
                && runtime.is_some_and(|rt| {
                    rt.process_generation == caller.process_generation && rt.fenced.is_none()
                })
        } else {
            caller.published_live(runtime.as_ref())
        }
    }

    // ------------------------------------------------------------------ session lifetime

    /// After the fence tripped: stop the engine (its session sign-ins close with it) and settle
    /// the run phase in memory. No `run.finished` is faked: the store settles the run at the
    /// next start like any run cut off by a crash.
    async fn settle_fenced(&mut self) {
        self.stop_screen().await;
        if self.session.is_some() {
            self.stop_session("the thread log could not be written")
                .await;
            // Text that was streaming will never complete: later subscribers must not see it.
            self.host.stream_clear(&self.id);
        }
        if !matches!(self.phase, Phase::Idle) {
            let run_id = match &self.phase {
                Phase::Running(run) => Some(run.run_id.clone()),
                _ => None,
            };
            // Dropping the permit (Running, Starting) or abandoning the wait releases the slot.
            self.phase = Phase::Idle;
            self.host.runtime_update(&self.id, |rt| {
                rt.active_run = None;
                rt.stopping = false;
                rt.run_slot = None;
            });
            if let Some(run_id) = run_id {
                // The run gets no run.finished (the log takes no writes until restart), but a
                // waiting parent must not wait for a restart: it is told now that the run
                // failed, its wait-mode children stop, and the wait mode is forgotten.
                self.stop_wait_children(&run_id);
                self.host.forget_wait_mode(&run_id);
                self.after_run(
                    Some(run_id),
                    ChildResultStatus::Failed,
                    Some("the thread log could not be written"),
                )
                .await;
            }
        }
    }
}
