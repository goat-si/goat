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

use goat2_contracts::{ChildResultStatus, LogEvent, RunId, RunOutcome, ThreadCard, ThreadId};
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
    ActorPhase, FencedState, ForkState, InterruptedBy, QueueState, SETTLE_AFTER_RUN_WAIT,
    SessionState, SettleAfter, SettleState, StoppingState, StoppingTransition, TuiState,
    fenced_refusal, pending_in,
};

struct Actor {
    host: Host,
    id: ThreadId,
    parent: Option<ThreadId>,
    phase: ActorPhase,
    queue: QueueState,
    session: SessionState,
    tui: TuiState,
    fork: ForkState,
    settle: SettleState,
    tx: mpsc::UnboundedSender<Msg>,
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
        phase: ActorPhase::Idle,
        queue: QueueState {
            held,
            ..QueueState::default()
        },
        session: SessionState::default(),
        tui: TuiState::default(),
        fork: ForkState::default(),
        settle: SettleState::default(),
        tx: tx.clone(),
    };
    let task = tokio::spawn(async move {
        actor.settle_interrupted_preparation();
        actor.close_stale_session_signins();
        actor.close_stale_session_work().await;
        while let Some(msg) = rx.recv().await {
            let started = Instant::now();
            let label = format!("{msg:?}");
            actor.handle(msg).await;
            // A deleted thread's actor stays (refusing everything) until the host has deleted the
            // store thread and forgotten it, so no command can find a closed mailbox while the card
            // still exists and spawn a replacement; then it ends once no engine start is still to
            // be answered.
            if let ActorPhase::Deleted { forgotten } = actor.phase {
                if forgotten && actor.session.pending_starts == 0 {
                    break;
                }
                continue;
            }
            actor.withdraw_stale_starts();
            if actor.session.deferred_bot_switch.is_some()
                && actor.phase.is_idle()
                && actor.apply_deferred_bot_switch().await
            {
                actor.maybe_start();
            }
            if matches!(
                actor.phase,
                ActorPhase::Fenced(FencedState {
                    needs_settle: true,
                    ..
                })
            ) {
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

/// After [Msg::Delete]: EVERY reply-bearing request is answered "thread not found" (no wildcard
/// arm so new variants cannot silently drop reply channels, H5); engine and timer messages are
/// dropped.
fn refuse_deleted(msg: Msg) {
    let gone = || Refusal::new(Reason::ThreadNotFound, "thread not found");
    match msg {
        Msg::AcquireForkHead { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Input(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Wake(_, reply) => drop(reply.send(Err(gone()))),
        Msg::OpenTui(_, reply) => drop(reply.send(Err(gone()))),
        Msg::SwitchProvider { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::StopIdleForWorkspace(reply) => drop(reply.send(Err(gone()))),
        Msg::Interrupt { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Stop {
            reply: Some(reply), ..
        } => drop(reply.send(Err(gone()))),
        Msg::ResumeQueue(reply) => drop(reply.send(Err(gone()))),
        Msg::StartQueued(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Resolve(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Queue(_, reply) => drop(reply.send(Err(gone()))),
        Msg::Organize(_, reply) => drop(reply.send(Err(gone()))),
        Msg::ArmSettleAfter { reply, .. } => drop(reply.send(Err(gone()))),
        Msg::Delete(reply) => drop(reply.send(Err(gone()))),
        Msg::RetryPreparation(reply) => drop(reply.send(Err(gone()))),
        Msg::RestartIfStale(reply) => drop(reply.send(Err(gone()))),
        Msg::ReleaseForkHead { .. }
        | Msg::TuiReleased
        | Msg::Stop { reply: None, .. }
        | Msg::Forget
        | Msg::ChildResult { .. }
        | Msg::Permit(_)
        | Msg::Started { .. }
        | Msg::Engine { .. }
        | Msg::Tick
        | Msg::Prepared(_)
        | Msg::PreparationCreated(_)
        | Msg::IdleCheck(_)
        | Msg::Settled
        | Msg::MemoryLimit { .. } => {}
    }
}

impl Actor {
    fn append(&mut self, events: Vec<LogEvent>) -> Option<crate::store::Appended> {
        if self.is_fenced() {
            return None;
        }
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
    fn write(&mut self, events: Vec<LogEvent>) -> Result<crate::store::Appended, Refusal> {
        self.write_with(events, false)
    }

    /// [Self::write] flushed to disk before it returns (the send boundary `run.started`).
    fn write_durable(&mut self, events: Vec<LogEvent>) -> Result<crate::store::Appended, Refusal> {
        self.write_with(events, true)
    }

    fn write_with(
        &mut self,
        events: Vec<LogEvent>,
        durable: bool,
    ) -> Result<crate::store::Appended, Refusal> {
        self.write_with_inner(events, durable)
    }

    /// A write built from the thread's current card and committed only on that card (another
    /// task may write between the read and the write: the auto-settle sweep, a pin, a rename);
    /// built again on the newer card otherwise. Fails like [Self::write].
    fn write_on_card(
        &mut self,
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
        &mut self,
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
        match written {
            Ok(appended) => Ok(appended),
            Err(err) => {
                tracing::error!(thread = %self.id, %err, "write failed: fencing the thread");
                self.trip_fence();
                Err(fenced_refusal())
            }
        }
    }

    /// Persist and update the Stop-held queue flag so queued messages stay held across restarts
    /// until explicitly resumed, superseded by a new send, or emptied.
    fn set_held(&mut self, held: bool) {
        if self.queue.held == held {
            return;
        }
        self.queue.held = held;
        self.host.set_queue_held(&self.id, held);
    }

    /// Fence the thread: no further write or run until the host restarts. Shown to callers
    /// through the runtime snapshot; the actor loop stops the engine and settles the phase.
    /// Every caller is a failed log write. Tripping writes nothing, so the card is republished
    /// at the same cardSeq with `fenced` set (C5-3); the first trip's time and reason stay.
    fn trip_fence(&mut self) {
        self.transition_to_fenced();
    }

    /// Exhaustively transition into terminal `ActorPhase::Fenced` (H2/H8): drops any
    /// `PermitWaitGuard`, withdraws `sched`, bumps `pgen` and revokes tokens if a process start
    /// was in flight, drops any RAII `workspace_hold` / `RunPermit`, refuses `rt.start_gate`
    /// synchronously before any `.await`, and answers any pending `queued_start` reply.
    pub(super) fn transition_to_fenced(&mut self) {
        if matches!(
            self.phase,
            ActorPhase::Fenced(_) | ActorPhase::Deleted { .. }
        ) {
            return;
        }
        let prev = std::mem::replace(
            &mut self.phase,
            ActorPhase::Fenced(FencedState {
                interrupted_run: None,
                needs_settle: true,
            }),
        );
        let interrupted_run = match prev {
            ActorPhase::Idle | ActorPhase::Preparing => None,
            ActorPhase::WaitingPermit(waiting) => {
                drop(waiting);
                self.host.inner.sched.withdraw(&self.id);
                None
            }
            ActorPhase::StartingProcess(starting) => {
                drop(starting);
                self.session.pgen += 1;
                self.host.revoke_tokens(&self.id);
                None
            }
            ActorPhase::StartingTurn(starting) => {
                let run_id = starting.run_id.clone();
                drop(starting);
                Some(run_id)
            }
            ActorPhase::Running(run) => {
                let run_id = run.run_id.clone();
                drop(run);
                Some(run_id)
            }
            ActorPhase::Stopping(stopping) => {
                let run_id = stopping.run.run_id.clone();
                drop(stopping);
                Some(run_id)
            }
            ActorPhase::Fenced(_) | ActorPhase::Deleted { .. } => unreachable!("returned early"),
        };
        self.phase = ActorPhase::Fenced(FencedState {
            interrupted_run,
            needs_settle: true,
        });
        self.queue.start_only = None;
        if let Some(reply) = self.queue.start_reply.take() {
            let _ = reply.send(Ok(None));
        }
        let mut first = false;
        self.host.runtime_update(&self.id, |rt| {
            if rt.fenced.is_none() {
                first = true;
                rt.fenced = Some(goat2_contracts::ThreadFence {
                    at: goat2_contracts::IsoDateTime(crate::util::now_rfc3339()),
                    reason: goat2_contracts::FenceReason::LogWriteFailed,
                });
            }
            // Synchronously refuse any waiting start_gate and clear active run before any `.await`.
            if let Some(gate) = rt.start_gate.take() {
                gate.state.send_if_modified(crate::core::refuse);
            }
            rt.active_run = None;
            rt.stopping = false;
            rt.run_slot = None;
            rt.screen_turn_id = None;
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

    /// Transition `Running` -> `Stopping` (or keep existing `Stopping` without overwriting its
    /// first `interrupted_by`), synchronously setting `rt.stopping = true` and refusing any
    /// waiting `rt.start_gate` before any `.await` (H7 / E-RACE).
    pub(super) fn transition_to_stopping(
        &mut self,
        no_cascade: bool,
        interrupted_by: Option<InterruptedBy>,
        fill_if_empty: bool,
    ) -> StoppingTransition {
        match &mut self.phase {
            ActorPhase::Running(_) => {
                let ActorPhase::Running(run) = std::mem::replace(&mut self.phase, ActorPhase::Idle)
                else {
                    unreachable!("matched Running");
                };
                let run_id = run.run_id.clone();
                let turn_id = run.turn_id.clone();
                self.phase = ActorPhase::Stopping(StoppingState {
                    run,
                    no_cascade,
                    interrupted_by: interrupted_by.map(Box::new),
                });
                self.host.runtime_update(&self.id, |rt| {
                    rt.stopping = true;
                    if let Some(gate) = rt.start_gate.take() {
                        gate.state.send_if_modified(crate::core::refuse);
                    }
                });
                StoppingTransition::NewlyStopping { run_id, turn_id }
            }
            ActorPhase::Stopping(stopping) => {
                if no_cascade {
                    stopping.no_cascade = true;
                }
                if fill_if_empty
                    && stopping.interrupted_by.is_none()
                    && let Some(by) = interrupted_by
                {
                    stopping.interrupted_by = Some(Box::new(by));
                }
                self.host.runtime_update(&self.id, |rt| {
                    rt.stopping = true;
                    if let Some(gate) = rt.start_gate.take() {
                        gate.state.send_if_modified(crate::core::refuse);
                    }
                });
                StoppingTransition::AlreadyStopping {
                    run_id: stopping.run.run_id.clone(),
                    turn_id: stopping.run.turn_id.clone(),
                }
            }
            _ => StoppingTransition::NotRunning,
        }
    }

    fn active_run_id(&self) -> Option<RunId> {
        self.phase.active_run_id()
    }

    fn sync_runtime(&self) {
        let busy = self.phase.is_busy() || (!self.is_fenced() && !self.pending().is_empty());
        let running = self.active_run_id();
        let stopping = self.phase.is_stopping();
        let run_slot = self.phase.run_slot();
        let screen_turn = self.phase.screen_turn_id().map(str::to_owned);
        let alive = self.session.live.is_some();
        let pgen = self.session.pgen;
        let live_subagents = self
            .session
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
                (Some(run), _) if stopping => {
                    // A stopping run whose start gate was refused (or never bound) must never
                    // newly bind `active_run` (E-RACE); preserve an already-bound `active_run`
                    // until `finish_run` clears it.
                    (rt.active_run.as_ref() == Some(run)).then(|| run.clone())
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
            if bound && let Some(turn) = screen_turn {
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
        if let ActorPhase::Deleted { forgotten } = &mut self.phase {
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
                    self.session.pending_starts -= 1;
                }
                Msg::Forget => *forgotten = true,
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
                self.settle.after = None;
                match self.phase {
                    ActorPhase::StartingTurn(_)
                    | ActorPhase::Running(_)
                    | ActorPhase::Stopping(_) => {
                        self.finish_run(
                            RunOutcome::Interrupted,
                            Some("the thread was deleted".to_owned()),
                        )
                        .await;
                    }
                    ActorPhase::WaitingPermit(_) | ActorPhase::StartingProcess(_) => {
                        self.stop(true).await;
                    }
                    ActorPhase::Idle
                    | ActorPhase::Preparing
                    | ActorPhase::Fenced(_)
                    | ActorPhase::Deleted { .. } => {}
                }
                self.stop_session("deleted").await;
                self.set_held(false);
                // A queued start still deciding (its engine start admitted) never starts now:
                // answer it here, since a deleted actor answers nothing else until it ends, which
                // waits for that engine start.
                self.queue.start_only = None;
                if let Some(reply) = self.queue.start_reply.take() {
                    let _ = reply.send(Err(Refusal::new(
                        Reason::ThreadNotFound,
                        "the thread was deleted",
                    )));
                }
                self.phase = ActorPhase::Deleted { forgotten: false };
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
                let valid = self.phase.is_idle()
                        && !self.queue.held
                        && !self.is_fenced()
                        && !self.resend_blocked()
                        && self.fork.holds.is_empty()
                        // Queued input could otherwise advance the native head while it is held.
                        && self.pending().is_empty()
                        && self.host.inner.store.card(&self.id).is_some_and(|card| {
                            card.engine_ref.as_ref() == Some(&expected_engine_ref)
                        })
                        && self.host.inner.store.last_seq(&self.id) == Some(expected_seq);
                if valid {
                    self.fork.holds.insert(id.clone());
                    if reply.send(Ok(())).is_err() {
                        self.fork.holds.remove(&id);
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
                if self.fork.holds.remove(&id) {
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
                self.tui.wait_armed = false;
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
                let steers = match self.phase.active_run() {
                    Some(run) if run.run_id == run_id => {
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
                    .settle
                    .last_run_end
                    .clone()
                    .filter(|(ended, ..)| *ended == run_id);
                let armed = if let Some((steers, unread)) = steers {
                    self.settle.after = Some(SettleAfter {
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
                    self.settle.after = Some(SettleAfter {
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
                self.session.pending_starts -= 1;
            }
            Msg::Engine { pgen, event } => {
                if pgen == self.session.pgen {
                    self.on_engine(event).await;
                }
            }
            Msg::Tick => self.maybe_start(),
            Msg::Settled => {
                let settled = self.host.inner.store.card(&self.id).is_some_and(|c| {
                    c.settled_override == Some(goat2_contracts::SettledOverride::Settled)
                });
                if settled && self.phase.is_idle() && self.session.live.is_some() {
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
                if gen_ == self.session.idle_gen
                    && self.phase.is_idle()
                    && self.session.live.is_some()
                {
                    self.prune_ended_subagents();
                    if !self.session.session_requests.is_empty() {
                        // An open runless request lives as long as its session: the person may
                        // still answer it, so the engine keeps running. Look again later.
                        self.arm_idle();
                    } else if self.session.live_subagents.is_empty() {
                        self.stop_session("idle").await;
                    } else if self
                        .session
                        .live_subagents
                        .values()
                        .all(|s| s.ended.is_some())
                    {
                        // Only finished items are still on the way: look again later.
                        self.arm_idle();
                    }
                }
            }
            Msg::StopIdleForWorkspace(reply) => {
                self.prune_ended_subagents();
                let busy = !self.phase.is_idle()
                    || self.session.pending_starts > 0
                    || !self.session.session_requests.is_empty()
                    || !self.session.live_subagents.is_empty();
                if busy {
                    let _ = reply.send(Err(Refusal::new(Reason::NotAllowed, "thread is busy")));
                } else {
                    if self.session.live.is_some() {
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
                    && self.phase.is_idle()
                    && self.session.pending_starts == 0
                    && self.stale_session_restartable();
                if stop {
                    tracing::info!(thread = %self.id, "the provider program changed: stopping the idle engine session");
                    self.stop_session("the provider program changed").await;
                }
                let _ = reply.send(Ok(stop));
            }
            Msg::MemoryLimit { pgen, bytes } => {
                if pgen == self.session.pgen && self.session.live.is_some() {
                    self.host.inner.stall.note(
                        "memory_limit",
                        serde_json::json!({ "thread": self.id, "rssBytes": bytes }),
                    );
                    self.stop_session("memory_limit").await;
                    if matches!(
                        self.phase,
                        ActorPhase::StartingTurn(_)
                            | ActorPhase::Running(_)
                            | ActorPhase::Stopping(_)
                    ) {
                        self.finish_run(RunOutcome::Failed, Some("memory_limit".to_owned()))
                            .await;
                    }
                }
            }
        }
    }

    fn is_fenced(&self) -> bool {
        self.phase.is_fenced()
    }

    /// Whether the MCP caller's run may still write: for this thread, its running run (strictly
    /// `ActorPhase::Running` via `accepting_run`, H7), same process generation, not fenced; for
    /// another thread, the published active run (which can end right after this read).
    fn caller_live(&self, caller: &crate::core::commands::CallerRun) -> bool {
        let runtime = self.host.runtime_of(&caller.thread_id);
        if caller.thread_id == self.id {
            self.phase
                .accepting_run()
                .is_some_and(|run| run.run_id == caller.run_id)
                && self.session.pgen == caller.process_generation
                && runtime.is_some_and(|rt| {
                    rt.process_generation == caller.process_generation && rt.fenced.is_none()
                })
        } else {
            caller.published_live(runtime.as_ref())
        }
    }

    // ------------------------------------------------------------------ session lifetime

    /// After the fence tripped: stop the engine (its session sign-ins close with it) and report
    /// any interrupted run to parent/waiters. Stays in terminal `ActorPhase::Fenced`. No
    /// `run.finished` is faked: the store settles the run at the next start like any run cut off
    /// by a crash.
    async fn settle_fenced(&mut self) {
        self.stop_screen().await;
        if self.session.live.is_some() {
            self.stop_session("the thread log could not be written")
                .await;
            // Text that was streaming will never complete: later subscribers must not see it.
            self.host.stream_clear(&self.id);
        }
        let run_id = match &mut self.phase {
            ActorPhase::Fenced(fenced) => {
                fenced.needs_settle = false;
                fenced.interrupted_run.take()
            }
            _ => None,
        };
        self.host.runtime_update(&self.id, |rt| {
            rt.active_run = None;
            rt.stopping = false;
            rt.run_slot = None;
            rt.screen_turn_id = None;
            if let Some(gate) = rt.start_gate.take() {
                gate.state.send_if_modified(crate::core::refuse);
            }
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
