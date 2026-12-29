//! Out-of-band stop/cancel admission, start-interrupt fencing, session retirement, and reply slots.

use super::super::*;
use super::{mark_pending_stopped, thread_not_found};

impl Host {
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
        self.ask_guarded_stop(
            id,
            cause,
            follow_up,
            |reply| Msg::CancelTask {
                reason,
                stopped_by,
                hold,
                reply,
            },
            |run_id| actor::CancelTaskOutcome {
                cancelled: true,
                status: "cancelled",
                stopped_run_id: Some(run_id),
            },
        )
        .await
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
        self.ask_guarded_stop(
            id,
            cause,
            follow_up,
            |reply| Msg::StopForCapabilityChange(reason, reply),
            |_| (),
        )
        .await
    }

    async fn ask_guarded_stop<T: Send + 'static>(
        &self,
        id: &ThreadId,
        cause: StartStopCause,
        follow_up: Msg,
        make_msg: impl FnOnce(actor::Reply<T>) -> Msg,
        on_in_flight: impl FnOnce(RunId) -> T,
    ) -> Result<T, actor::Refusal> {
        let (reply, slot) = ReplySlot::channel();
        let request = match self.admit_stop(id, cause, None, follow_up, slot.clone()) {
            StopAdmission::Done(stopped) => return stopped.map(on_in_flight),
            StopAdmission::Ask(request) => request,
        };
        self.stop_request_armed(id).await;
        let answer = self.ask_through(id, &slot, make_msg(reply)).await;
        match request.and_then(StopRequestGuard::finish) {
            Some(run_id) => Ok(on_in_flight(run_id)),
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
                    mark_pending_stopped(pending, cause);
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
                    return StopAdmission::Done(Err(thread_not_found(id)));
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
    /// dispatching until it was delivered or abandoned ([Host::start_interrupts_state]).
    pub(super) fn spawn_start_interrupt(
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
            return Err(thread_not_found(id));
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
pub(super) fn take_stop_requests(rt: &mut Runtime, run: &RunId) -> Option<StartStopCause> {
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
