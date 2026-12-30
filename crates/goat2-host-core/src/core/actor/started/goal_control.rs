//! Actor methods: Goal control (`on_goal_control`, `finish_goal_control`, and pending cleanup).

use super::*;
use goat2_contracts::{GoalControlAction, GoalControlResult};
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

impl Actor {
    pub(in crate::core::actor) fn fail_pending_goal_control(
        &mut self,
        reason: Reason,
        message: impl Into<String>,
    ) {
        if let Some(pending) = self.pending_goal_control.take() {
            let _ = pending.reply.send(Err(Refusal::new(reason, message)));
        }
    }

    fn finish_goal_control_reply(
        &mut self,
        start_next: bool,
        permit: Option<RunPermit>,
        reply: Reply<GoalControlResult>,
        response: Result<GoalControlResult, Refusal>,
    ) {
        if permit.is_some() {
            self.phase = Phase::Idle;
            self.workspace_hold = None;
        }
        drop(permit);
        let _ = reply.send(response);
        if start_next {
            self.maybe_start();
        }
    }

    pub(in crate::core::actor) async fn run_or_finish_goal(
        &mut self,
        permit: RunPermit,
        engine_ref: Option<goat2_contracts::EngineRef>,
    ) {
        if let Some(pending) = self.pending_goal_control.take() {
            self.finish_goal_control(pending.action, Some(permit), engine_ref, pending.reply)
                .await;
        } else {
            Box::pin(self.begin_run(permit, engine_ref)).await;
        }
    }

    #[inline(never)]
    pub(in crate::core::actor) fn on_goal_control(
        &mut self,
        action: GoalControlAction,
        reply: Reply<GoalControlResult>,
    ) -> Option<BoxFuture<'_, ()>> {
        let refuse = |reply: Reply<GoalControlResult>, code, msg: &str| {
            let _ = reply.send(Err(Refusal::new(code, msg)));
            None
        };
        if self.is_fenced() {
            let _ = reply.send(Err(fenced_refusal()));
            return None;
        }
        let Some(card) = self.card() else {
            return refuse(
                reply,
                Reason::ThreadNotFound,
                &format!("thread {} not found", self.id),
            );
        };
        if let Some((code, msg)) = if card.archived_at.is_some() {
            Some((
                Reason::NotAllowed,
                "cannot control the goal of an archived thread",
            ))
        } else if self.pending_goal_control.is_some() {
            Some((
                Reason::ThreadRunning,
                "a goal control request is already in flight",
            ))
        } else {
            None
        } {
            return refuse(reply, code, msg);
        }
        let has_live_session = self
            .session
            .as_ref()
            .is_some_and(|s| !s.session.is_exited());
        // Pause and Clear on an already-live session run immediately, including while a turn runs.
        if has_live_session && !matches!(action, GoalControlAction::Resume) {
            return Some(self.finish_goal_control(action, None, None, reply));
        }
        if !matches!(self.phase, Phase::Idle) {
            return refuse(
                reply,
                Reason::ThreadRunning,
                "a turn is already running in this thread",
            );
        }
        if !has_live_session && card.engine_ref.is_none() {
            return refuse(
                reply,
                Reason::NotAvailable,
                "this thread has no active provider session yet",
            );
        }
        self.pending_goal_control = Some(PendingGoalControl { action, reply });
        self.phase = Phase::WaitingPermit;
        self.permit_generation = self.permit_generation.wrapping_add(1);
        let mut rx = self
            .host
            .inner
            .sched
            .acquire_for(Priority::Human, self.id.clone());
        let tx = self.tx.clone();
        if let Ok(permit) = rx.try_recv() {
            self.start_admitted = true;
            if let Some(wait) = self.permit_wait.take() {
                wait.abort();
                self.host.inner.sched.withdraw(&self.id);
            }
            // Route through the mailbox like `maybe_start` so `on_goal_control` never nests
            // `on_permit`'s debug future on the `Actor::handle` stack.
            let _ = tx.send(Msg::Permit(permit));
            return None;
        }
        self.start_admitted = false;
        let task = tokio::spawn(async move {
            if let Ok(permit) = rx.await {
                let _ = tx.send(Msg::Permit(permit));
            }
        });
        if let Some(prev) = self.permit_wait.replace(task.abort_handle()) {
            prev.abort();
        }
        None
    }

    #[inline(never)]
    pub(in crate::core::actor) fn finish_goal_control(
        &mut self,
        action: GoalControlAction,
        permit: Option<RunPermit>,
        engine_ref: Option<goat2_contracts::EngineRef>,
        reply: Reply<GoalControlResult>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // Archived while its engine started: a goal goes on only in an open thread (#7240).
            let archived = action == GoalControlAction::Resume && self.archived();
            let session = self.session.as_ref().filter(|_| !archived);
            let Some((session, driver, pgen)) =
                session.map(|s| (s.session.clone(), s.driver.clone(), s.pgen))
            else {
                let err = match archived {
                    true => Refusal::new(Reason::NotAllowed, "the thread is archived"),
                    false => Refusal::new(
                        Reason::NotAvailable,
                        "no provider session is running for this thread",
                    ),
                };
                self.finish_goal_control_reply(permit.is_some(), permit, reply, Err(err));
                return;
            };
            let Some(card) = self.card() else {
                let msg = format!("thread {} not found", self.id);
                self.finish_goal_control_reply(
                    false,
                    permit,
                    reply,
                    Err(Refusal::new(Reason::ThreadNotFound, msg)),
                );
                return;
            };
            let is_resume = matches!(action, GoalControlAction::Resume);
            if is_resume
                && let Some(refusal) = self
                    .host
                    .thread_transfer_refusal(&self.id, &card.engine.model_selection)
                    .or_else(|| {
                        // The goal goes on in the live session, which has the old sign-in.
                        self.transfer_account_changed().then_some(
                            crate::core::google_ai_transfer::TransferRefusal::Unavailable,
                        )
                    })
            {
                self.finish_goal_control_reply(
                    permit.is_some(),
                    permit,
                    reply,
                    Err(Refusal::new(Reason::NotAllowed, refusal.message())),
                );
                return;
            }
            if is_resume {
                self.record_transfer_receiver(&card.engine.model_selection);
            }
            let run_id = is_resume.then(|| RunId::new(new_id("run")));
            if let (Some(run_id), Some(permit)) = (run_id.as_ref(), permit.as_ref()) {
                let slot = permit.slot();
                self.host.runtime_update(&self.id, |rt| {
                    // A resumed goal carries no message.
                    rt.run_has_person = false;
                    rt.run_mode = Some((run_id.clone(), card.engine.runtime_mode.clone()));
                });
                if session.reports_turn_started() {
                    self.host.open_start_gate(
                        &self.id,
                        run_id,
                        pgen,
                        slot,
                        crate::screen::ScreenBindingHints::default(),
                    );
                } else {
                    self.host.runtime_update(&self.id, |rt| {
                        if rt.active_run.as_ref() != Some(run_id) {
                            rt.report = None;
                            rt.notified.clear();
                            rt.last_answer.clear();
                        }
                        rt.busy = true;
                        rt.active_run = Some(run_id.clone());
                        rt.stopping = false;
                        rt.start_hold = None;
                        rt.start_hold_pending_run = None;
                        rt.pending_start = None;
                        rt.run_stop = None;
                        rt.screen_turn_id = None;
                        rt.screen_binding_hints = crate::screen::ScreenBindingHints::default();
                        rt.run_slot = Some(slot);
                        rt.session_alive = true;
                        rt.process_generation = pgen;
                    });
                }
            }
            let settings = self.settings_of(&card, run_id.clone());
            let ready = match is_resume {
                true => self.set_changed_modes(&settings).await,
                false => Ok(()),
            };
            let result = match ready {
                Ok(()) => session.goal_control(action, run_id.clone()).await,
                Err(refused) => Err(refused),
            };
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(err) => {
                    if let Some(run_id) = run_id.as_ref() {
                        self.host.refuse_start_gate(&self.id, run_id);
                    }
                    let reason = match &err {
                        goat2_engine_api::EngineError::Unsupported(_) => Reason::NotAvailable,
                        goat2_engine_api::EngineError::NotAllowed(_) => Reason::NotAllowed,
                        _ => Reason::Internal,
                    };
                    self.finish_goal_control_reply(
                        permit.is_some(),
                        permit,
                        reply,
                        Err(Refusal::new(reason, err.to_string())),
                    );
                    return;
                }
            };
            let mut events = Vec::new();
            if card.goal != outcome.goal {
                events.push(LogEvent::GoalUpdated(goat2_contracts::GoalUpdated {
                    goal: outcome.goal.clone(),
                }));
            }
            match (outcome.resumed_turn_id, run_id, permit) {
                (Some(turn_id), Some(run_id), Some(permit)) => {
                    permit.turn_accepted();
                    events.push(LogEvent::RunStarted(RunStarted {
                        run_id: run_id.clone(),
                        input_ids: Vec::new(),
                        generation: self.host.inner.opts.host_generation,
                        engine_ref,
                    }));
                    events.push(LogEvent::RunAccepted(RunAccepted {
                        run_id: run_id.clone(),
                        engine_turn_ref: Some(EngineTurnRef {
                            driver,
                            id: turn_id.clone(),
                        }),
                        actual_execution: self.actual_execution(&settings, None),
                    }));
                    let recorded = self.append(events).is_some();
                    session.goal_recorded(outcome.goal.clone(), recorded);
                    if recorded {
                        self.forget_settled_turn();
                        self.turn_runs.push_back((turn_id.clone(), run_id.clone()));
                        let wait = self.new_wait(&run_id);
                        self.phase = Phase::Running(Box::new(ActiveRun {
                            started_ms: goat2_engine_api::now_ms(),
                            persistent: false,
                            pause_requested: false,
                            wait,
                            run_id,
                            turn_id,
                            permit,
                            settings: Box::new(settings),
                            engine_requests: Vec::new(),
                            signins: Vec::new(),
                            usage: None,
                            steered: Vec::new(),
                            stopping: false,
                            no_cascade: false,
                            cascade_hold: false,
                            interrupted_by: None,
                            steers: Box::default(),
                            digest_capture: Box::default(),
                            usage_limited: false,
                            retry_recovery: Box::default(),
                            held_reply: None,
                            aside_turn: None,
                        }));
                    } else {
                        self.host.refuse_start_gate(&self.id, &run_id);
                        self.phase = Phase::Idle;
                        self.workspace_hold = None;
                    }
                    let _ = reply.send(Ok(GoalControlResult {
                        goal: outcome.goal,
                        cleared: outcome.cleared,
                    }));
                }
                (_, run_id, permit) => {
                    if let Some(run_id) = run_id.as_ref() {
                        self.host.refuse_start_gate(&self.id, run_id);
                    }
                    let recorded = events.is_empty() || self.append(events).is_some();
                    session.goal_recorded(outcome.goal.clone(), recorded);
                    self.finish_goal_control_reply(
                        permit.is_some(),
                        permit,
                        reply,
                        Ok(GoalControlResult {
                            goal: outcome.goal,
                            cleared: outcome.cleared,
                        }),
                    );
                }
            }
        })
    }
}
