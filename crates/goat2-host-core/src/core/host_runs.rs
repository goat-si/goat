//! Run runtime, start holds and gates, sign-in links, child waiters and waits: [Host] methods moved out of `core/mod.rs` unchanged (PART_HOT W3 slice 8).

use super::*;

impl Host {
    pub fn runtime_update(&self, id: &ThreadId, f: impl FnOnce(&mut Runtime)) {
        let wake = {
            let mut rt = self.inner.runtime.lock().expect("runtime");
            let entry = rt.entry(id.clone()).or_default();
            let was_stopping = entry.stopping;
            let was_fenced = entry.fenced.is_some();
            let was_busy = entry.busy;
            let prev_run = entry.active_run.clone();
            let prev_gen = entry.process_generation;
            f(entry);
            if was_busy && !entry.busy {
                entry.idle.notify_waiters();
            }
            (!was_stopping && entry.stopping)
                || (!was_fenced && entry.fenced.is_some())
                || entry.active_run != prev_run
                || entry.process_generation != prev_gen
        };
        if wake {
            self.notify_secret_request(id);
        }
    }

    pub fn runtime_of(&self, id: &ThreadId) -> Option<Runtime> {
        self.inner.runtime.lock().expect("runtime").get(id).cloned()
    }

    /// Completes when `busy` of the thread ends after this call. A run's last line is published
    /// before that, so a wait that reads `busy` takes this first and then also waits on it.
    pub(crate) fn idle_signal(
        &self,
        id: &ThreadId,
    ) -> std::pin::Pin<Box<tokio::sync::futures::OwnedNotified>> {
        let idle = self.runtime_of(id).unwrap_or_default().idle;
        let mut signal = Box::pin(idle.notified_owned());
        signal.as_mut().enable();
        signal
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
    pub fn with_fence(&self, card: goat2_contracts::ThreadCard) -> goat2_contracts::ThreadCard {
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
    pub fn refresh_overlay_card(&self, id: &ThreadId) {
        self.note_read_refreshed(std::slice::from_ref(id));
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
        let mut stopped_at_registration: Option<RunId> = None;
        self.runtime_update(id, |rt| {
            if rt.process_generation != process_generation {
                return;
            }
            rt.start_hold_pending_run = run_id.cloned();
            rt.pending_start = match (run_id, session) {
                (Some(run), Some(sess)) => {
                    // A stop or cancel that came while this start was entering begin_run, before
                    // it was registered here, went to the actor with a request armed: the start
                    // registers already stopped with its cause, so begin_run never dispatches it.
                    let phase = match take_stop_requests(rt, run) {
                        Some(cause) => {
                            *stop_cause.lock().expect("start stop cause") = Some(cause);
                            stopped_by_person.store(true, std::sync::atomic::Ordering::SeqCst);
                            rt.stopping = true;
                            stopped_at_registration = Some(run.clone());
                            StartDispatchPhase::CancelledBeforeStart
                        }
                        None => StartDispatchPhase::Preparing,
                    };
                    Some(PendingStart {
                        run_id: run.clone(),
                        session: sess,
                        stopped_by_person: stopped_by_person.clone(),
                        stop_cause: stop_cause.clone(),
                        stop_notify: stop_notify.clone(),
                        phase,
                    })
                }
                _ => None,
            };
            if run_id.is_none() && rt.start_hold.take().is_some() {
                changed = true;
            }
        });
        if let Some(run) = stopped_at_registration {
            self.set_run_stop(id, &run, false);
        }
        if changed {
            self.refresh_overlay_card(id);
        }
        (stopped_by_person, stop_notify, stop_cause)
    }

    /// Marks the start just registered for run as stopped with cause, before it dispatched: a stop
    /// an earlier registration of the same start took (during its pre-run checkpoint) carries over
    /// to the registration begin_run makes after publishing the run.
    pub(crate) fn carry_start_stop(&self, id: &ThreadId, run_id: &RunId, cause: StartStopCause) {
        let mut carried = false;
        self.runtime_update(id, |rt| {
            if let Some(pending) = rt.pending_start.as_mut()
                && pending.run_id == *run_id
            {
                pending
                    .stop_cause
                    .lock()
                    .expect("start stop cause")
                    .get_or_insert(cause);
                pending
                    .stopped_by_person
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                if matches!(pending.phase, StartDispatchPhase::Preparing) {
                    pending.phase = StartDispatchPhase::CancelledBeforeStart;
                }
                pending.stop_notify.notify_waiters();
                rt.stopping = true;
                carried = true;
            }
        });
        if carried {
            self.set_run_stop(id, run_id, false);
        }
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

    /// Msg::Stop with the stop guard ([Host::admit_stop]): a start in flight inside begin_run is
    /// stopped at once (a person's stop when hold, as the Stop button; unmarked otherwise, as an
    /// agent's or a peer's thread.stop) and Msg::Stop follows unawaited; a start still entering
    /// begin_run registers already stopped. Otherwise the actor answers as before.
    pub async fn stop_thread(
        &self,
        id: &ThreadId,
        hold: bool,
    ) -> Result<Option<RunId>, actor::Refusal> {
        self.stop_run(id, hold, None).await
    }

    /// [Self::stop_thread], but never of another start or run than the `expected` one (`stale_run`).
    pub async fn stop_run(
        &self,
        id: &ThreadId,
        hold: bool,
        expected: Option<&RunId>,
    ) -> Result<Option<RunId>, actor::Refusal> {
        let cause = if hold {
            StartStopCause::Person
        } else {
            StartStopCause::Stop
        };
        let (reply, slot) = ReplySlot::channel();
        let fence = expected.map(|run| actor::StopFence {
            run: run.clone(),
            overtaken: Arc::default(),
        });
        let stop = |reply| Msg::Stop {
            hold,
            fence: fence.clone(),
            reply,
        };
        // Another machine's stop under its caller's ceiling is decided in the actor alone, where the
        // ceiling is checked: a start in flight is not stopped here past that check.
        let request = if goat2_host_ports::remote_symmetry::call_ceiling().is_some() {
            None
        } else {
            match self.admit_stop(id, cause, fence.as_ref(), stop(None), slot.clone()) {
                StopAdmission::Done(stopped) => return stopped.map(Some),
                StopAdmission::Ask(request) => request,
            }
        };
        self.stop_request_armed(id).await;
        let overtaken = fence.as_ref().map(|fence| fence.overtaken.wait());
        let answer = tokio::select! {
            biased;
            Some(_) = futures_util::future::OptionFuture::from(overtaken) => Err(actor::stale_stop()),
            answer = self.ask_through(id, &slot, stop(Some(reply))) => answer,
        };
        match request.and_then(StopRequestGuard::finish) {
            Some(run_id) => Ok(Some(run_id)),
            None => answer,
        }
    }

    /// task.cancel on a thread with the stop guard ([Host::admit_stop]): a start in flight inside
    /// begin_run is cancelled at once with the cancel's reason and origin for its run, and
    /// Msg::CancelTask follows unawaited for the rest of its work once begin_run is done; a start
    /// still entering begin_run registers already cancelled. Otherwise the actor answers as before.
    pub async fn cancel_task(
        &self,
        id: &ThreadId,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
    ) -> Result<actor::CancelTaskOutcome, actor::Refusal> {
        self.cancel_task_with(id, reason, stopped_by, false).await
    }

    /// [Self::cancel_task]; `hold` holds the queue without a stopper too (stopCascade).
    pub(crate) async fn cancel_task_with(
        &self,
        id: &ThreadId,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        hold: bool,
    ) -> Result<actor::CancelTaskOutcome, actor::Refusal> {
        let cause = StartStopCause::Cancel {
            reason: reason.clone(),
            stopped_by: stopped_by.clone(),
        };
        let (reply, _unawaited) = oneshot::channel();
        let follow_up = Msg::CancelTask {
            reason: reason.clone(),
            stopped_by: stopped_by.clone(),
            hold,
            reply,
        };
        let cancelled = |run_id| actor::CancelTaskOutcome {
            cancelled: true,
            status: "cancelled",
            stopped_run_id: Some(run_id),
        };
        let (reply, slot) = ReplySlot::channel();
        let request = match self.admit_stop(id, cause, None, follow_up, slot.clone()) {
            StopAdmission::Done(stopped) => return stopped.map(cancelled),
            StopAdmission::Ask(request) => request,
        };
        self.stop_request_armed(id).await;
        let message = Msg::CancelTask {
            reason,
            stopped_by,
            hold,
            reply,
        };
        let answer = self.ask_through(id, &slot, message).await;
        match request.and_then(StopRequestGuard::finish) {
            Some(run_id) => Ok(cancelled(run_id)),
            None => answer,
        }
    }

    /// Msg::StopForCapabilityChange with the stop guard ([Host::admit_stop]): a start in flight
    /// inside begin_run is cancelled at once (its run records the capability change and reason)
    /// and the stop follows unawaited, ending the run and the session once begin_run is done; a
    /// start still entering begin_run registers already cancelled. Otherwise the actor answers as
    /// before.
    pub async fn stop_for_capability_change(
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
        let (reply, slot) = ReplySlot::channel();
        let request = match self.admit_stop(id, cause, None, follow_up, slot.clone()) {
            StopAdmission::Done(stopped) => return stopped.map(|_| ()),
            StopAdmission::Ask(request) => request,
        };
        self.stop_request_armed(id).await;
        let message = Msg::StopForCapabilityChange(reason, reply);
        let answer = self.ask_through(id, &slot, message).await;
        match request.and_then(StopRequestGuard::finish) {
            Some(_) => Ok(()),
            None => answer,
        }
    }

    /// Test seam: the hook awaited between arming a stop request and sending its message.
    async fn stop_request_armed(&self, id: &ThreadId) {
        if let Some(hook) = self.inner.opts.after_stop_request_armed_hook.clone() {
            hook(id).await;
        }
    }

    /// Orders a stop or cancel against the thread's start admission, under the runtime lock that
    /// also registers starts ([Host::set_start_hold_pending]), so it never waits behind a start:
    /// - past the Pool brain deadline of the call this runs in (GOAT2_POOL=1): refused before
    ///   anything is done, as the actor refuses a message it takes after that deadline;
    /// - a start in flight inside begin_run (preparing, or awaiting the engine's start_turn) is
    ///   stopped now with cause for its run: skipped before dispatch, or interrupted during it by
    ///   a detached interrupt that never holds the caller and that the thread's next start waits
    ///   out ([Runtime::start_interrupts]). follow_up is queued for the actor carrying the call's
    ///   deadline ([commands::with_call_deadline]), so it does nothing once that deadline passed;
    ///   a follow-up the actor can no longer take is an error, never a claimed stop;
    /// - otherwise the caller asks the actor, with a stop request armed meanwhile
    ///   ([Runtime::stop_requests]): a start that registers before the actor takes the message
    ///   registers already stopped, so the ask never waits on the engine.
    fn admit_stop(
        &self,
        id: &ThreadId,
        cause: StartStopCause,
        fence: Option<&actor::StopFence>,
        follow_up: Msg,
        answer: Arc<dyn StopAnswer>,
    ) -> StopAdmission {
        if goat2_host_ports::brain_deadline::call_brain_deadline_passed() {
            return StopAdmission::Done(Err(actor::Refusal::new(
                crate::api::Reason::BrainFenced,
                commands::BRAIN_PERMIT_RAN_OUT,
            )));
        }
        let deadline = goat2_host_ports::brain_deadline::call_brain_deadline();
        let token = NEXT_STOP_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut cause = Some(cause);
        let mut admitted = Admitted::Fenced;
        self.runtime_update(id, |rt| {
            if rt.fenced.is_some() {
                return;
            }
            let Some(cause) = cause.take() else {
                return;
            };
            let process_generation = rt.process_generation;
            match rt.pending_start.as_mut() {
                Some(pending) if fence.is_some_and(|f| f.run != pending.run_id) => {
                    admitted = Admitted::OtherRun;
                }
                Some(pending) => {
                    // The first stop decides what the run records.
                    pending
                        .stop_cause
                        .lock()
                        .expect("start stop cause")
                        .get_or_insert(cause);
                    pending
                        .stopped_by_person
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                    let should_interrupt = match pending.phase {
                        StartDispatchPhase::Preparing
                        | StartDispatchPhase::CancelledBeforeStart => {
                            pending.phase = StartDispatchPhase::CancelledBeforeStart;
                            false
                        }
                        StartDispatchPhase::Dispatching | StartDispatchPhase::StopRequested => {
                            pending.phase = StartDispatchPhase::StopRequested;
                            true
                        }
                    };
                    pending.stop_notify.notify_waiters();
                    admitted = Admitted::InFlight {
                        run_id: pending.run_id.clone(),
                        session: pending.session.clone(),
                        interrupt: should_interrupt
                            .then(|| rt.start_interrupts.arm(process_generation)),
                    };
                    rt.stopping = true;
                }
                None => {
                    rt.stop_requests.push(StopRequest {
                        token,
                        cause,
                        fence: fence.cloned(),
                        deadline,
                        armed: true,
                        answer: answer.clone(),
                        stopped_run: None,
                    });
                    admitted = Admitted::Requested;
                }
            }
        });
        match admitted {
            Admitted::Fenced => StopAdmission::Ask(None),
            Admitted::OtherRun => StopAdmission::Done(Err(actor::stale_stop())),
            Admitted::Requested => StopAdmission::Ask(Some(StopRequestGuard {
                host: self.clone(),
                thread: id.clone(),
                token,
            })),
            Admitted::InFlight {
                run_id,
                session,
                interrupt,
            } => {
                self.set_run_stop(id, &run_id, false);
                if let Some(guard) = interrupt {
                    self.spawn_start_interrupt(id, &run_id, session, guard);
                }
                if !self.send(id, commands::with_call_deadline(follow_up)) {
                    return StopAdmission::Done(Err(actor::Refusal::new(
                        crate::api::Reason::ThreadNotFound,
                        format!("thread {id} not found"),
                    )));
                }
                StopAdmission::Done(Ok(run_id))
            }
        }
    }

    /// Interrupts a stopped start that is being dispatched, detached so the stop answers at once
    /// even when the engine's driver never answers. The interrupt names no turn, and an engine
    /// applies such an interrupt to the start it holds when it lands (Codex: its current dispatch):
    /// it goes out only while run is still the start in flight (once begin_run settled it, the
    /// actor's own stop handling owns the engine), and guard keeps the thread's next start from
    /// dispatching until it was delivered or abandoned ([Host::await_start_interrupts]).
    fn spawn_start_interrupt(
        &self,
        id: &ThreadId,
        run_id: &RunId,
        session: Arc<dyn goat2_engine_api::EngineSession>,
        guard: StartInterruptGuard,
    ) {
        let host = self.clone();
        let thread = id.clone();
        let run = run_id.clone();
        let task = tokio::spawn(async move {
            let _delivered_or_abandoned = guard;
            if host.start_in_flight(&thread, &run) {
                if let Some(hook) = host.inner.opts.before_out_of_band_interrupt_hook.clone() {
                    hook(&thread, &run).await;
                }
                let _ = session.interrupt("").await;
            }
        });
        self.track(&task);
    }

    /// Whether run is the start in flight inside the thread's begin_run.
    fn start_in_flight(&self, id: &ThreadId, run: &RunId) -> bool {
        let guard = self.inner.runtime.lock().expect("runtime");
        guard.get(id).is_some_and(|rt| {
            rt.fenced.is_none()
                && rt
                    .pending_start
                    .as_ref()
                    .is_some_and(|pending| pending.run_id == *run)
        })
    }

    /// Where the next turn on session process_generation of the thread stands against the
    /// out-of-band interrupts sent to that session (they name no turn, so one landing during its
    /// dispatch would cancel it): none outstanding, still within the stop grace (grace) of the
    /// first time the turn met them, or past it.
    pub(crate) fn start_interrupts_state(
        &self,
        id: &ThreadId,
        process_generation: u64,
        grace: std::time::Duration,
    ) -> StartInterrupts {
        let mut guard = self.inner.runtime.lock().expect("runtime");
        let Some(rt) = guard.get_mut(id) else {
            return StartInterrupts::Clear;
        };
        if rt.start_interrupts.outstanding(process_generation) == 0 {
            rt.start_interrupts_overdue_at = None;
            return StartInterrupts::Clear;
        }
        let now = tokio::time::Instant::now();
        let overdue_at = match rt.start_interrupts_overdue_at {
            Some((generation, at)) if generation == process_generation => at,
            _ => {
                let at = now + grace;
                rt.start_interrupts_overdue_at = Some((process_generation, at));
                at
            }
        };
        let fence = rt.start_interrupts.clone();
        if now < overdue_at {
            StartInterrupts::Waiting {
                fence,
                recheck_at: overdue_at,
            }
        } else {
            StartInterrupts::Overdue {
                fence,
                recheck_at: now + grace,
            }
        }
    }

    /// Arms the one waiter of the thread that wakes its actor ([actor::Msg::Tick]) once the
    /// interrupts to session process_generation settle or at recheck_at, whichever comes first;
    /// false when one is armed already. The waiter holds a weak mailbox sender only.
    pub(crate) fn arm_start_interrupts_waiter(
        &self,
        id: &ThreadId,
        process_generation: u64,
        fence: StartInterruptFence,
        recheck_at: tokio::time::Instant,
        mailbox: tokio::sync::mpsc::WeakUnboundedSender<Msg>,
    ) -> bool {
        let mut armed = false;
        self.runtime_update(id, |rt| {
            if !rt.start_interrupts_waiter {
                rt.start_interrupts_waiter = true;
                armed = true;
            }
        });
        if !armed {
            return false;
        }
        let host = self.clone();
        let thread = id.clone();
        let task = tokio::spawn(async move {
            tokio::select! {
                () = fence.settled(process_generation) => {}
                () = tokio::time::sleep_until(recheck_at) => {}
            }
            host.runtime_update(&thread, |rt| rt.start_interrupts_waiter = false);
            if let Some(mailbox) = mailbox.upgrade() {
                let _ = mailbox.send(Msg::Tick);
            }
        });
        self.track(&task);
        true
    }

    /// Ends thread's engine session (process generation pgen) the host stopped waiting on, off the
    /// actor, as the actor's stop would: it waits for the memory withdrawal (when the session's
    /// memory was withdrawn) within that stop's bound, then for the shutdown within
    /// [ENGINE_SHUTDOWN_BUDGET], and a session whose shutdown does not finish in time has its
    /// process group killed ([crate::core::host_lifecycle::kill_engine_group]). The session
    /// leaves the live sessions and is kept in the retiring ones until that ends, so host
    /// shutdown still waits for it or kills it; once shutdown has begun, its group is killed at
    /// once.
    pub(crate) fn retire_engine_session(
        &self,
        thread: &ThreadId,
        pgen: u64,
        session: Arc<dyn goat2_engine_api::EngineSession>,
        withdrawal: Option<StopWithdrawal>,
    ) {
        let group = session.process_group_id();
        let host_stopped = withdrawal.as_ref().map(|w| w.host_stopped.clone());
        // Under the sessions lock, as host shutdown drains both: the engine is in exactly one of
        // the two when shutdown takes them.
        let mut sessions = self.inner.sessions.lock().expect("sessions");
        if sessions.get(thread).is_some_and(|(p, _)| *p == pgen) {
            sessions.remove(thread);
        }
        if self
            .inner
            .engine_lifecycle
            .shutting_down
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            drop(sessions);
            // Host shutdown has taken the engines already and nothing waits on this one, which
            // stopped answering: it ends with the host now.
            if let Some(host_stopped) = host_stopped {
                host_stopped.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            if let Some(group) = group {
                crate::core::host_lifecycle::kill_engine_group(group);
            }
            return;
        }
        let id = self
            .inner
            .engine_lifecycle
            .retire_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let retiring = self.inner.engine_lifecycle.retiring_engines.clone();
        // Held while the task is spawned: it can only leave the map after it is in it.
        let mut entries = retiring.lock().expect("retiring engines");
        let task = tokio::spawn({
            let retiring = retiring.clone();
            async move {
                if let Some(withdrawal) = withdrawal {
                    withdrawal.wait().await;
                }
                if tokio::time::timeout(ENGINE_SHUTDOWN_BUDGET, session.shutdown())
                    .await
                    .is_err()
                    && let Some(group) = group
                {
                    crate::core::host_lifecycle::kill_engine_group(group);
                }
                retiring.lock().expect("retiring engines").remove(&id);
            }
        });
        entries.insert(
            id,
            RetiringEngine {
                task,
                group,
                host_stopped,
            },
        );
    }

    /// Sends a stop's own message, carrying the call's brain deadline as [commands::ask] does, and
    /// waits for its answer through slot, the reply its stop request watches ([StopRequest::answer]).
    async fn ask_through<T: Send + 'static>(
        &self,
        id: &ThreadId,
        slot: &Arc<Mutex<ReplySlot<T>>>,
        message: Msg,
    ) -> Result<T, actor::Refusal> {
        let deadline = goat2_host_ports::brain_deadline::call_brain_deadline();
        if !self.send(id, commands::with_call_deadline(message)) {
            return Err(actor::Refusal::new(
                crate::api::Reason::ThreadNotFound,
                format!("thread {id} not found"),
            ));
        }
        match ReplySlot::wait(slot).await {
            Some(answer) => answer,
            // Dropped unanswered: taken after the deadline, or the actor stopped.
            None => Err(match deadline {
                Some(deadline) if deadline.passed() => actor::Refusal::new(
                    crate::api::Reason::BrainFenced,
                    commands::BRAIN_PERMIT_RAN_OUT,
                ),
                _ => {
                    actor::Refusal::new(crate::api::Reason::Internal, "the thread's actor stopped")
                }
            }),
        }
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
    pub fn goal_control<'a>(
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
        let mut reinterrupt: Option<(
            Arc<dyn goat2_engine_api::EngineSession>,
            StartInterruptGuard,
        )> = None;
        let hold_run = hold.as_ref().map(|hold| hold.run_id.clone());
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
                        reinterrupt = Some((
                            pending.session.clone(),
                            rt.start_interrupts.arm(process_generation),
                        ));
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
        if let (Some((session, guard)), Some(hold)) = (reinterrupt, hold_run.as_ref()) {
            self.spawn_start_interrupt(id, hold, session, guard);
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

    /// Records that the threads' read state was served again (mark_read) without a new cardSeq.
    pub fn note_read_refreshed(&self, threads: &[ThreadId]) {
        let head = self.inner.store.card_head();
        let mut log = self.inner.read_refreshes.lock().expect("read refreshes");
        log.extend(threads.iter().map(|id| (id.clone(), head)));
    }

    /// Threads whose read state changed while the newest cardSeq was `card_seq` or later: a cards
    /// cursor at `card_seq` was taken before that change or at the same point, so it may lack it.
    pub fn read_refreshed_since(&self, card_seq: u64) -> Vec<ThreadId> {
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

    /// The start of run_id ended without its turn running: held calls refused, a bound run unbound.
    pub(crate) fn refuse_start_gate(&self, id: &ThreadId, run_id: &RunId) {
        self.runtime_update(id, |rt| {
            if rt.start_gate.as_ref().is_some_and(|g| g.run_id == *run_id) {
                let gate = rt.start_gate.take().expect("checked");
                if !gate.state.send_if_modified(refuse) && rt.active_run.as_ref() == Some(run_id) {
                    (rt.active_run, rt.run_slot, rt.screen_turn_id) = (None, None, None);
                    rt.screen_binding_hints = Default::default();
                }
            }
        });
    }

    /// For a GOAT call that found no active run: when a start is in flight for this process
    /// generation, wait (at most turn_started_hold) for its TurnStarted or its end.
    pub async fn await_start_gate(&self, id: &ThreadId, process_generation: u64) {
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
    pub fn wait_mode_children(&self, parent_run: &RunId) -> Vec<ThreadId> {
        let mut children: HashSet<ThreadId> = self
            .inner
            .child_waits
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
            .child_waits
            .wait_mode
            .lock()
            .expect("wait_mode")
            .get(parent_run)
        {
            children.extend(owned.iter().cloned());
        }
        children.into_iter().collect()
    }

    pub fn record_wait_mode(&self, parent_run: &RunId, child: &ThreadId) {
        self.inner
            .child_waits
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
    pub fn detach_wait_mode_child(&self, caller: &ThreadId, parent_run: &RunId, child: &ThreadId) {
        let started_in_wait_mode = self
            .inner
            .child_waits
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
                .child_waits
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
            .child_waits
            .promoted_waits
            .lock()
            .expect("promoted_waits")
            .remove(parent_run)
            .map(|children| children.into_iter().collect())
            .unwrap_or_default()
    }

    pub(crate) fn forget_wait_mode(&self, parent_run: &RunId) {
        self.inner
            .child_waits
            .wait_mode
            .lock()
            .expect("wait_mode")
            .remove(parent_run);
        self.inner
            .child_waits
            .promoted_waits
            .lock()
            .expect("promoted_waits")
            .remove(parent_run);
    }

    pub(crate) fn forget_wait_mode_children(&self, parent_run: &RunId, children: &[ThreadId]) {
        if children.is_empty() {
            return;
        }
        let mut wait_mode = self.inner.child_waits.wait_mode.lock().expect("wait_mode");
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
            .child_waits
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
            .child_waits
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
    pub fn prune_waiters(&self, child: &ThreadId) {
        let mut waiters = self.inner.child_waits.waiters.lock().expect("waiters");
        if let Some(ws) = waiters.get_mut(child) {
            ws.retain(|w| !w.tx.is_closed());
            if ws.is_empty() {
                waiters.remove(child);
            }
        }
    }

    /// Refusal message when a parent hits its configured concurrent-child budget.
    pub fn child_budget_message(&self) -> String {
        self.inner.opts.child_budget_message()
    }

    /// Reserve one child slot under the parent's cap, atomically with the busy count. The slot
    /// is released when the guard drops (after the child's first input made it busy).
    pub fn reserve_child(&self, parent: &ThreadId) -> Option<ChildReservation> {
        let mut reserved = self
            .inner
            .child_waits
            .child_reservations
            .lock()
            .expect("reservations");
        let pending = reserved.get(parent).copied().unwrap_or(0);
        // The parent may have been deleted after child admission read its card. Deletion holds
        // this table's sentinel until the card is gone, so this check closes both sides of that race.
        if self.inner.store.card(parent).is_none()
            || pending >= self.inner.opts.max_children
            || self.busy_children(parent) >= self.inner.opts.max_children - pending
        {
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
        for ws in self
            .inner
            .child_waits
            .waiters
            .lock()
            .expect("waiters")
            .values_mut()
        {
            ws.retain(|w| {
                &w.parent_run != parent_run || w.detached.load(std::sync::atomic::Ordering::Acquire)
            });
        }
    }

    /// Detach any live waiters and wait-mode ownership referencing a promoted child thread.
    pub fn detach_child_waiters(&self, child: &ThreadId) {
        self.inner
            .child_waits
            .waiters
            .lock()
            .expect("waiters")
            .remove(child);
        for children in self
            .inner
            .child_waits
            .wait_mode
            .lock()
            .expect("wait_mode")
            .values_mut()
        {
            children.remove(child);
        }
        for children in self
            .inner
            .child_waits
            .promoted_waits
            .lock()
            .expect("promoted_waits")
            .values_mut()
        {
            children.remove(child);
        }
    }

    pub fn add_waiter_with_detached(
        &self,
        child: &ThreadId,
        caller_thread: &ThreadId,
        parent_run: RunId,
        detached: Arc<std::sync::atomic::AtomicBool>,
        deliver_if_detached: bool,
    ) -> oneshot::Receiver<ChildOutcome> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .child_waits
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
    pub fn deliver_to_waiters(&self, outcome: &ChildOutcome) -> bool {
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
            .child_waits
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

/// Where [Host::admit_stop] left a stop: done out of band (or refused), or for the actor to
/// answer with an armed stop request (none on a fenced thread).
enum StopAdmission {
    Done(Result<RunId, actor::Refusal>),
    Ask(Option<StopRequestGuard>),
}

/// The cause of the first armed stop request of a thread whose start `run` registers now: every
/// armed request is taken by it (each asked the actor to stop what comes next) and records `run`;
/// one past its call's brain deadline stops nothing.
fn take_stop_requests(rt: &mut Runtime, run: &RunId) -> Option<StartStopCause> {
    let mut cause = None;
    for request in rt.stop_requests.iter_mut().filter(|request| request.armed) {
        request.armed = false;
        // Its own message was answered (or dropped): the stop is done, and a later start is not
        // its to stop. Past its call's brain deadline it stops nothing either.
        if request.answer.answered() || request.deadline.is_some_and(|deadline| deadline.passed()) {
            continue;
        }
        if let Some(fence) = request.fence.as_ref().filter(|fence| fence.run != *run) {
            // Its run is over. Its message would wait behind this start for the same answer.
            let _ = fence.overtaken.set(());
            continue;
        }
        request.stopped_run = Some(run.clone());
        cause.get_or_insert_with(|| request.cause.clone());
    }
    cause
}

enum Admitted {
    Fenced,
    /// The start in flight is not the run the stop names.
    OtherRun,
    Requested,
    InFlight {
        run_id: RunId,
        session: Arc<dyn goat2_engine_api::EngineSession>,
        interrupt: Option<StartInterruptGuard>,
    },
}

static NEXT_STOP_REQUEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// An armed stop request of its requester ([Runtime::stop_requests]); withdrawn when it is
/// finished or dropped (a requester that gave up), so it never outlives the ask it covers.
struct StopRequestGuard {
    host: Host,
    thread: ThreadId,
    token: u64,
}

impl StopRequestGuard {
    /// Withdraws the request; the run whose start it stopped at registration, if one did.
    fn finish(self) -> Option<RunId> {
        self.withdraw()
    }

    fn withdraw(&self) -> Option<RunId> {
        let mut guard = self.host.inner.runtime.lock().expect("runtime");
        let rt = guard.get_mut(&self.thread)?;
        let index = rt
            .stop_requests
            .iter()
            .position(|request| request.token == self.token)?;
        rt.stop_requests.remove(index).stopped_run
    }
}

impl Drop for StopRequestGuard {
    fn drop(&mut self) {
        let _ = self.withdraw();
    }
}

/// The answer of a stop's own actor message, shared by its requester, who waits for it, and its
/// stop request, which start registration takes only while the message is unanswered.
enum ReplySlot<T> {
    Waiting(oneshot::Receiver<Result<T, actor::Refusal>>),
    /// Seen by [StopAnswer::answered] before the requester took it (None: dropped unanswered).
    Answered(Option<Result<T, actor::Refusal>>),
    Taken,
}

impl<T: Send + 'static> ReplySlot<T> {
    fn channel() -> (actor::Reply<T>, Arc<Mutex<Self>>) {
        let (reply, answer) = oneshot::channel();
        (reply, Arc::new(Mutex::new(Self::Waiting(answer))))
    }

    /// The answer, or None when the actor dropped the message unanswered.
    async fn wait(slot: &Mutex<Self>) -> Option<Result<T, actor::Refusal>> {
        std::future::poll_fn(|cx| {
            let mut slot = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            match &mut *slot {
                Self::Waiting(answer) => match std::pin::Pin::new(answer).poll(cx) {
                    std::task::Poll::Ready(answer) => {
                        *slot = Self::Taken;
                        std::task::Poll::Ready(answer.ok())
                    }
                    std::task::Poll::Pending => std::task::Poll::Pending,
                },
                Self::Answered(answer) => {
                    let answer = answer.take();
                    *slot = Self::Taken;
                    std::task::Poll::Ready(answer)
                }
                Self::Taken => std::task::Poll::Ready(None),
            }
        })
        .await
    }
}

impl<T: Send + 'static> StopAnswer for Mutex<ReplySlot<T>> {
    fn answered(&self) -> bool {
        let mut slot = self.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match &mut *slot {
            ReplySlot::Waiting(answer) => match answer.try_recv() {
                Ok(value) => {
                    *slot = ReplySlot::Answered(Some(value));
                    true
                }
                Err(oneshot::error::TryRecvError::Empty) => false,
                Err(oneshot::error::TryRecvError::Closed) => {
                    *slot = ReplySlot::Answered(None);
                    true
                }
            },
            ReplySlot::Answered(_) | ReplySlot::Taken => true,
        }
    }
}
