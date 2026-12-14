//! Actor methods: Interrupt, stop and task cancel.

use super::*;

impl Actor {
    /// Marks the run stopping and cancels its screen cell under the thread fence. Refused (nothing
    /// done) when the fence wait outlasted the brain deadline of the fenced message this runs in
    /// (the Pool's main bot, GOAT2_POOL=1): the operation that called it does nothing more and
    /// answers the refusal. Outside a fenced message it always stops.
    pub(super) async fn stop_screen(&self) -> Result<(), Refusal> {
        let fence = self.host.fence_lock(&self.id);
        let _guard = fence.lock_owned().await;
        if let Some(refused) = brain_refusal() {
            return Err(refused);
        }
        self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        self.host.inner.screen.supervisor().cancel(self.id.as_str());
        Ok(())
    }

    /// [Host::interrupt_thread] in the actor, one message, so the fence and the interrupt are
    /// atomic against a new run starting. Only a running run (one with a run id) can match.
    #[inline(never)]
    pub(super) fn interrupt(
        &mut self,
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        cascade: bool,
    ) -> BoxFuture<'_, Result<crate::api::InterruptOutcome, Refusal>> {
        Box::pin(self.interrupt_inner(run_id, hold, reason, stopped_by, cascade))
    }

    pub(super) async fn interrupt_inner(
        &mut self,
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        cascade: bool,
    ) -> Result<crate::api::InterruptOutcome, Refusal> {
        use crate::api::{InterruptOutcome, InterruptStatus};
        let active = match &self.phase {
            Phase::Running(run) => Some(run.run_id.clone()),
            _ => None,
        };
        let matches = match (&run_id, &active) {
            (Some(wanted), Some(active)) => wanted == active,
            (None, Some(_)) => true,
            _ => false,
        };
        if !matches {
            return Ok(InterruptOutcome {
                status: if run_id.is_some() {
                    InterruptStatus::AlreadyFinished
                } else {
                    InterruptStatus::NothingToInterrupt
                },
                // Not held, not stopped: the caller sees the replacement run, if any.
                run_id: active,
                stop_cascade: false,
                children_stopped: Vec::new(),
            });
        }
        self.stop_screen().await?;
        Ok(self
            .interrupt_after_screen(hold, reason, stopped_by, cascade)
            .await)
    }

    /// The runtime mode of the turn running now, if any.
    pub(super) fn turn_runtime_mode(&self) -> Option<&goat2_contracts::RuntimeMode> {
        match &self.phase {
            Phase::Running(run) => Some(&run.settings.runtime_mode),
            _ => None,
        }
    }

    pub(super) fn check_runtime_mode_ceiling(
        &self,
        ceiling: &goat2_contracts::RuntimeMode,
    ) -> Result<(), Refusal> {
        match self.host.inner.store.card(&self.id) {
            None => Err(Refusal::new(Reason::ThreadNotFound, "thread not found")),
            Some(card) if crate::bot::routing::exceeds(ceiling, &card.engine.runtime_mode) => {
                Err(Refusal::new(
                    Reason::RuntimeModeEscalationDenied,
                    format!(
                        "Thread {} runs in {} mode, above caller ceiling {}.",
                        self.id,
                        card.engine.runtime_mode.as_str(),
                        ceiling.as_str()
                    ),
                ))
            }
            Some(_) => Ok(()),
        }
    }

    /// Like [`Self::interrupt`], enforcing `ceiling` before and after awaiting the screen fence
    /// so neither a concurrent `Command::ChangeThread` (serialized through `Msg::ChangeThread`)
    /// nor a direct store append across the await can slip an interrupt past a runtime-mode raise.
    #[inline(never)]
    pub(super) fn interrupt_with_ceiling(
        &mut self,
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> BoxFuture<'_, Result<crate::api::InterruptOutcome, Refusal>> {
        Box::pin(self.interrupt_with_ceiling_inner(run_id, hold, reason, stopped_by, ceiling))
    }

    pub(super) async fn interrupt_with_ceiling_inner(
        &mut self,
        run_id: Option<RunId>,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> Result<crate::api::InterruptOutcome, Refusal> {
        use crate::api::{InterruptOutcome, InterruptStatus};
        self.check_runtime_mode_ceiling(&ceiling)?;
        let active = match &self.phase {
            Phase::Running(run) => Some(run.run_id.clone()),
            _ => None,
        };
        let matches = match (&run_id, &active) {
            (Some(wanted), Some(active)) => wanted == active,
            (None, Some(_)) => true,
            _ => false,
        };
        if !matches {
            return Ok(InterruptOutcome {
                status: if run_id.is_some() {
                    InterruptStatus::AlreadyFinished
                } else {
                    InterruptStatus::NothingToInterrupt
                },
                run_id: active,
                stop_cascade: false,
                children_stopped: Vec::new(),
            });
        }
        {
            let fence = self.host.fence_lock(&self.id);
            let _guard = fence.lock_owned().await;
            self.check_runtime_mode_ceiling(&ceiling)?;
            // After the fence wait: the Pool brain permit of this interrupt still holds.
            if let Some(refused) = brain_refusal() {
                return Err(refused);
            }
            self.host.runtime_update(&self.id, |rt| rt.stopping = true);
            self.host.inner.screen.supervisor().cancel(self.id.as_str());
        }
        Ok(self
            .interrupt_after_screen(hold, reason, stopped_by, false)
            .await)
    }

    pub(super) async fn interrupt_after_screen(
        &mut self,
        hold: bool,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        cascade: bool,
    ) -> crate::api::InterruptOutcome {
        use crate::api::{InterruptOutcome, InterruptStatus};
        if hold {
            self.set_held(true);
        }
        let Phase::Running(run) = &mut self.phase else {
            unreachable!("matched a running run");
        };
        run.no_cascade = !cascade;
        if cascade {
            run.cascade_hold = hold;
        }
        // An ordinary interrupt must never mint a confirmed pause.
        let stopped_by =
            stopped_by.filter(|by| *by != goat2_contracts::StoppedBy::PersistencePause);
        let user_stopped = stopped_by == Some(goat2_contracts::StoppedBy::Person);
        // The first interrupt's reason and stopper win.
        if run.interrupted_by.is_none() {
            run.interrupted_by = Some(Box::new(InterruptedBy {
                reason: reason.clone(),
                stopped_by,
            }));
        }
        let (run_id, turn_id) = (run.run_id.clone(), run.turn_id.clone());
        if run
            .interrupted_by
            .as_ref()
            .is_some_and(|i| i.stopped_by == Some(goat2_contracts::StoppedBy::Person))
        {
            crate::bot::guards::child_reports_answered_by_thread(&self.host, &self.id);
        }
        let children_stopped = if cascade {
            self.stop_wait_children_with_hold(&run_id, hold)
        } else {
            Vec::new()
        };
        let Phase::Running(run) = &mut self.phase else {
            unreachable!("matched a running run");
        };
        // A run a Stop or an earlier interrupt already reached is not interrupted again: a
        // second engine interrupt that fails would stop the whole session.
        let already = std::mem::replace(&mut run.stopping, true);
        self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        if !already && turn_id.is_empty() {
            self.finish_run(RunOutcome::Interrupted, reason).await;
        } else if !already {
            self.host.set_run_stop(&self.id, &run_id, false);
            self.interrupt_or_fence(&turn_id).await;
        }
        if user_stopped {
            self.auto_pause_goal_on_user_stop().await;
        }
        InterruptOutcome {
            status: InterruptStatus::Interrupted,
            run_id: Some(run_id),
            stop_cascade: cascade,
            children_stopped,
        }
    }

    #[inline(never)]
    pub(super) fn stop(&mut self, hold: bool) -> BoxFuture<'_, Result<Option<RunId>, Refusal>> {
        self.stop_inner(hold, hold, false)
    }

    #[inline(never)]
    pub(super) fn stop_inner(
        &mut self,
        hold: bool,
        mark_person: bool,
        cascade_hold: bool,
    ) -> BoxFuture<'_, Result<Option<RunId>, Refusal>> {
        self.stop_inner_fenced(hold, mark_person, cascade_hold, None)
    }

    /// Automatically pause an active thread goal on a person's stop (`USER_STOP`).
    /// For running turns, runs only after `interrupt_or_fence` so engine shutdown is never delayed;
    /// for idle/non-running live sessions, notifies the engine with a bounded timeout before
    /// durably recording `GoalStatus::Paused` in the log.
    pub(super) async fn auto_pause_goal_on_user_stop(&mut self) {
        if self.is_fenced() {
            return;
        }
        let initial_paused = self.host.inner.store.card(&self.id).and_then(|c| {
            goat2_host_ports::core::goal_control::goal_paused_on_user_stop(c.goal.as_ref())
        });
        if initial_paused.is_none() {
            return;
        }
        if let Some(session) = self
            .session
            .as_ref()
            .filter(|s| !s.session.is_exited())
            .map(|s| s.session.clone())
        {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                session.goal_control(goat2_contracts::GoalControlAction::Pause, None),
            )
            .await;
        }
        if self.is_fenced() {
            return;
        }
        let Some(paused) = self.host.inner.store.card(&self.id).and_then(|c| {
            goat2_host_ports::core::goal_control::goal_paused_on_user_stop(c.goal.as_ref())
        }) else {
            return;
        };
        let recorded = self
            .append(vec![LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                goal: Some(paused.clone()),
            })])
            .is_some();
        if let Some(session) = self.session.as_ref() {
            session.session.goal_recorded(Some(paused), recorded);
        }
    }

    #[inline(never)]
    pub(super) fn stop_inner_fenced<'a>(
        &'a mut self,
        hold: bool,
        mark_person: bool,
        cascade_hold: bool,
        expected_run: Option<&'a RunId>,
    ) -> BoxFuture<'a, Result<Option<RunId>, Refusal>> {
        Box::pin(self.stop_inner_fenced_body(hold, mark_person, cascade_hold, expected_run))
    }

    pub(super) async fn stop_inner_fenced_body(
        &mut self,
        hold: bool,
        mark_person: bool,
        cascade_hold: bool,
        expected_run: Option<&RunId>,
    ) -> Result<Option<RunId>, Refusal> {
        if matches!(self.phase, Phase::Running(_)) {
            self.stop_screen().await?;
        }
        let active = match &self.phase {
            Phase::Running(run) => Some(&run.run_id),
            _ => None,
        };
        if !stop_fence_matches(expected_run, active) {
            return Ok(None);
        }
        if mark_person {
            crate::bot::guards::child_reports_answered_by_thread(&self.host, &self.id);
            let active = active.cloned();
            self.stop_person_cards(active.as_ref());
        }
        // A queued start not begun yet does not happen: its input stays queued.
        self.start_only = None;
        if hold {
            self.set_held(true);
        }
        // Whether an earlier stop (a parent's thread.stop, the cascade to wait children, an
        // interrupt) already reached this run: the person's Stop then marks nothing.
        let already_stopping = match &mut self.phase {
            Phase::Running(run) => std::mem::replace(&mut run.stopping, true),
            _ => false,
        };
        if matches!(&self.phase, Phase::Running(_)) {
            self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        }
        Ok(match &mut self.phase {
            // Preparing a workspace is work that has not started yet either (v1 ChildNeedsStop
            // counts preparing): hold, so the input waits, and stop the preparation. A checkout
            // being made finishes and is recorded and unlocked first; a running setup script is
            // killed. The attempt then settles failed with Retry (or ready, if it already was).
            Phase::Idle if self.preparing => {
                self.set_held(true);
                self.cancel_preparation();
                None
            }
            Phase::Idle => None,
            // Not running yet: do not start (v1 ChildNeedsStop.ts:10 counts queued, preparing and
            // starting work). Inputs stay queued under a hold; a late permit or process start is
            // ignored (phase/pgen fence).
            Phase::WaitingPermit | Phase::Starting(_) => {
                if hold {
                    self.set_held(true);
                }
                // Withdraw a pending slot request: the thread no longer reads as waiting.
                if let Some(wait) = self.permit_wait.take() {
                    wait.abort();
                }
                if let Some(wait) = self.plan_probe_wait.take() {
                    wait.abort();
                }
                self.host.inner.sched.withdraw(&self.id);
                if matches!(self.phase, Phase::Starting(_)) {
                    self.pgen += 1;
                    self.host.revoke_tokens(&self.id);
                }
                self.host.clear_start_hold_pending(&self.id, None);
                self.phase = Phase::Idle;
                self.workspace_hold = None;
                self.fail_pending_goal_control(Reason::NotAllowed, "stopped");
                // The start does not happen: its inputs stay queued under the hold.
                self.withdraw_starts();
                None
            }
            Phase::Running(run) => {
                // `hold` is the person's Stop button (stop_thread); a parent's thread.stop and
                // the cascade to wait children stop without it and are not marked. The first
                // stopper wins: a Stop pressed while an earlier, unmarked stop is still ending
                // the turn does not mark it, nor does it replace an interrupt's InterruptedBy.
                // An explicit Stop cancels a pending pause. The original interrupt
                // is already in flight, so do not send another one or change Done.
                let replaces_pause = mark_person && std::mem::take(&mut run.pause_requested);
                if replaces_pause
                    || (mark_person && !already_stopping && run.interrupted_by.is_none())
                {
                    run.interrupted_by = Some(Box::new(InterruptedBy {
                        reason: None,
                        stopped_by: Some(goat2_contracts::StoppedBy::Person),
                    }));
                }
                if cascade_hold {
                    run.cascade_hold = true;
                }
                let (run_id, turn_id) = (run.run_id.clone(), run.turn_id.clone());
                if mark_person && !already_stopping {
                    crate::bot::guards::child_reports_stopped(&self.host, &run_id);
                }
                self.stop_wait_children_with_hold(&run_id, cascade_hold);
                // A fenced watchdog Stop acknowledges the already-stopping run without sending
                // a second interrupt, which could fail and tear down the engine session.
                if replaces_pause || (already_stopping && expected_run.is_some()) {
                    return Ok(Some(run_id));
                }
                if turn_id.is_empty() {
                    self.finish_run(RunOutcome::Interrupted, Some("stopped".to_owned()))
                        .await;
                } else {
                    self.host.set_run_stop(&self.id, &run_id, false);
                    self.interrupt_or_fence(&turn_id).await;
                }
                Some(run_id)
            }
        })
    }

    #[inline(never)]
    pub(super) fn cancel_task(
        &mut self,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        hold: bool,
    ) -> BoxFuture<'_, Result<CancelTaskOutcome, Refusal>> {
        Box::pin(self.cancel_task_inner(reason, stopped_by, hold))
    }

    pub(super) async fn cancel_task_inner(
        &mut self,
        reason: Option<String>,
        stopped_by: Option<goat2_contracts::StoppedBy>,
        hold: bool,
    ) -> Result<CancelTaskOutcome, Refusal> {
        if matches!(self.phase, Phase::Running(_)) {
            self.stop_screen().await?;
        }
        self.start_only = None;
        let already_stopping = match &mut self.phase {
            Phase::Running(run) => std::mem::replace(&mut run.stopping, true),
            _ => false,
        };
        if matches!(&self.phase, Phase::Running(_)) {
            self.host.runtime_update(&self.id, |rt| rt.stopping = true);
        }
        Ok(match &mut self.phase {
            Phase::Idle if self.preparing => {
                self.set_held(true);
                self.cancel_preparation();
                CancelTaskOutcome {
                    cancelled: true,
                    status: "cancelled_before_start",
                    stopped_run_id: None,
                }
            }
            Phase::WaitingPermit | Phase::Starting(_) => {
                self.set_held(true);
                if let Some(wait) = self.permit_wait.take() {
                    wait.abort();
                }
                if let Some(wait) = self.plan_probe_wait.take() {
                    wait.abort();
                }
                self.host.inner.sched.withdraw(&self.id);
                if matches!(self.phase, Phase::Starting(_)) {
                    self.pgen += 1;
                    self.host.revoke_tokens(&self.id);
                }
                self.host.clear_start_hold_pending(&self.id, None);
                self.phase = Phase::Idle;
                self.workspace_hold = None;
                self.fail_pending_goal_control(Reason::NotAllowed, "cancelled");
                self.withdraw_starts();
                CancelTaskOutcome {
                    cancelled: true,
                    status: "cancelled_before_start",
                    stopped_run_id: None,
                }
            }
            Phase::Idle => {
                let has_unheld_queued = !self.held
                    && self
                        .host
                        .inner
                        .store
                        .fold(&self.id)
                        .is_some_and(|f| !pending_in(&f).is_empty());
                if has_unheld_queued {
                    self.set_held(true);
                    CancelTaskOutcome {
                        cancelled: true,
                        status: "cancelled_queued",
                        stopped_run_id: None,
                    }
                } else {
                    CancelTaskOutcome {
                        cancelled: false,
                        status: "not_running",
                        stopped_run_id: None,
                    }
                }
            }
            Phase::Running(run) => {
                if !already_stopping && run.interrupted_by.is_none() && reason.is_some() {
                    run.interrupted_by = Some(Box::new(InterruptedBy {
                        reason: reason.clone(),
                        stopped_by: stopped_by
                            .clone()
                            .filter(|by| *by != goat2_contracts::StoppedBy::PersistencePause),
                    }));
                }
                let (run_id, turn_id) = (run.run_id.clone(), run.turn_id.clone());
                if stopped_by.is_some() || hold {
                    self.set_held(true);
                }
                self.stop_wait_children(&run_id);
                if !already_stopping {
                    if turn_id.is_empty() {
                        self.finish_run(
                            RunOutcome::Interrupted,
                            reason.or_else(|| Some("cancelled".to_owned())),
                        )
                        .await;
                    } else {
                        self.host.set_run_stop(&self.id, &run_id, false);
                        self.interrupt_or_fence(&turn_id).await;
                    }
                }
                CancelTaskOutcome {
                    cancelled: true,
                    status: "cancelled",
                    stopped_run_id: Some(run_id),
                }
            }
        })
    }
}
