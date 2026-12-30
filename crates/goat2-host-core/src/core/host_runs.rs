//! Run runtime, start holds and gates, sign-in links, child waiters and waits: [Host] methods
//! decomposed into focused submodules (`stop_guard`, `start_gate`, `child_waits`).

use super::*;

mod child_waits;
mod start_gate;
mod stop_guard;

fn thread_not_found(id: &ThreadId) -> actor::Refusal {
    actor::Refusal::new(
        crate::api::Reason::ThreadNotFound,
        format!("thread {id} not found"),
    )
}

/// Records the first stop cause on a pending start, marks it stopped, and wakes any waiters.
fn mark_pending_stopped(pending: &mut PendingStart, cause: StartStopCause) {
    pending
        .stop_cause
        .lock()
        .expect("start stop cause")
        .get_or_insert(cause);
    pending
        .stopped_by_person
        .store(true, std::sync::atomic::Ordering::SeqCst);
    pending.stop_notify.notify_waiters();
}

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
                    let phase = match stop_guard::take_stop_requests(rt, run) {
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
                mark_pending_stopped(pending, cause);
                if matches!(pending.phase, StartDispatchPhase::Preparing) {
                    pending.phase = StartDispatchPhase::CancelledBeforeStart;
                }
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
            return Err(thread_not_found(id));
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
                return Err(thread_not_found(id));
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
}
