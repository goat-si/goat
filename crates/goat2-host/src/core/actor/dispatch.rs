use std::time::Instant;

use goat2_contracts::{
    DeliveredAs, DeliveryOutcome, InputAccepted, InputChanged, InputDelivered, InputId, InputKind,
    InputMode, InputSource, InputSteering, LogEvent, QueuedInput, RequestId, RequestKind,
    RequestOpened, RunId, RunOutcome, ThreadCard,
};

use super::Actor;
use super::msg::{InputAck, Msg, NewInput, Refusal, Reply};
use super::phase::{
    ActorPhase, CONTINUATION_PREFIX, StoppingTransition, fenced_refusal, input_mode_for,
    pending_in, priority_of, resend_blocked_in, take_batch,
};
use crate::api::Reason;
use crate::core::side_chat::{engine_inputs, live_answers};
use crate::engine::SteerResult;
use crate::util::new_id;

impl Actor {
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
    pub(super) fn admits_start(&self, from: &InputSource, mode: &InputMode, held: bool) -> bool {
        if !(from.is_human() || matches!(from, InputSource::System))
            || matches!(mode, InputMode::Collect)
            || held
            || !self.fork.holds.is_empty()
            || self.is_fenced()
            || self.queue.not_before.is_some_and(|t| Instant::now() < t)
            || self.resend_blocked()
        {
            return false;
        }
        // A person's input runs alone (take_batch): it starts the next run only when nothing
        // older is waiting for it, or as the first interrupt, which goes first.
        let pending = self.pending();
        let first = match mode {
            InputMode::Interrupt => !pending.iter().any(|q| q.mode == InputMode::Interrupt),
            _ => pending.is_empty(),
        };
        if !first {
            return false;
        }
        match &self.phase {
            // A thread without a live engine also needs a process-start slot now. Under critical
            // pressure a send heads the next run when the one critical slot is free for it, and
            // otherwise waits queued (G15): its start is withdrawn, the input never cancelled.
            ActorPhase::Idle => {
                self.host.inner.sched.admits_new_run(priority_of(from))
                    && (self.session.live.is_some() || self.host.inner.sched.start_slot_free())
            }
            ActorPhase::WaitingPermit(w) => {
                w.admitted
                    && (self.session.live.is_some() || self.host.inner.sched.start_slot_free())
            }
            ActorPhase::StartingProcess(s) => s.admitted,
            ActorPhase::Running(_) => matches!(mode, InputMode::Interrupt),
            ActorPhase::Stopping(_) => true,
            ActorPhase::Preparing
            | ActorPhase::StartingTurn(_)
            | ActorPhase::Fenced(_)
            | ActorPhase::Deleted { .. } => false,
        }
    }

    /// Withdraw every admission to start that is still waiting (`input.changed startsRun: false`):
    /// the start does not happen now, the inputs wait in the queue.
    pub(super) fn withdraw_starts(&mut self) {
        self.withdraw_starts_except(&[]);
    }

    /// The inputs the next run would carry, as begin_run takes them (take_batch; a continuation
    /// runs alone).
    pub(super) fn next_batch_ids(&self, fold: &goat2_contracts::Fold) -> Vec<InputId> {
        let mut batch = self.batch_from(&pending_in(fold));
        if let Some(at) = batch.iter().position(|q| {
            self.queue
                .continuations
                .iter()
                .any(|(id, _)| *id == q.input_id)
        }) {
            batch.truncate(at.max(1));
        }
        batch.into_iter().map(|q| q.input_id).collect()
    }

    /// The next run's inputs before the continuation rule: the input a queued start picked,
    /// alone, else [take_batch].
    pub(super) fn batch_from(&self, pending: &[QueuedInput]) -> Vec<QueuedInput> {
        match &self.queue.start_only {
            Some(only) => pending
                .iter()
                .filter(|q| q.input_id == *only)
                .cloned()
                .collect(),
            None => take_batch(pending),
        }
    }

    /// `queued_run.start` (v1 Orchestrator.ts:12370-12400, :12573-12580 @916b5ccc1b2): start one
    /// queued input now, alone, through the normal start path; the other inputs stay queued
    /// under the Stop hold. Every refusal comes before any effect.
    pub(super) async fn start_queued(&mut self, input_id: InputId, reply: Reply<Option<RunId>>) {
        if let Err(refusal) = self.check_queued_start(&input_id).await {
            let _ = reply.send(Err(refusal));
            return;
        }
        self.queue.start_only = Some(input_id);
        self.queue.start_reply = Some(reply);
        self.maybe_start();
    }

    pub(super) async fn check_queued_start(&mut self, input_id: &InputId) -> Result<(), Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        // Stopped: the Stop hold is set and no run is active, preparing, starting or picked already.
        if !self.queue.held || !self.phase.is_idle() || self.queue.start_only.is_some() {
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
            && !self
                .queue
                .continuations
                .iter()
                .any(|(id, _)| id == input_id);
        if !queued {
            return Err(Refusal::new(
                Reason::NotQueued,
                "the input is no longer queued",
            ));
        }
        if resend_blocked_in(&fold) {
            return Err(Refusal::new(
                Reason::ResendHeld,
                "an earlier run waits for resend or drop",
            ));
        }
        self.check_tui_free().await
    }

    /// After every message: a queued start whose run is not written yet answers accepted
    /// without a run id once it waits (for a run or process-start slot, or the session's
    /// terminal UI) or did not happen (a Stop, the fence, shutdown); its input stays queued.
    /// begin_run and fail_before_send answer with the run they wrote.
    pub(super) fn answer_queued_start(&mut self) {
        if !self.phase.is_admitted_start()
            && let Some(reply) = self.queue.start_reply.take()
        {
            let _ = reply.send(Ok(None));
        }
    }

    /// Withdraw the admissions to start of every starting input not in `keep`.
    pub(super) fn withdraw_starts_except(&mut self, keep: &[InputId]) {
        if !self.queue.has_admitted_starts {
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
        // A fenced thread's log takes no writes until the host restarts; the store's restart
        // settlement withdraws these starts then.
        if self.is_fenced() {
            self.queue.has_admitted_starts = false;
            return;
        }
        if ids.is_empty() {
            self.queue.has_admitted_starts = false;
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
        if !self.queue.has_admitted_starts {
            return;
        }
        // One snapshot for every decision below.
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        // A collect window (or a child's coalesce window) keeps maybe_start from starting until
        // it ends; a start already admitted (WaitingPermit, StartingProcess) still begins.
        let window = self.queue.not_before.is_some_and(|t| Instant::now() < t)
            && matches!(
                self.phase,
                ActorPhase::Idle | ActorPhase::Running(_) | ActorPhase::Stopping(_)
            );
        let keep = if self.queue.held || self.is_fenced() || resend_blocked_in(&fold) || window {
            Vec::new()
        } else {
            match &self.phase {
                ActorPhase::Idle | ActorPhase::Stopping(_) => self.next_batch_ids(&fold),
                ActorPhase::WaitingPermit(w) if w.admitted => self.next_batch_ids(&fold),
                ActorPhase::StartingProcess(s) if s.admitted => self.next_batch_ids(&fold),
                ActorPhase::Preparing
                | ActorPhase::WaitingPermit(_)
                | ActorPhase::StartingProcess(_)
                | ActorPhase::StartingTurn(_)
                | ActorPhase::Running(_)
                | ActorPhase::Fenced(_)
                | ActorPhase::Deleted { .. } => Vec::new(),
            }
        };
        self.withdraw_from(fold.starting_input_ids, &keep);
    }

    pub(super) fn resend_blocked(&self) -> bool {
        self.host
            .inner
            .store
            .fold(&self.id)
            .is_some_and(|f| resend_blocked_in(&f))
    }

    // ------------------------------------------------------------------ inputs

    pub(super) async fn accept(&mut self, input: NewInput) -> Result<InputAck, Refusal> {
        self.accept_with(input, Vec::new(), false).await
    }

    /// Writes an accepted input in one append on the current card: v1 dispatchMessage's leaving
    /// Done and (for a non-automatic input) the snooze, decided on the card the batch commits on
    /// (the auto-settle sweep or a pin may write in between), and with `title_candidate` a person's
    /// first message's title request, whose job starts once the append is on disk. The title
    /// running set is held across the write, as a regeneration holds it, so the two never both
    /// start.
    pub(super) fn write_accepted(
        &mut self,
        pre: &[LogEvent],
        accepted: &InputAccepted,
        automatic: bool,
        title_candidate: bool,
    ) -> Result<(), Refusal> {
        let title_request = title_candidate.then(|| {
            (
                RequestId::new(format!("title_{}", uuid::Uuid::new_v4().simple())),
                crate::thread_actions::format_ms(crate::thread_actions::now_ms()),
            )
        });
        let title_host = self.host.clone();
        let mut title_jobs = title_request
            .as_ref()
            .map(|_| title_host.inner.title_running.lock().expect("title jobs"))
            .filter(|running| !running.contains(&self.id));
        let title_started: std::cell::RefCell<Option<String>> = Default::default();
        let appended = self.write_on_card(|card| {
            let mut events = pre.to_vec();
            if let Some(change) = crate::thread_actions::on_input_accepted(
                card,
                automatic,
                crate::thread_actions::now_ms(),
            ) {
                events.push(LogEvent::ThreadChanged(Box::new(change)));
            }
            events.push(LogEvent::InputAccepted(accepted.clone()));
            *title_started.borrow_mut() = None;
            if let (Some(_), Some((request_id, now))) = (&title_jobs, &title_request)
                && let Some(change) = crate::thread_actions::title::initial_title_request(
                    card,
                    &accepted.text,
                    request_id,
                    now,
                )
            {
                *title_started.borrow_mut() = Some(card.title.clone());
                events.push(LogEvent::ThreadChanged(Box::new(change)));
            }
            events
        })?;
        if let (Some(mut running), Some((request_id, _)), Some(start_title)) =
            (title_jobs.take(), title_request, title_started.into_inner())
        {
            running.insert(self.id.clone());
            drop(running);
            let start_seq = appended.lines.last().map_or(0, |l| l.seq);
            self.host.spawn_initial_title(
                &self.id,
                request_id,
                start_title,
                accepted.text.clone(),
                start_seq,
            );
        }
        Ok(())
    }

    /// Accept an input, writing `pre` in the same append (a child's `child.reported` and its
    /// wake input land together, so a crash cannot keep one without the other).
    /// `automatic`: an engine continuation (set by the actor itself, never from a client's
    /// request id); a child's result is automatic by its source. Automatic inputs keep a snooze.
    pub(super) async fn accept_with(
        &mut self,
        input: NewInput,
        pre: Vec<LogEvent>,
        automatic: bool,
    ) -> Result<InputAck, Refusal> {
        // A fenced thread would never run it: refused, never accepted silently.
        if self.is_fenced() {
            if input
                .caller_run
                .as_ref()
                .is_some_and(|caller| caller.thread_id == self.id)
            {
                return Err(Refusal::passing(
                    Reason::NoActiveRun,
                    "the calling run is no longer active, so nothing was written",
                ));
            }
            return Err(fenced_refusal());
        }
        if self.phase.is_idle() && self.session.deferred_bot_switch.is_some() {
            self.apply_deferred_bot_switch().await;
        }
        let card = self
            .host
            .inner
            .store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let mut mode = crate::bot::input_mode(&self.host, &card, &input.from, input.mode)
            .unwrap_or_else(|| input_mode_for(card.follow_up_mode.clone()));
        // When a bot provider switch is queued behind an active run, queue new user messages
        // as follow-ups rather than steering them into the old provider's finishing turn.
        if self.session.deferred_bot_switch.is_some()
            && matches!(input.from, InputSource::User)
            && mode == InputMode::Steer
        {
            mode = InputMode::Followup;
        }
        // A person's input or a parent's `thread.send` releases a Stop hold (v1: the next send
        // releases it); child results and answers do not.
        let releases_hold = (input.from.is_human() || matches!(input.from, InputSource::System))
            && !input.client_request_id.starts_with(CONTINUATION_PREFIX)
            && input.kind != Some(InputKind::MergeBack);
        let input_id = InputId::new(new_id("in"));
        let automatic = automatic || matches!(input.from, InputSource::Child { .. });
        let starts_run = self.admits_start(&input.from, &mode, self.queue.held && !releases_hold);
        let accepted = InputAccepted {
            created_by: input.created_by,
            sender_thread_id: input.sender_thread_id,
            creation_source: input.creation_source,
            input_id: input_id.clone(),
            from: input.from.clone(),
            mode: mode.clone(),
            text: input.text.clone(),
            attachments: input.attachments.clone(),
            client_request_id: input.client_request_id,
            kind: input.kind,
            source: input.source,
            request_hash: input.request_hash,
            starts_run,
        };
        if accepted.kind == Some(InputKind::MergeBack)
            && (input.target_boundary.is_none()
                || accepted.from != InputSource::System
                || accepted.mode != InputMode::Followup
                || accepted.source.is_none()
                || accepted.request_hash.is_none()
                || serde_json::to_value(&accepted)
                    .and_then(serde_json::from_value::<InputAccepted>)
                    .is_err())
        {
            return Err(Refusal::new(
                Reason::UnknownOutcome,
                "invalid checked merge input",
            ));
        }
        // v1 dispatchMessage: an accepted message leaves Done, and a non-automatic one its
        // snooze, decided on the card the batch commits on (the auto-settle sweep or a pin may
        // write in between).
        let build = |card: &ThreadCard| {
            let mut events = pre.clone();
            if let Some(change) = crate::thread_actions::on_input_accepted(
                card,
                automatic,
                crate::thread_actions::now_ms(),
            ) {
                events.push(LogEvent::ThreadChanged(Box::new(change)));
            }
            events.push(LogEvent::InputAccepted(accepted.clone()));
            events
        };
        if let Some(boundary) = &input.target_boundary {
            let order = self.host.publish_order(&self.id);
            let _ordered = order.lock().expect("publish order");
            let mut archived = false;
            let mut caller_ended = false;
            let result =
                self.host
                    .inner
                    .store
                    .append_recovery_decided(&self.id, boundary, &mut |card| {
                        // Store slot -> runtime mutex; runtime_update closures do not take store locks.
                        // For another thread its run can end after this snapshot and before the append.
                        let caller_live = input
                            .caller_run
                            .as_ref()
                            .is_none_or(|caller| self.caller_live(caller));
                        if !caller_live {
                            caller_ended = true;
                            Vec::new()
                        } else if accepted.kind == Some(InputKind::MergeBack)
                            && card.archived_at.is_some()
                        {
                            archived = true;
                            Vec::new()
                        } else {
                            build(card)
                        }
                    });
            let appended = match result {
                Ok(Some(appended)) => appended,
                Ok(None) => {
                    if caller_ended {
                        return Err(Refusal::passing(
                            Reason::NoActiveRun,
                            "the calling run is no longer active, so nothing was written",
                        ));
                    }
                    if archived {
                        return Err(Refusal::new(Reason::NotAllowed, "merge target is archived"));
                    }
                    self.trip_fence();
                    return Err(Refusal::new(
                        Reason::UnknownOutcome,
                        "checked input admission returned no events",
                    ));
                }
                Err(err) => {
                    tracing::error!(thread = %self.id, %err, "checked admission failed");
                    self.trip_fence();
                    return Err(Refusal::new(
                        Reason::UnknownOutcome,
                        "checked input admission has an unknown outcome",
                    ));
                }
            };
            self.host.publish(&self.id, &appended);
            if appended
                .lines
                .iter()
                .filter(|line| matches!(&line.event, LogEvent::InputAccepted(a) if a == &accepted))
                .count()
                != 1
            {
                self.trip_fence();
                return Err(Refusal::new(
                    Reason::UnknownOutcome,
                    "checked input admission returned inconsistent metadata",
                ));
            }
        } else {
            if accepted.kind == Some(InputKind::MergeBack) {
                return Err(Refusal::new(
                    Reason::UnknownOutcome,
                    "merge input requires a checked target boundary",
                ));
            }
            // Only a person's first message triggers an automatic title; merge-back is System.
            let title_candidate = accepted.from.is_human()
                && !automatic
                && !accepted.client_request_id.starts_with(CONTINUATION_PREFIX)
                && crate::thread_actions::title::never_used(&card);
            // An agent run's send to its own thread (MCP thread.send_attachments): this actor ends
            // that run, so checking it here, before the write, is exact.
            if input
                .caller_run
                .as_ref()
                .is_some_and(|caller| !self.caller_live(caller))
            {
                return Err(Refusal::passing(
                    Reason::NoActiveRun,
                    "the calling run is no longer active, so nothing was written",
                ));
            }
            self.write_accepted(&pre, &accepted, automatic, title_candidate)?;
        }
        if releases_hold {
            self.set_held(false);
        }
        self.queue.has_admitted_starts |= starts_run;
        crate::bot::input_accepted(&self.host, &card, &input_id, &input.from);
        self.host.runtime_update(&self.id, |rt| rt.busy = true);
        let queued = QueuedInput {
            created_by: accepted.created_by.clone(),
            sender_thread_id: accepted.sender_thread_id.clone(),
            creation_source: accepted.creation_source.clone(),
            input_id: input_id.clone(),
            text: input.text,
            mode: mode.clone(),
            source: input.from.clone(),
            attachments: input.attachments,
        };
        let mut run_id = None;
        match mode {
            InputMode::Steer => {
                run_id = self.steer_now(&queued).await?;
            }
            InputMode::Interrupt => {
                if let StoppingTransition::NewlyStopping { run_id, turn_id }
                | StoppingTransition::AlreadyStopping { run_id, turn_id } =
                    self.transition_to_stopping(false, None, false)
                {
                    self.stop_wait_children(&run_id);
                    match turn_id {
                        Some(turn) => self.interrupt_or_fence(&turn).await,
                        None => {
                            self.finish_run(
                                RunOutcome::Interrupted,
                                Some("interrupted".to_owned()),
                            )
                            .await;
                        }
                    }
                }
            }
            InputMode::Collect => {
                self.queue.not_before = Some(Instant::now() + self.host.inner.opts.collect_window);
                self.arm_tick();
            }
            InputMode::Followup | InputMode::Unknown(_) => {}
        }
        if matches!(input.from, InputSource::Child { .. }) && self.phase.is_idle() {
            let until = Instant::now() + self.host.inner.opts.child_coalesce;
            self.queue.not_before = Some(self.queue.not_before.map_or(until, |t| t.max(until)));
            self.arm_tick();
        }
        self.maybe_start();
        Ok(InputAck { input_id, run_id })
    }

    /// Steer a queued input into the running turn. `Ok(Some(run))` = joined that run;
    /// `Ok(None)` = stays queued for the next turn (not running, stopping, or declined after
    /// admission, v1 `EffectWorker.ts:310-360`); `Err` = refused, fails closed (v1
    /// `CodexTurnStartGuard.ts:113-172`).
    pub(super) async fn steer_now(&mut self, q: &QueuedInput) -> Result<Option<RunId>, Refusal> {
        // `accepting_run()` matches ONLY `ActorPhase::Running`, structurally blocking steers while
        // `Stopping` or `StartingTurn` (H7).
        let Some(run) = self.phase.accepting_run() else {
            return Ok(None);
        };
        let Some(turn_id) = run.turn_id.clone() else {
            return Ok(None);
        };
        if self.resend_blocked() {
            return Ok(None);
        }
        let run_id = run.run_id.clone();
        let Some(session) = self.session.live.as_ref().map(|s| s.session.clone()) else {
            return Ok(None);
        };
        let delivered = |outcome: DeliveryOutcome| {
            LogEvent::InputDelivered(InputDelivered {
                input_id: q.input_id.clone(),
                run_id: run_id.clone(),
                delivered_as: DeliveredAs::Steer,
                outcome,
            })
        };
        // The steer's send boundary, on disk before anything goes to the engine: if this write
        // fails nothing is sent (the thread fences); if the host dies after the engine may have
        // taken the steer, the store holds it for resend or drop when the run settles, so it is
        // never delivered a second time by itself.
        self.write_durable(vec![LogEvent::InputSteering(InputSteering {
            input_id: q.input_id.clone(),
            run_id: run_id.clone(),
        })])?;
        let store = &self.host.inner.store;
        let card = store.card(&self.id);
        let parent = card.as_ref().and_then(|c| c.side_chat_of.clone());
        let cwd = card
            .as_ref()
            .map(|c| crate::worktree::wiring::engine_in_workspace(c).cwd)
            .unwrap_or_default();
        let host = &self.host;
        let mut inputs = engine_inputs(store, parent.as_ref(), std::slice::from_ref(q), |parent| {
            live_answers(host, parent)
        })
        .await;
        self.apply_turn_skills_and_sender(&cwd, std::slice::from_ref(q), &mut inputs)
            .await;
        if q.source.is_human() {
            crate::bot::frame_steer(&self.host, &self.id, &mut inputs);
        }
        // Bound before the engine can answer for it (the steer window).
        let one = std::slice::from_ref(&q.input_id);
        crate::bot::inputs_bound(&self.host, &run_id, one);
        match session.steer(&turn_id, inputs).await {
            SteerResult::Accepted => {
                // Persisted before the input is acknowledged as steered.
                self.write_durable(vec![delivered(DeliveryOutcome::Accepted)])?;
                if let Some(run) = self.phase.active_run_mut()
                    && run.run_id == run_id
                {
                    run.steered.push(q.input_id.clone());
                    run.steers.accepted += 1;
                }
                Ok(Some(run_id))
            }
            SteerResult::Declined { .. } => {
                // Queued again: its guard goes on as queued.
                crate::bot::inputs_unbound(&self.host, &run_id, one);
                // Back in the queue only once that is on disk.
                self.write_durable(vec![delivered(DeliveryOutcome::Declined)])?;
                Ok(None)
            }
            SteerResult::RefusedUnowned { reason } => {
                crate::bot::inputs_dropped(&self.host, &run_id, one);
                // Fails closed: the input leaves the queue and is never retried.
                self.append(vec![delivered(DeliveryOutcome::Refused)]);
                Err(Refusal::new(Reason::SteerRefused, reason))
            }
            SteerResult::Unknown { .. } => {
                // Maybe delivered: held for a person to resend or drop, never re-sent by itself.
                let request_id = crate::store::resend_request_id(&run_id);
                let mut events = vec![delivered(DeliveryOutcome::KnownUnknown)];
                if !self.is_open(&request_id) {
                    events.push(LogEvent::RequestOpened(RequestOpened {
                        computer_use_app: None,
                        opened_at: None,
                        request_id,
                        run_id: Some(run_id.clone()),
                        item_id: None,
                        kind: RequestKind::Resend,
                        summary: "Not sure a message reached the agent. Resend or drop it?"
                            .to_owned(),
                        context: None,
                        options: None,
                        recommended: None,
                        item: None,
                        origin: None,
                        expires_at: None,
                        secret: None,
                        handoff: None,
                        code_cell_approval: None,
                    }));
                }
                self.append(events);
                Ok(None)
            }
        }
    }

    // ------------------------------------------------------------------ scheduling

    pub(super) fn arm_tick(&self) {
        if let Some(at) = self.queue.not_before {
            let tx = self.tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep_until(at.into()).await;
                let _ = tx.send(Msg::Tick);
            });
        }
    }

    /// Cancel the inputs among `ids` that are still queued (not carried by a run).
    pub(super) fn cancel_queued(&mut self, ids: &[InputId]) {
        if ids.is_empty() {
            return;
        }
        let pending = self.pending();
        let events: Vec<LogEvent> = ids
            .iter()
            .filter(|id| pending.iter().any(|q| &q.input_id == *id))
            .map(|id| {
                LogEvent::InputChanged(InputChanged {
                    input_id: id.clone(),
                    text: None,
                    mode: None,
                    cancelled: Some(true),
                    position: None,
                    starts_run: None,
                })
            })
            .collect();
        if !events.is_empty() {
            self.append(events);
        }
    }
}
