//! Run runtime, start holds and gates, sign-in links, child waiters and waits: [Host] methods moved out of `core/mod.rs` unchanged (PART_HOT W3 slice 8).

use super::*;

impl Host {
    pub fn runtime_update(&self, id: &ThreadId, f: impl FnOnce(&mut Runtime)) {
        let wake = {
            let mut rt = self.inner.runtime.lock().expect("runtime");
            let entry = rt.entry(id.clone()).or_default();
            let was_stopping = entry.stopping;
            let was_fenced = entry.fenced.is_some();
            let prev_run = entry.active_run.clone();
            let prev_gen = entry.process_generation;
            f(entry);
            (!was_stopping && entry.stopping)
                || (!was_fenced && entry.fenced.is_some())
                || entry.active_run != prev_run
                || entry.process_generation != prev_gen
        };
        if wake {
            self.notify_secret_request(id);
        }
    }

    pub(crate) fn runtime_of(&self, id: &ThreadId) -> Option<Runtime> {
        self.inner.runtime.lock().expect("runtime").get(id).cloned()
    }

    /// The start gate of a thread's starting run (engines that report TurnStarted): its state
    /// and how many GOAT calls wait on it now (each waiting call holds one receiver); None when
    /// no gate is open. Read-only; tests observe held calls with it instead of sleeping.
    #[doc(hidden)]
    pub fn start_gate_probe(&self, id: &ThreadId) -> Option<(GateState, usize)> {
        let gate = self.runtime_of(id)?.start_gate?;
        Some((gate.current(), gate.state.receiver_count()))
    }

    /// The stored card (which never holds wire-only fields) with the thread's in-memory fence
    /// overlaid. `WsHost::serve_card` adds the UI state (unread) on top for cards subscriptions.
    pub(crate) fn with_fence(
        &self,
        card: goat2_contracts::ThreadCard,
    ) -> goat2_contracts::ThreadCard {
        self.inner.with_fence(card)
    }

    /// Threads holding in-memory card overlays (`fenced`, `providerWait`, `startHold`, `runStop`).
    pub(crate) fn overlaid_threads(&self) -> Vec<ThreadId> {
        let rt = self.inner.runtime.lock().expect("runtime");
        rt.iter()
            .filter(|(_, rt)| {
                rt.fenced.is_some()
                    || rt.provider_wait.is_some()
                    || rt.start_hold.is_some()
                    || rt.run_stop.is_some()
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Re-publish a thread's card at the same cardSeq with current in-memory overlays and record
    /// the refresh so resumed card subscriptions receive it.
    pub(crate) fn refresh_overlay_card(&self, id: &ThreadId) {
        self.note_read_refreshed(id);
        if let Some(card) = self.inner.store.card(id) {
            let _ = self
                .inner
                .cards_tx
                .send(crate::api::CardUpdate::Refreshed(Arc::new(
                    self.with_fence(card),
                )));
        }
    }

    pub(crate) fn set_start_hold_pending(
        &self,
        id: &ThreadId,
        process_generation: u64,
        run_id: Option<&RunId>,
        session: Option<Arc<dyn goat2_engine_api::EngineSession>>,
    ) -> (
        Arc<std::sync::atomic::AtomicBool>,
        Arc<tokio::sync::Notify>,
        Arc<Mutex<Option<StartStopCause>>>,
    ) {
        let stopped_by_person = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_notify = Arc::new(tokio::sync::Notify::new());
        let stop_cause = Arc::new(Mutex::new(None));
        let mut changed = false;
        self.runtime_update(id, |rt| {
            if rt.process_generation != process_generation {
                return;
            }
            rt.start_hold_pending_run = run_id.cloned();
            rt.pending_start = match (run_id, session) {
                (Some(run), Some(sess)) => Some(PendingStart {
                    run_id: run.clone(),
                    session: sess,
                    stopped_by_person: stopped_by_person.clone(),
                    stop_cause: stop_cause.clone(),
                    stop_notify: stop_notify.clone(),
                    phase: StartDispatchPhase::Preparing,
                }),
                _ => None,
            };
            if run_id.is_none() && rt.start_hold.take().is_some() {
                changed = true;
            }
        });
        if changed {
            self.refresh_overlay_card(id);
        }
        (stopped_by_person, stop_notify, stop_cause)
    }

    /// Atomically transitions a pending start from `Preparing` to `Dispatching` right before
    /// `session.start_turn` / `session.start_continuation`. Returns `false` if Stop already
    /// cancelled this start before dispatch (so the actor must skip calling the engine).
    pub(crate) fn begin_start_dispatch(&self, id: &ThreadId, run_id: &RunId) -> bool {
        let mut allowed = false;
        self.runtime_update(id, |rt| {
            if rt.fenced.is_some() {
                return;
            }
            if let Some(pending) = rt.pending_start.as_mut()
                && pending.run_id == *run_id
                && pending.phase == StartDispatchPhase::Preparing
                && !pending
                    .stopped_by_person
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                pending.phase = StartDispatchPhase::Dispatching;
                allowed = true;
            }
        });
        allowed
    }

    pub(crate) fn clear_start_hold_pending(&self, id: &ThreadId, run_id: Option<&RunId>) {
        let mut changed = false;
        self.runtime_update(id, |rt| {
            let clear_pending = match run_id {
                Some(run) => rt.start_hold_pending_run.as_ref() == Some(run),
                None => true,
            };
            if clear_pending {
                rt.start_hold_pending_run = None;
                rt.pending_start = None;
            }
            let clear_hold = match run_id {
                Some(run) => rt.start_hold.as_ref().is_some_and(|h| h.run_id == *run),
                None => rt.start_hold.is_some(),
            };
            if clear_hold && rt.start_hold.take().is_some() {
                changed = true;
            }
        });
        if changed {
            self.refresh_overlay_card(id);
        }
    }

    /// `Msg::Stop` with the out-of-band guard ([Host::stop_start_in_flight]): a start in flight
    /// inside `begin_run` is stopped at once (a person's stop when `hold`, as the Stop button;
    /// unmarked otherwise, as an agent's or a peer's `thread.stop`) and `Msg::Stop` follows
    /// unawaited. Otherwise the actor answers as before.
    pub(crate) async fn stop_thread(
        &self,
        id: &ThreadId,
        hold: bool,
    ) -> Result<Option<RunId>, actor::Refusal> {
        let cause = if hold {
            StartStopCause::Person
        } else {
            StartStopCause::Stop
        };
        if let Some(stopped) = self.stop_start_in_flight(id, cause, Msg::Stop { hold, reply: None })
        {
            return stopped.map(Some);
        }
        commands::ask(self, id, |reply| Msg::Stop {
            hold,
            reply: Some(reply),
        })
        .await
    }

    /// `task.cancel` on a thread with the out-of-band guard ([Host::stop_start_in_flight]): a
    /// start in flight inside `begin_run` is cancelled at once with the cancel's reason and origin
    /// for its run, and `Msg::CancelTask` follows unawaited for the rest of its work once
    /// `begin_run` is done. Otherwise the actor answers as before.
    pub(crate) async fn cancel_task(
        &self,
        id: &ThreadId,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
    ) -> Result<actor::CancelTaskOutcome, actor::Refusal> {
        let cause = StartStopCause::Cancel {
            reason: reason.clone(),
            stopped_by: stopped_by.clone(),
        };
        let (reply, _unawaited) = oneshot::channel();
        let follow_up = Msg::CancelTask {
            reason: reason.clone(),
            stopped_by: stopped_by.clone(),
            reply,
        };
        if let Some(stopped) = self.stop_start_in_flight(id, cause, follow_up) {
            return stopped.map(|run_id| actor::CancelTaskOutcome {
                cancelled: true,
                status: "cancelled",
                stopped_run_id: Some(run_id),
            });
        }
        commands::ask(self, id, |reply| Msg::CancelTask {
            reason,
            stopped_by,
            reply,
        })
        .await
    }

    /// `Msg::StopForCapabilityChange` with the out-of-band guard ([Host::stop_start_in_flight]):
    /// a start in flight inside `begin_run` is cancelled at once (its run records the capability
    /// change and `reason`) and the stop follows unawaited, ending the run and the session once
    /// `begin_run` is done. Otherwise the actor answers as before.
    pub(crate) async fn stop_for_capability_change(
        &self,
        id: &ThreadId,
        reason: String,
    ) -> Result<(), actor::Refusal> {
        let cause = StartStopCause::Cancel {
            reason: Some(reason.clone()),
            stopped_by: Some(goat2_contracts::StoppedBy::CapabilitiesChanged),
        };
        let (reply, _unawaited) = oneshot::channel();
        let follow_up = Msg::StopForCapabilityChange(reason.clone(), reply);
        if let Some(stopped) = self.stop_start_in_flight(id, cause, follow_up) {
            return stopped.map(|_| ());
        }
        commands::ask(self, id, |reply| {
            Msg::StopForCapabilityChange(reason, reply)
        })
        .await
    }

    /// The out-of-band stop of a start in flight inside `begin_run` (preparing, or awaiting the
    /// engine's `start_turn`), so a stop or cancel never waits behind it. None when no start of
    /// this thread is in flight: the caller asks the actor as before. Otherwise:
    /// - past the Pool brain deadline of the call this runs in (GOAT2_POOL=1): refused before
    ///   anything is done, as the actor refuses a message it takes after that deadline;
    /// - else the start is stopped now with `cause` for its run ([Host::stop_pending_start_for]),
    ///   and `follow_up` is queued for the actor carrying the call's deadline
    ///   ([commands::with_call_deadline]), so it does nothing once that deadline passed;
    /// - a follow-up the actor can no longer take is an error, never a claimed stop.
    fn stop_start_in_flight(
        &self,
        id: &ThreadId,
        cause: StartStopCause,
        follow_up: Msg,
    ) -> Option<Result<RunId, actor::Refusal>> {
        if !self.start_in_flight(id, None) {
            return None;
        }
        if goat2_host_ports::brain_deadline::call_brain_deadline_passed() {
            return Some(Err(actor::Refusal::new(
                crate::api::Reason::BrainFenced,
                commands::BRAIN_PERMIT_RAN_OUT,
            )));
        }
        let run_id = self.stop_pending_start_for(id, cause)?;
        if !self.send(id, commands::with_call_deadline(follow_up)) {
            return Some(Err(actor::Refusal::new(
                crate::api::Reason::ThreadNotFound,
                format!("thread {id} not found"),
            )));
        }
        Some(Ok(run_id))
    }

    /// Whether the thread's actor is inside `begin_run` with a start in flight (that of `run`,
    /// when given).
    fn start_in_flight(&self, id: &ThreadId, run: Option<&RunId>) -> bool {
        let guard = self.inner.runtime.lock().expect("runtime");
        guard.get(id).is_some_and(|rt| {
            rt.fenced.is_none()
                && rt
                    .pending_start
                    .as_ref()
                    .is_some_and(|pending| run.is_none_or(|run| pending.run_id == *run))
        })
    }

    /// If the thread's actor is currently inside `begin_run` (preparing or awaiting
    /// `session.start_turn`), signal cancellation immediately so `start_turn` is skipped (when
    /// still preparing) or interrupted (when already dispatching). The first stop's `cause` is
    /// what the run records. The engine's interrupt is never awaited here: a driver that does not
    /// answer it must not hold the caller.
    fn stop_pending_start_for(&self, id: &ThreadId, cause: StartStopCause) -> Option<RunId> {
        let mut target: Option<(RunId, Arc<dyn goat2_engine_api::EngineSession>, bool)> = None;
        self.runtime_update(id, |rt| {
            if rt.fenced.is_some() {
                return;
            }
            if let Some(pending) = rt.pending_start.as_mut() {
                // The first stop decides what the run records.
                pending
                    .stop_cause
                    .lock()
                    .expect("start stop cause")
                    .get_or_insert(cause);
                pending
                    .stopped_by_person
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                rt.stopping = true;
                let should_interrupt = match pending.phase {
                    StartDispatchPhase::Preparing | StartDispatchPhase::CancelledBeforeStart => {
                        pending.phase = StartDispatchPhase::CancelledBeforeStart;
                        false
                    }
                    StartDispatchPhase::Dispatching | StartDispatchPhase::StopRequested => {
                        pending.phase = StartDispatchPhase::StopRequested;
                        true
                    }
                };
                pending.stop_notify.notify_waiters();
                target = Some((
                    pending.run_id.clone(),
                    pending.session.clone(),
                    should_interrupt,
                ));
            }
        });
        let (run_id, session, should_interrupt) = target?;
        self.set_run_stop(id, &run_id, false);
        if should_interrupt {
            // Detached, so the stop answers at once. It interrupts only while this run's start is
            // still the one in flight: once begin_run settled it, the actor's own stop handling
            // owns the engine, and a later start never takes this interrupt.
            let host = self.clone();
            let thread = id.clone();
            let run = run_id.clone();
            let task = tokio::spawn(async move {
                if host.start_in_flight(&thread, Some(&run)) {
                    if let Some(hook) = host.inner.opts.before_out_of_band_interrupt_hook.clone() {
                        hook(&thread, &run).await;
                    }
                    let _ = session.interrupt("").await;
                }
            });
            self.track(&task);
        }
        Some(run_id)
    }

    /// Targeted stop for an unowned native turn currently holding this thread's next start
    /// (GOAT 1 `orchestration.stopHeldTurn`, `CodexHeldTurnStop.ts`). Talks directly to the live
    /// engine session while `begin_run` waits, never cancels the pending GOAT run, and returns
    /// `None` unless the active start hold is `unowned_turn` for this exact `native_turn_id`.
    pub(crate) async fn stop_held_turn(
        &self,
        id: &ThreadId,
        native_turn_id: &str,
    ) -> Result<goat2_contracts::StopHeldTurnOutcome, actor::Refusal> {
        if self.inner.store.card(id).is_none() {
            return Err(actor::Refusal::new(
                crate::api::Reason::ThreadNotFound,
                format!("thread {id} not found"),
            ));
        }
        let session = {
            let guard = self.inner.runtime.lock().expect("runtime");
            guard.get(id).and_then(|rt| {
                if rt.fenced.is_some() {
                    return None;
                }
                let hold = rt.start_hold.as_ref()?;
                if hold.reason != goat2_contracts::RunStartHoldReason::UnownedTurn
                    || hold.native_turn_id.as_deref() != Some(native_turn_id)
                {
                    return None;
                }
                let pending = rt.pending_start.as_ref()?;
                (pending.run_id == hold.run_id).then(|| pending.session.clone())
            })
        };
        let Some(session) = session else {
            return Ok(goat2_contracts::StopHeldTurnOutcome::None);
        };
        session
            .stop_held_turn(native_turn_id)
            .await
            .map_err(|err| actor::Refusal::new(crate::api::Reason::Internal, err.to_string()))
    }

    /// Direct non-chat 1-click thread goal control (Resume / Pause / Clear), routed to the
    /// thread actor so it can open/resume a cold engine session when needed and adopt Codex's
    /// auto-resumed goal turn into a real run without injecting chat messages.
    /// Returns a boxed future so `execute_3`'s debug async state machine stays compact.
    pub(crate) fn goal_control<'a>(
        &'a self,
        id: &'a ThreadId,
        action: goat2_contracts::GoalControlAction,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<goat2_contracts::GoalControlResult, actor::Refusal>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            if self.inner.store.card(id).is_none() {
                return Err(actor::Refusal::new(
                    crate::api::Reason::ThreadNotFound,
                    format!("thread {id} not found"),
                ));
            }
            commands::ask(self, id, |reply| actor::Msg::GoalControl { action, reply }).await
        })
    }

    pub(crate) fn publish_start_hold(
        &self,
        id: &ThreadId,
        process_generation: u64,
        event_run_id: &RunId,
        hold: Option<goat2_contracts::RunStartHold>,
    ) {
        let mut changed = false;
        let mut reinterrupt_session: Option<Arc<dyn goat2_engine_api::EngineSession>> = None;
        self.runtime_update(id, |rt| {
            if rt.process_generation != process_generation || !rt.session_alive {
                return;
            }
            match hold {
                Some(hold) => {
                    if rt.fenced.is_some()
                        || rt.start_hold_pending_run.as_ref() != Some(&hold.run_id)
                    {
                        return;
                    }
                    // If the person already stopped this pending start, do not surface a stale
                    // start hold; re-issue interrupt to ensure the engine cancels its guard.
                    if let Some(pending) = rt.pending_start.as_ref()
                        && pending.run_id == hold.run_id
                        && pending
                            .stopped_by_person
                            .load(std::sync::atomic::Ordering::SeqCst)
                    {
                        reinterrupt_session = Some(pending.session.clone());
                        if rt.start_hold.take().is_some() {
                            changed = true;
                        }
                        return;
                    }
                    if rt.start_hold.as_ref() != Some(&hold) {
                        rt.start_hold = Some(hold);
                        changed = true;
                    }
                }
                None => {
                    if rt
                        .start_hold
                        .as_ref()
                        .is_some_and(|h| h.run_id == *event_run_id)
                    {
                        rt.start_hold = None;
                        changed = true;
                    }
                }
            }
        });
        if let Some(session) = reinterrupt_session {
            let task = tokio::spawn(async move {
                let _ = session.interrupt("").await;
            });
            self.track(&task);
        }
        if changed {
            self.refresh_overlay_card(id);
        }
    }

    pub(crate) fn set_run_stop(&self, id: &ThreadId, run_id: &RunId, background: bool) {
        let mut changed = false;
        let requested_at = goat2_contracts::IsoDateTime(crate::util::now_rfc3339());
        self.runtime_update(id, |rt| {
            if rt.fenced.is_some() {
                return;
            }
            match &rt.run_stop {
                Some(existing) if existing.run_id == *run_id => {}
                _ => {
                    rt.run_stop = Some(goat2_contracts::RunStopState {
                        run_id: run_id.clone(),
                        requested_at: requested_at.clone(),
                        unresponsive_at: None,
                        background,
                    });
                    changed = true;
                }
            }
        });
        if changed {
            self.refresh_overlay_card(id);
            let host = self.clone();
            let thread_id = id.clone();
            let run_id = run_id.clone();
            let delay = self.inner.opts.stop_unresponsive_after;
            let task = tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                host.mark_run_stop_unresponsive(&thread_id, &run_id);
            });
            self.track(&task);
        }
    }

    pub(crate) fn mark_run_stop_unresponsive(&self, id: &ThreadId, run_id: &RunId) {
        let mut changed = false;
        let now = goat2_contracts::IsoDateTime(crate::util::now_rfc3339());
        self.runtime_update(id, |rt| {
            if rt.fenced.is_some() {
                return;
            }
            if let Some(stop) = rt.run_stop.as_mut()
                && stop.run_id == *run_id
                && stop.unresponsive_at.is_none()
            {
                stop.unresponsive_at = Some(now.clone());
                changed = true;
            }
        });
        if changed {
            self.refresh_overlay_card(id);
        }
    }

    /// Records that `thread`'s read state was served again (mark_read) without a new cardSeq.
    pub(crate) fn note_read_refreshed(&self, thread: &ThreadId) {
        let head = self.inner.store.card_head();
        self.inner
            .read_refreshes
            .lock()
            .expect("read refreshes")
            .insert(thread.clone(), head);
    }

    /// Threads whose read state changed while the newest cardSeq was `card_seq` or later: a cards
    /// cursor at `card_seq` was taken before that change or at the same point, so it may lack it.
    pub(crate) fn read_refreshed_since(&self, card_seq: u64) -> Vec<ThreadId> {
        let log = self.inner.read_refreshes.lock().expect("read refreshes");
        log.iter()
            .filter(|(_, head)| **head >= card_seq)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// A starting run on an engine that reports TurnStarted: the session is live for this
    /// process generation, but the run is not the active run for GOAT calls yet.
    pub(crate) fn open_start_gate(
        &self,
        id: &ThreadId,
        run_id: &RunId,
        process_generation: u64,
        slot: Arc<sched::RunSlot>,
        binding_hints: crate::screen::ScreenBindingHints,
    ) {
        self.runtime_update(id, |rt| {
            if let Some(old) = rt.start_gate.take() {
                old.state.send_if_modified(refuse);
            }
            rt.busy = true;
            rt.session_alive = true;
            rt.process_generation = process_generation;
            rt.active_run = None;
            rt.screen_turn_id = None;
            rt.stopping = false;
            rt.start_hold = None;
            rt.start_hold_pending_run = None;
            rt.pending_start = None;
            rt.run_stop = None;
            rt.run_slot = None;
            rt.report = None;
            rt.notified.clear();
            rt.last_answer.clear();
            rt.screen_binding_hints = binding_hints;
            rt.start_gate = Some(StartGate {
                run_id: run_id.clone(),
                process_generation,
                slot,
                state: Arc::new(tokio::sync::watch::channel(GateState::Waiting).0),
            });
        });
    }

    /// The engine said the turn GOAT started for run_id runs: it becomes the active run. Only
    /// for the waiting gate of this run and process generation; a duplicate or a stray id
    /// changes nothing.
    pub(crate) fn bind_start_gate(
        &self,
        id: &ThreadId,
        process_generation: u64,
        run_id: &RunId,
        turn_id: &str,
    ) {
        self.runtime_update(id, |rt| {
            let Some(gate) = rt.start_gate.clone() else {
                return;
            };
            if gate.run_id != *run_id
                || gate.process_generation != process_generation
                || rt.process_generation != process_generation
                || gate.current() != GateState::Waiting
            {
                return;
            }
            if rt.active_run.as_ref() != Some(run_id) {
                rt.report = None;
                rt.notified.clear();
                rt.last_answer.clear();
            }
            rt.active_run = Some(run_id.clone());
            rt.screen_turn_id = Some(turn_id.to_owned());
            rt.run_slot = Some(gate.slot.clone());
            gate.state.send_replace(GateState::Bound);
        });
    }

    /// The start of run_id ended without the turn running: held calls are refused.
    pub(crate) fn refuse_start_gate(&self, id: &ThreadId, run_id: &RunId) {
        self.runtime_update(id, |rt| {
            if rt.start_gate.as_ref().is_some_and(|g| g.run_id == *run_id) {
                let gate = rt.start_gate.take().expect("checked");
                gate.state.send_if_modified(refuse);
            }
        });
    }

    /// For a GOAT call that found no active run: when a start is in flight for this process
    /// generation, wait (at most turn_started_hold) for its TurnStarted or its end.
    pub(crate) async fn await_start_gate(&self, id: &ThreadId, process_generation: u64) {
        let gate = self.runtime_of(id).and_then(|rt| rt.start_gate);
        let Some(gate) = gate.filter(|g| g.process_generation == process_generation) else {
            return;
        };
        let mut rx = gate.state.subscribe();
        let _ = tokio::time::timeout(
            self.inner.opts.turn_started_hold,
            rx.wait_for(|s| *s != GateState::Waiting),
        )
        .await;
    }

    /// Sign-in links of the open `signin` requests, oldest first (the order they were set in).
    pub fn signin_links(&self) -> Vec<SigninLink> {
        let links = self.inner.signin_links.lock().expect("signin links");
        let mut out: Vec<&(u64, SigninLink)> = links.1.values().collect();
        out.sort_by_key(|(seq, _)| *seq);
        out.into_iter().map(|(_, link)| link.clone()).collect()
    }

    pub(crate) fn set_signin_link(&self, link: SigninLink) {
        {
            let mut links = self.inner.signin_links.lock().expect("signin links");
            links.0 += 1;
            let seq = links.0;
            links.1.insert(link.request_id.clone(), (seq, link));
        }
        self.inner.providers.publish(self);
    }

    pub(crate) fn forget_signin_link(&self, request_id: &RequestId) {
        let removed = self
            .inner
            .signin_links
            .lock()
            .expect("signin links")
            .1
            .remove(request_id)
            .is_some();
        if removed {
            self.inner.providers.publish(self);
        }
    }

    /// Busy children of a parent (the per-bot child cap counts these).
    pub(crate) fn busy_children(&self, parent: &ThreadId) -> usize {
        self.inner
            .runtime
            .lock()
            .expect("runtime")
            .values()
            .filter(|rt| rt.parent.as_ref() == Some(parent) && rt.busy)
            .count()
    }

    /// Children the given parent run is blocked on (live waits) or started in wait mode.
    pub(crate) fn wait_mode_children(&self, parent_run: &RunId) -> Vec<ThreadId> {
        let mut children: HashSet<ThreadId> = self
            .inner
            .waiters
            .lock()
            .expect("waiters")
            .iter()
            .filter(|(_, ws)| {
                ws.iter().any(|w| {
                    &w.parent_run == parent_run
                        && !w.tx.is_closed()
                        && !w.detached.load(std::sync::atomic::Ordering::Acquire)
                })
            })
            .map(|(child, _)| child.clone())
            .collect();
        if let Some(owned) = self
            .inner
            .wait_mode
            .lock()
            .expect("wait_mode")
            .get(parent_run)
        {
            children.extend(owned.iter().cloned());
        }
        children.into_iter().collect()
    }

    pub(crate) fn record_wait_mode(&self, parent_run: &RunId, child: &ThreadId) {
        self.inner
            .wait_mode
            .lock()
            .expect("wait_mode")
            .entry(parent_run.clone())
            .or_default()
            .insert(child.clone());
    }

    /// A promoted wait: the child leaves the run's wait mode (its wait call returned), and when
    /// it is the caller's own child (started in wait mode by this run, or a direct child it was
    /// waiting on) it stays in the run's Stop set. Peers and remote threads are never stopped.
    pub(crate) fn detach_wait_mode_child(
        &self,
        caller: &ThreadId,
        parent_run: &RunId,
        child: &ThreadId,
    ) {
        let started_in_wait_mode = self
            .inner
            .wait_mode
            .lock()
            .expect("wait_mode")
            .get(parent_run)
            .is_some_and(|children| children.contains(child));
        let own_child = started_in_wait_mode
            || self
                .inner
                .store
                .card(child)
                .and_then(|card| card.parent)
                .is_some_and(|parent| &parent.thread_id == caller);
        self.forget_wait_mode_children(parent_run, std::slice::from_ref(child));
        if own_child {
            self.inner
                .promoted_waits
                .lock()
                .expect("promoted_waits")
                .entry(parent_run.clone())
                .or_default()
                .insert(child.clone());
        }
    }

    /// The run's promoted wait children (see `promoted_waits`), taken out for Stop.
    pub(crate) fn take_promoted_waits(&self, parent_run: &RunId) -> Vec<ThreadId> {
        self.inner
            .promoted_waits
            .lock()
            .expect("promoted_waits")
            .remove(parent_run)
            .map(|children| children.into_iter().collect())
            .unwrap_or_default()
    }

    pub(crate) fn forget_wait_mode(&self, parent_run: &RunId) {
        self.inner
            .wait_mode
            .lock()
            .expect("wait_mode")
            .remove(parent_run);
        self.inner
            .promoted_waits
            .lock()
            .expect("promoted_waits")
            .remove(parent_run);
    }

    pub(crate) fn forget_wait_mode_children(&self, parent_run: &RunId, children: &[ThreadId]) {
        if children.is_empty() {
            return;
        }
        let mut wait_mode = self.inner.wait_mode.lock().expect("wait_mode");
        if let Some(list) = wait_mode.get_mut(parent_run) {
            list.retain(|id| !children.contains(id));
            if list.is_empty() {
                wait_mode.remove(parent_run);
            }
        }
    }

    /// Whether a wait call is blocked on this child now (diagnostics and tests).
    pub fn waiting_on(&self, child: &ThreadId) -> bool {
        self.has_live_waiter(child)
    }

    /// A wait call is still blocked on this child.
    pub(crate) fn has_live_waiter(&self, child: &ThreadId) -> bool {
        self.inner
            .waiters
            .lock()
            .expect("waiters")
            .get(child)
            .is_some_and(|ws| {
                ws.iter().any(|w| {
                    !w.tx.is_closed()
                        && (!w.detached.load(std::sync::atomic::Ordering::Acquire)
                            || w.deliver_if_detached)
                })
            })
    }

    pub(crate) fn has_live_child_waiter(&self, child: &ThreadId, caller: &ThreadId) -> bool {
        self.inner
            .waiters
            .lock()
            .expect("waiters")
            .get(child)
            .is_some_and(|ws| {
                ws.iter().any(|w| {
                    &w.caller_thread == caller
                        && !w.tx.is_closed()
                        && !w.detached.load(std::sync::atomic::Ordering::Acquire)
                })
            })
    }

    /// Drop waiters whose call already returned (timeout).
    pub(crate) fn prune_waiters(&self, child: &ThreadId) {
        let mut waiters = self.inner.waiters.lock().expect("waiters");
        if let Some(ws) = waiters.get_mut(child) {
            ws.retain(|w| !w.tx.is_closed());
            if ws.is_empty() {
                waiters.remove(child);
            }
        }
    }

    /// Refusal message when a parent hits its configured concurrent-child budget.
    pub(crate) fn child_budget_message(&self) -> String {
        self.inner.opts.child_budget_message()
    }

    /// Reserve one child slot under the parent's cap, atomically with the busy count. The slot
    /// is released when the guard drops (after the child's first input made it busy).
    pub(crate) fn reserve_child(&self, parent: &ThreadId) -> Option<ChildReservation> {
        let mut reserved = self.inner.child_reservations.lock().expect("reservations");
        let pending = reserved.get(parent).copied().unwrap_or(0);
        if self.busy_children(parent) + pending >= self.inner.opts.max_children {
            return None;
        }
        *reserved.entry(parent.clone()).or_default() += 1;
        Some(ChildReservation {
            host: self.clone(),
            parent: parent.clone(),
        })
    }

    /// Release every waiter of a parent run without a result (Stop / interrupt).
    pub(crate) fn drop_waiters_of(&self, parent_run: &RunId) {
        for ws in self.inner.waiters.lock().expect("waiters").values_mut() {
            ws.retain(|w| {
                &w.parent_run != parent_run || w.detached.load(std::sync::atomic::Ordering::Acquire)
            });
        }
    }

    /// Detach any live waiters and wait-mode ownership referencing a promoted child thread.
    pub(crate) fn detach_child_waiters(&self, child: &ThreadId) {
        self.inner.waiters.lock().expect("waiters").remove(child);
        for children in self.inner.wait_mode.lock().expect("wait_mode").values_mut() {
            children.remove(child);
        }
        for children in self
            .inner
            .promoted_waits
            .lock()
            .expect("promoted_waits")
            .values_mut()
        {
            children.remove(child);
        }
    }

    pub(crate) fn add_waiter_with_detached(
        &self,
        child: &ThreadId,
        caller_thread: &ThreadId,
        parent_run: RunId,
        detached: Arc<std::sync::atomic::AtomicBool>,
        deliver_if_detached: bool,
    ) -> oneshot::Receiver<ChildOutcome> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .waiters
            .lock()
            .expect("waiters")
            .entry(child.clone())
            .or_default()
            .push(Waiter {
                caller_thread: caller_thread.clone(),
                parent_run,
                tx,
                detached,
                deliver_if_detached,
            });
        rx
    }

    /// Deliver a child outcome to its waiters. True if a wait received it.
    pub(crate) fn deliver_to_waiters(&self, outcome: &ChildOutcome) -> bool {
        self.deliver_to_waiters_for(outcome, None)
    }

    pub(crate) fn deliver_to_parent_waiters(
        &self,
        outcome: &ChildOutcome,
        caller: &ThreadId,
    ) -> bool {
        self.deliver_to_waiters_for(outcome, Some(caller))
    }

    pub(super) fn deliver_to_waiters_for(
        &self,
        outcome: &ChildOutcome,
        caller: Option<&ThreadId>,
    ) -> bool {
        let waiters = self
            .inner
            .waiters
            .lock()
            .expect("waiters")
            .remove(&outcome.child_thread_id)
            .unwrap_or_default();
        let mut delivered = false;
        for w in waiters {
            if !w.detached.load(std::sync::atomic::Ordering::Acquire) || w.deliver_if_detached {
                let matches = caller.is_none_or(|id| &w.caller_thread == id);
                let sent = w.tx.send(outcome.clone()).is_ok();
                delivered |= matches && sent;
            }
        }
        delivered
    }
}
