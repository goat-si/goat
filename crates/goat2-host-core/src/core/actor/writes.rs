//! Log writes, queue batching and queued starts.

use super::*;
use crate::core::queue_policy::runs_while_archived;

/// A person's input or an agent's explicit send releases a Stop hold (v1: the next send does);
/// host wakes, child results, continuations and answers (a resolution in `pre`) do not.
pub(super) fn releases_hold(input: &NewInput, pre: &[LogEvent], automatic: bool) -> bool {
    crate::core::queue_policy::releases_stop_hold(crate::core::queue_policy::HoldRelease {
        source: &input.from,
        created_by: input.created_by.as_ref(),
        automatic,
        continuation: input.client_request_id.starts_with(CONTINUATION_PREFIX),
        merge_back: input.kind == Some(InputKind::MergeBack),
        answers_request: pre
            .iter()
            .any(|event| matches!(event, LogEvent::RequestResolved(_))),
    })
}

impl Actor {
    pub(super) fn engine_steers_now(&self, card: &ThreadCard) -> bool {
        self.session
            .as_ref()
            .and_then(|s| s.session.live_capabilities())
            .map_or_else(
                || crate::bot::engine_steers(&self.host, card),
                |caps| caps.turns.supports_active_steering,
            )
    }
    /// Whether a host wake (a pull request watch update) can be steered into the running turn
    /// now: a started, unstopped turn on an engine that steers, on a thread that is not a bot.
    pub(super) fn wake_steers_now(&self) -> bool {
        matches!(&self.phase, Phase::Running(run) if !run.stopping && !run.turn_id.is_empty())
            && self.session.is_some()
            && !self.resend_blocked()
            && (self.host.inner.store.card(&self.id))
                .is_some_and(|card| card.kind != ThreadKind::Bot && self.engine_steers_now(&card))
    }
    pub(super) fn append(&self, events: Vec<LogEvent>) -> Option<crate::store::Appended> {
        // Host-built lines with no caller to answer. A failed write fences the thread. A line refused
        // for its size is left out and the thread goes on.
        let ends_run = events.iter().any(|e| matches!(e, LogEvent::RunFinished(_)));
        let written = self.host.append(&self.id, events);
        written
            .map_err(|err| {
                self.write_failed(&err, OnRefused::Fence);
                // The run is over here but open in the log: only the fence's recovery settles it.
                if ends_run {
                    self.trip_fence();
                }
            })
            .ok()
    }

    /// Async counterpart to [Self::append]: offloads redaction, disk/SQLite I/O, and publish onto
    /// `tokio::task::spawn_blocking` while preserving exact fencing and per-thread ordering.
    pub(super) async fn append_async(
        &self,
        events: Vec<LogEvent>,
    ) -> Option<crate::store::Appended> {
        let ends_run = events.iter().any(|e| matches!(e, LogEvent::RunFinished(_)));
        let written = self.host.append_async(&self.id, events).await;
        written
            .map_err(|err| {
                self.write_failed(&err, OnRefused::Fence);
                if ends_run {
                    self.trip_fence();
                }
            })
            .ok()
    }

    /// A write a command or the run depends on: refused while the thread is fenced, and any
    /// failure fences it (every actor write goes through [Self::append], this, or
    /// [Self::write_durable]). Many of these follow an engine side effect (a steer the engine
    /// took, an answer it received), so a failed write leaves the log disagreeing with the
    /// engine: the fence stops the thread until its recovery settles it. Not for a refused size.
    pub(super) fn write(&self, events: Vec<LogEvent>) -> Result<crate::store::Appended, Refusal> {
        self.write_with(events, false, OnRefused::Fence)
    }

    /// [Self::write] flushed to disk before it returns (the send boundary `run.started`).
    pub(super) fn write_durable(
        &self,
        events: Vec<LogEvent>,
    ) -> Result<crate::store::Appended, Refusal> {
        self.write_with(events, true, OnRefused::Fence)
    }

    /// Async counterpart to [Self::write_durable] offloaded onto `tokio::task::spawn_blocking`.
    pub(super) async fn write_durable_async(
        &self,
        events: Vec<LogEvent>,
    ) -> Result<crate::store::Appended, Refusal> {
        self.write_with_async(events, true, OnRefused::Fence).await
    }

    /// A command's own write with nothing done outside the log before it (queue edits): a line
    /// the store refuses before touching the log ([crate::store::StoreError::is_refused_write])
    /// fails the command and leaves the thread writable; a failed write still fences.
    pub(super) async fn write_command_async(
        &self,
        events: Vec<LogEvent>,
    ) -> Result<crate::store::Appended, Refusal> {
        self.write_with_async(events, false, OnRefused::Refuse)
            .await
    }

    /// A write built from the thread's current card and committed only on that card (another
    /// task may write between the read and the write: the auto-settle sweep, a pin, a rename);
    /// offloaded onto `tokio::task::spawn_blocking`. Fails like [Self::write].
    pub(super) async fn write_on_card_async<F>(
        &self,
        build: F,
    ) -> Result<crate::store::Appended, Refusal>
    where
        F: FnMut(&ThreadCard) -> Vec<LogEvent> + Send + 'static,
    {
        self.write_on_card_with_async(build, OnRefused::Fence).await
    }

    pub(super) async fn write_on_card_with_async<F>(
        &self,
        build: F,
        on_refused: OnRefused,
    ) -> Result<crate::store::Appended, Refusal>
    where
        F: FnMut(&ThreadCard) -> Vec<LogEvent> + Send + 'static,
    {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        // The read and the append are one step under the thread's write lock: never retried,
        // never lost to another writer (the auto-settle sweep, a pin, a rename).
        match self.host.append_decided_async(&self.id, build).await {
            Ok(Some(appended)) => Ok(appended),
            Ok(None) => Err(Refusal::new(Reason::Internal, "nothing to write")),
            Err(err) => Err(self.write_failed(&err, on_refused)),
        }
    }

    pub(super) fn write_with(
        &self,
        events: Vec<LogEvent>,
        durable: bool,
        on_refused: OnRefused,
    ) -> Result<crate::store::Appended, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let written = if durable {
            self.host.append_durable(&self.id, events)
        } else {
            self.host.append(&self.id, events)
        };
        written.map_err(|err| self.write_failed(&err, on_refused))
    }

    pub(super) async fn write_with_async(
        &self,
        events: Vec<LogEvent>,
        durable: bool,
        on_refused: OnRefused,
    ) -> Result<crate::store::Appended, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let written = if durable {
            self.host.append_durable_async(&self.id, events).await
        } else {
            self.host.append_async(&self.id, events).await
        };
        written.map_err(|err| self.write_failed(&err, on_refused))
    }

    /// The refusal for a failed write: the fence, unless the store refused the line before
    /// touching the log and the caller did nothing outside the log before it. A line that is only
    /// too large never fences (#7241): the store cuts what engines and the host write, so what is
    /// left is one event nobody can log, and stopping the thread for it helps nobody.
    pub(super) fn write_failed(
        &self,
        err: &crate::store::StoreError,
        on_refused: OnRefused,
    ) -> Refusal {
        let command = on_refused == OnRefused::Refuse;
        let too_large = matches!(err, crate::store::StoreError::PayloadTooLarge(_));
        if too_large || (command && err.is_refused_write()) {
            tracing::warn!(thread = %self.id, %err, "write refused by the store");
            return refused_write(err);
        }
        tracing::error!(thread = %self.id, %err, "write failed: fencing the thread");
        self.trip_fence();
        // The recovery drops the failed write: a command with no other effect may be sent again.
        Refusal {
            passing: command,
            ..fenced_refusal()
        }
    }

    /// Persist and update the Stop-held queue flag so queued messages stay held across restarts
    /// until explicitly resumed, superseded by a new send, or emptied.
    pub(super) fn set_held(&mut self, held: bool) {
        self.parked = false;
        // A Stop ends the start a failed restore belonged to: the next start restores again.
        if held {
            self.restore_failure = None;
        }
        if self.held == held {
            return;
        }
        self.held = held;
        self.host.set_queue_held(&self.id, held);
    }

    /// Fence the thread: no further write or run until its log is recovered ([Self::recover_fenced]).
    /// Shown to callers through the runtime snapshot; the actor loop stops the engine and settles the phase.
    /// Every caller is a failed log write. Tripping writes nothing, so the card is republished
    /// at the same cardSeq with `fenced` set (C5-3); the first trip's time and reason stay.
    pub(super) fn trip_fence(&self) {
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
            rt.start_hold = None;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            rt.run_stop = None;
        });
        // Read after the fence is recorded: a card published meanwhile is served with it too.
        // From the card list: the store refuses a read of a thread whose write failed.
        if first
            && let Some(card) = (self.host.inner.store.cards_where(&mut |c| c.id == self.id)).pop()
        {
            let _ = self
                .host
                .inner
                .cards_tx
                .send(crate::api::CardUpdate::Refreshed(Arc::new(
                    self.host.with_fence(card),
                )));
        }
    }

    pub(super) fn active_run_id(&self) -> Option<RunId> {
        match &self.phase {
            Phase::Running(run) => Some(run.run_id.clone()),
            _ => None,
        }
    }

    /// Queued inputs not carried by the active run, in order.
    pub(super) fn pending(&self) -> Vec<QueuedInput> {
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return Vec::new();
        };
        pending_in(&fold)
    }

    /// Does this input start the thread's next run right away (`input.accepted startsRun`)? Only a
    /// person's or a parent's send, outside a collect window, with no Stop hold, resend hold or
    /// fence, with nothing older waiting, when no run is active (or the active one already has a
    /// Stop sent) and a new run would be admitted now. A child's result waits for its coalesce window, so it is queued.
    /// v1 decided the same from its run state (Orchestrator.ts:5680-5694 @916b5ccc1b2).
    /// On a bot thread the person's message goes before queued child reports and routines
    /// ([crate::core::queue_policy::take_batch]), so only an older message of the person keeps it waiting.
    /// Under an open usage-limit hold only a person's own message (`person`) may start a run.
    /// #6113: when it does not, `send_input timing` records why (an allowlisted `queuedReason`).
    pub(super) fn admits_start(
        &self,
        suppress_retry: bool,
        from: &InputSource,
        mode: &InputMode,
        held: bool,
        person_on_bot: bool,
        person: bool,
    ) -> bool {
        let block = 'block: {
            let early = match () {
                () if suppress_retry => Some("usage_limit_open"),
                () if !(from.is_human() || matches!(from, InputSource::System)) => {
                    Some("not_person_source")
                }
                () if matches!(mode, InputMode::Collect) => Some("collect"),
                () if held => Some("held"),
                () if !person && self.archived() => Some("archived"),
                () if !self.fork_holds.is_empty() => Some("fork_hold"),
                () if self.is_fenced() => Some("fenced"),
                () if self.not_before.is_some_and(|t| Instant::now() < t) => Some("collect_window"),
                () if self.disk_retry_until.is_some_and(|t| Instant::now() < t) => {
                    Some("disk_retry")
                }
                () if self.resend_blocked() => Some("resend_held"),
                () if self.usage_limit_retry_pending() => Some("usage_limit_retry"),
                () if !person && self.has_open_usage_limit() => Some("usage_limit_open"),
                () if self.preparation_failed() => Some("preparation_failed"),
                () => None,
            };
            if early.is_some() {
                break 'block early;
            }
            // A person's input runs alone (take_batch): it starts the next run only when nothing
            // older is waiting for it, or as the first interrupt, which goes first.
            let pending = self.pending();
            let first = match mode {
                InputMode::Interrupt => !pending.iter().any(|q| q.mode == InputMode::Interrupt),
                _ if person_on_bot => !pending
                    .iter()
                    .any(|q| q.mode == InputMode::Interrupt || crate::bot::from_person(q)),
                _ => pending.is_empty(),
            };
            if !first {
                break 'block Some("older_queued");
            }
            let sched = &self.host.inner.sched;
            match &self.phase {
                // A thread without a live engine also needs a process-start slot now. Under
                // critical pressure a send heads the next run when the one critical slot is free
                // for it, and otherwise waits queued (G15): its start is withdrawn, the input kept.
                Phase::Idle if !sched.admits_new_run(priority_of(from)) => Some("scheduler_full"),
                Phase::WaitingPermit if !self.start_admitted => Some("permit_not_admitted"),
                Phase::Idle | Phase::WaitingPermit
                    if self.session.is_none() && !sched.start_slot_free() =>
                {
                    Some("start_slot_busy")
                }
                Phase::Starting(_) if !self.start_admitted => Some("starting"),
                Phase::Running(run) if !run.stopping && !matches!(mode, InputMode::Interrupt) => {
                    Some("run_active")
                }
                _ => None,
            }
        };
        block
            .inspect(|reason| crate::send_trace::queued(reason))
            .is_none()
    }

    /// Withdraw every admission to start that is still waiting (`input.changed startsRun: false`):
    /// the start does not happen now, the inputs wait in the queue.
    pub(super) fn withdraw_starts(&mut self) {
        self.withdraw_starts_except(&[]);
    }

    /// The inputs the next run would carry, as begin_run takes them ([Self::batch_from]).
    pub(super) fn next_batch_ids(&self, fold: &goat2_contracts::Fold) -> Vec<InputId> {
        self.batch_from(&pending_in(fold))
            .into_iter()
            .map(|q| q.input_id)
            .collect()
    }

    /// The next run's inputs: a queued start's input alone, else the one queue selector
    /// ([crate::core::queue_policy::next_batch]) that begin_run, permits and withdrawal all read.
    pub(super) fn batch_from(&self, pending: &[QueuedInput]) -> Vec<QueuedInput> {
        let card = self.host.inner.store.card(&self.id);
        let archived = card.as_ref().is_some_and(|c| c.archived_at.is_some());
        if let Some(only) = &self.start_only {
            return (pending.iter())
                .filter(|q| q.input_id == *only)
                .filter(|q| !archived || runs_while_archived(q, &self.asked))
                .cloned()
                .collect();
        }
        let bot = card.as_ref().is_some_and(|c| c.kind == ThreadKind::Bot);
        let continuations: Vec<_> = self.continuations.iter().map(|c| c.0.clone()).collect();
        crate::core::queue_policy::next_batch(
            pending,
            &crate::core::queue_policy::BatchRules {
                bot,
                continuations: &continuations,
                usage_limit_open: self.has_open_usage_limit(),
                archived,
                asked: &self.asked,
            },
        )
    }

    pub(super) fn archived(&self) -> bool {
        (self.host.inner.store.card(&self.id)).is_some_and(|c| c.archived_at.is_some())
    }

    /// #7240: what an archived thread may not run waits under the queue hold, as after a Stop. It
    /// is not busy (an update need not wait for it), and unarchiving shows it without starting it:
    /// the person's Resume or next message does.
    pub(super) fn park_archived(&mut self) {
        if self.held || !matches!(self.phase, Phase::Idle) || self.preparing || !self.archived() {
            return;
        }
        let pending = self.pending();
        if !pending.is_empty() && self.batch_from(&pending).is_empty() {
            self.set_held(true);
            self.parked = true;
        }
    }

    /// A person's answer goes on in an archived thread, as their message does. It ends the hold of
    /// [Self::park_archived], never a Stop's.
    pub(super) fn run_answer_while_archived(&mut self, answer: InputId) {
        if self.archived() {
            self.asked.push(answer);
            if self.parked {
                self.set_held(false);
            }
            self.maybe_start();
        }
    }

    /// The same selector as [Self::batch_from] (a continuation already runs alone there).
    pub(super) fn batch_after_continuation_rule(
        &self,
        pending: &[QueuedInput],
    ) -> Vec<QueuedInput> {
        self.batch_from(pending)
    }

    /// `queued_run.start` (v1 Orchestrator.ts:12370-12400, :12573-12580 @916b5ccc1b2): start one
    /// queued input now, alone, through the normal start path; the other inputs stay queued
    /// under the Stop hold. Every refusal comes before any effect.
    pub(super) async fn start_queued(&mut self, input_id: InputId, reply: Reply<Option<RunId>>) {
        if let Err(refusal) = self.check_queued_start(&input_id).await {
            let _ = reply.send(Err(refusal));
            return;
        }
        self.start_only = Some(input_id);
        self.start_reply = Some(reply);
        self.maybe_start();
    }

    pub(super) async fn check_queued_start(&mut self, input_id: &InputId) -> Result<(), Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        // Stopped: the Stop hold is set and no run is active, starting or picked already.
        if !self.held || !matches!(self.phase, Phase::Idle) || self.start_only.is_some() {
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "A queued user message can only be sent now while the thread is stopped.",
            ));
        }
        let fold = self
            .host
            .inner
            .store
            .fold(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        // Still waiting in the queue, and a message: v1 refuses a child's result (a delegated
        // completion); an engine continuation runs only through its own start.
        let queued = pending_in(&fold)
            .iter()
            .any(|q| q.input_id == *input_id && !matches!(q.source, InputSource::Child { .. }))
            && !fold.starting_input_ids.contains(input_id)
            && !self.continuations.iter().any(|(id, _)| id == input_id);
        if !queued {
            return Err(Refusal::new(
                Reason::NotQueued,
                "the input is no longer queued",
            ));
        }
        if self.archived()
            && !(pending_in(&fold).iter())
                .any(|q| q.input_id == *input_id && runs_while_archived(q, &self.asked))
        {
            return Err(Refusal::new(Reason::NotAllowed, "the thread is archived"));
        }
        if resend_blocked_in(&fold) {
            return Err(Refusal::new(
                Reason::ResendHeld,
                "an earlier run waits for resend or drop",
            ));
        }
        // Under an open usage limit only a person's message starts (others would drop its retry).
        if self.has_open_usage_limit()
            && !pending_in(&fold)
                .iter()
                .any(|q| q.input_id == *input_id && crate::core::queue_policy::is_person_message(q))
        {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "The thread waits for its usage limit; only your own message can start now.",
            ));
        }
        let card = self
            .host
            .inner
            .store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if let Some(reason) = unsupported_plan_reason_now(&self.host, &card) {
            return Err(Refusal::passing(Reason::NotAllowed, reason));
        }
        self.check_tui_free().await
    }

    /// After every message: a queued start whose run is not written yet answers accepted
    /// without a run id once it waits (for a run or process-start slot, or the session's
    /// terminal UI) or did not happen (a Stop, the fence, shutdown); its input stays queued.
    /// begin_run and fail_before_send answer with the run they wrote.
    pub(super) fn answer_queued_start(&mut self) {
        let deciding =
            matches!(self.phase, Phase::WaitingPermit | Phase::Starting(_)) && self.start_admitted;
        if !deciding && let Some(reply) = self.start_reply.take() {
            let _ = reply.send(Ok(None));
        }
    }

    /// Withdraw the admissions to start of every starting input not in `keep`.
    pub(super) fn withdraw_starts_except(&mut self, keep: &[InputId]) {
        if !self.starts_admitted {
            return;
        }
        let ids = self
            .host
            .inner
            .store
            .fold(&self.id)
            .map(|f| f.starting_input_ids)
            .unwrap_or_default();
        self.withdraw_from(ids, keep);
    }

    /// Withdraw the inputs of `starting` (the fold's startingInputIds) not in `keep`.
    pub(super) fn withdraw_from(&mut self, ids: Vec<InputId>, keep: &[InputId]) {
        // A fenced thread's log takes no writes; its recovery (or a restart) withdraws these.
        if self.is_fenced() {
            self.starts_admitted = false;
            return;
        }
        if ids.is_empty() {
            self.starts_admitted = false;
            return;
        }
        let stale: Vec<InputId> = ids.into_iter().filter(|id| !keep.contains(id)).collect();
        if stale.is_empty() {
            return;
        }
        let events = stale
            .into_iter()
            .map(|input_id| {
                LogEvent::InputChanged(InputChanged {
                    input_id,
                    text: None,
                    mode: None,
                    cancelled: None,
                    position: None,
                    starts_run: Some(false),
                })
            })
            .collect();
        if self.append(events).is_none() {
            tracing::warn!(thread = %self.id, "could not withdraw a start");
        }
    }

    /// After every message: an input stays starting only while it is in the batch the next run
    /// will carry and that run can start by itself; anything else (a hold, a resend request, a
    /// fence, a run that started without it, a start waiting for a slot, a reorder or a second
    /// interrupt that put another input first) is withdrawn.
    pub(super) fn withdraw_stale_starts(&mut self) {
        if !self.starts_admitted {
            return;
        }
        // One snapshot for every decision below.
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        // A collect window (or a child's coalesce window) keeps maybe_start from starting until
        // it ends; a start already admitted (WaitingPermit, Starting) still begins.
        let window = self.not_before.is_some_and(|t| Instant::now() < t)
            && matches!(self.phase, Phase::Idle | Phase::Running(_));
        // A failed workspace preparation waits for Retry: its queued input is not starting.
        let keep = if self.held
            || self.is_fenced()
            || resend_blocked_in(&fold)
            || window
            || self.preparation_failed()
        {
            Vec::new()
        } else {
            match &self.phase {
                Phase::Running(run) if !run.stopping => Vec::new(),
                Phase::WaitingPermit | Phase::Starting(_) if !self.start_admitted => Vec::new(),
                _ => self.next_batch_ids(&fold),
            }
        };
        self.withdraw_from(fold.starting_input_ids, &keep);
    }

    pub(super) fn resend_blocked(&self) -> bool {
        self.host.inner.store.resend_blocked(&self.id)
    }

    pub(super) fn sync_runtime(&self) {
        let promote = match &self.phase {
            Phase::Running(run) => Some(
                !run.stopping
                    && !self.resend_blocked()
                    && !run.turn_id.is_empty()
                    && self.session.is_some()
                    && self
                        .host
                        .inner
                        .store
                        .card(&self.id)
                        .is_some_and(|card| self.engine_steers_now(&card)),
            ),
            _ => None,
        };
        let mut promote_changed = false;
        // A queue that cannot start on its own (Stop hold, resend hold, failed preparation) is
        // idle; a preparation in progress is busy.
        let busy = !matches!(self.phase, Phase::Idle)
            || self.preparing
            || (!self.held
                && !self.preparation_failed()
                && !self.resend_blocked()
                && !self.pending().is_empty());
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
            if rt.can_promote_to_steer != promote {
                rt.can_promote_to_steer = promote;
                promote_changed = true;
            }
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
        if promote_changed {
            self.host.refresh_overlay_card(&self.id);
        }
    }
}
