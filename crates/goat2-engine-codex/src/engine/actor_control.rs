//! Interrupts, held and late turns, direct goal control, request answers and inbound routing.

use super::actor_dispatch::sandbox_policy;
use super::*;

impl Actor {
    pub(super) fn persistence_goal_busy(&self) -> bool {
        *self.goal_knowledge.borrow() != GoalKnowledge::Verified
            || self.goal_active
            || self.goal_activating
            || self.goal_pausing > 0
            || self.held_goal.is_some()
            || !self.direct_goals.is_empty()
    }

    pub(super) fn pause_persistence(
        &mut self,
        turn_id: String,
        reply: oneshot::Sender<Result<(), EngineError>>,
    ) {
        let goal_busy = self.persistence_goal_busy();
        let Some(owned) = self.owned.as_mut().filter(|owned| {
            owned.turn_id == turn_id
                && owned.host_turn == turn_id
                && owned.persistent
                && owned.started
                && !owned.interrupting
                && owned.pending_finish.is_none()
                && owned.hold.is_none()
                && !goal_busy
        }) else {
            let _ = reply.send(Err(EngineError::NotAllowed(
                "Only a running persistent turn without an active goal can be paused.".into(),
            )));
            return;
        };
        // Keep processing events while the interrupt is outstanding. Completion
        // may arrive before the acknowledgement, and must retain its real status.
        owned.pause_requested = true;
        owned.interrupting = true;
        let ticket = owned.ticket;
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread_id = self.codex_thread.clone();
        let limit = self.options.guard_list_timeout;
        tokio::spawn(async move {
            let params = TurnInterruptParams {
                thread_id,
                turn_id: turn_id.clone(),
            };
            let accepted = conn
                .request_without_probe(methods::TURN_INTERRUPT, &params, limit)
                .await
                .is_ok_and(|v| v.is_object());
            let _ = internal.send(Internal::PersistenceInterrupt {
                ticket,
                turn_id,
                accepted,
                reply,
            });
        });
    }

    pub(super) fn interrupt(&mut self, turn_id: &str) -> Result<(), EngineError> {
        // A run held for its goal's next turn has no Codex turn running: it ends interrupted now,
        // and the goal is paused so Codex does not continue it (v1 resolveGoalStopTarget,
        // CodexAdapterV2.ts:6365-6435). A continuation turn that starts anyway is an orphan.
        if self
            .owned
            .as_ref()
            .is_some_and(|o| o.hold.is_some() && (o.host_turn == turn_id || o.turn_id == turn_id))
        {
            if self.goal_activating {
                self.goal_activation_stopped = true;
                self.stopped_goal_activations
                    .insert(self.goal_activation_generation);
            }
            if self.goal_active {
                self.spawn_goal_pause(Vec::new());
            }
            self.settle_hold(Some(TurnOutcome::Interrupted));
            return Ok(());
        }
        if let Some(owned) = self.owned.as_mut()
            && (owned.turn_id == turn_id || owned.host_turn == turn_id)
        {
            if self.goal_activating {
                self.goal_activation_stopped = true;
                self.stopped_goal_activations
                    .insert(self.goal_activation_generation);
            }
            owned.pause_requested = false;
            owned.interrupting = true;
            let turn = owned.turn_id.clone();
            self.stopped_turns.insert(turn.clone());
            self.stop_deadline = Some(Instant::now() + self.options.stop_grace);
            // v1 Stop interrupts the turn's descendants too (codexSubagents.ts, #1636).
            let mut targets = vec![(self.codex_thread.clone(), turn.clone())];
            targets.extend(self.subagents.stop(&turn));
            if self.goal_active {
                // The goal is paused first, so Codex does not continue it after the stop; the
                // stop's grace counts from when the interrupt can go out (review r2 P2).
                self.stop_deadline =
                    Some(Instant::now() + GOAL_PAUSE_BOUND + self.options.stop_grace);
                self.spawn_goal_pause(targets);
            } else {
                self.spawn_interrupts(targets);
            }
            return Ok(());
        }
        // A start that waits behind a turn GOAT did not start: the stop interrupts that turn too.
        if let Some(foreign) = self.native_running.clone()
            && self.owned.is_none()
            && matches!(
                self.dispatch.as_ref().map(|d| &d.phase),
                Some(DispatchPhase::Guarding { .. })
            )
        {
            self.stopped_turns.insert(foreign.clone());
            let targets = vec![(self.codex_thread.clone(), foreign)];
            if self.goal_active {
                self.spawn_goal_pause(targets);
            } else {
                self.spawn_interrupts(targets);
            }
        }
        match self.dispatch.as_ref().map(|d| &d.phase) {
            // Nothing was sent yet: the stop cancels the start; there is nothing to kill.
            Some(
                DispatchPhase::Guarding { .. }
                | DispatchPhase::Configuring
                | DispatchPhase::GoalRead { .. },
            ) => {
                self.finish_dispatch(TurnStartResult::Declined {
                    reason: "GOAT stopped this before it was sent to Codex".into(),
                });
            }
            Some(DispatchPhase::GoalMutation { .. }) => {
                self.finish_dispatch(TurnStartResult::Unknown {
                    reason: "Goal change was sent before Stop; its result is unknown".into(),
                });
            }
            // turn/start (or the adopting steer) is out: stop the turn once Codex answers, or end
            // the process if it does not answer within the stop grace (the turn may be running).
            Some(_) => {
                self.interrupt_pending = true;
                self.stop_deadline = Some(Instant::now() + self.options.stop_grace);
            }
            None => {}
        }
        Ok(())
    }

    /// Stops one native subagent, not the turn that started it. False when it is not working.
    pub(super) fn stop_subagent(&mut self, thread: &str) -> bool {
        let Some(stop) = self.subagents.stop_one(thread) else {
            return false;
        };
        self.spawn_interrupts(stop.interrupts);
        if let Some(emit) = stop.ended {
            self.emit_subagent(emit);
        }
        true
    }

    /// What the person answered to a secret question is redacted wherever Codex repeats it.
    fn remember_secret_answers(&mut self, questions: &[String], answers: &Map<String, Value>) {
        self.answered_secrets.remember(questions, answers);
        let secrets = self.answered_secrets.all();
        self.output_redaction = std::mem::take(&mut self.output_redaction)
            .with_extra_secrets(secrets.iter().map(String::as_str));
    }

    /// Stops only the named unowned native turn currently holding a guarded start, without
    /// cancelling the pending `dispatch` (so the held message starts once Codex finishes that
    /// turn, matching GOAT 1 `CodexHeldTurnStop.ts`).
    pub(super) fn stop_held_turn(
        &mut self,
        native_turn_id: &str,
    ) -> Result<goat2_contracts::StopHeldTurnOutcome, EngineError> {
        let holding_named_unowned = self.owned.is_none()
            && matches!(
                self.dispatch.as_ref().map(|d| &d.phase),
                Some(DispatchPhase::Guarding { .. })
            )
            && self.start_hold.as_ref().is_some_and(|hold| {
                hold.reason == goat2_contracts::RunStartHoldReason::UnownedTurn
                    && hold.native_turn_id.as_deref() == Some(native_turn_id)
            })
            && self.native_running.as_deref() == Some(native_turn_id);
        if !holding_named_unowned {
            return Ok(goat2_contracts::StopHeldTurnOutcome::None);
        }
        // Do NOT insert into `self.stopped_turns`: that set turns the guard into
        // `RestartSurvivor` (re-interrupting and declining this run after `stop_grace`).
        // Here we only interrupt the foreign turn while keeping `self.dispatch` alive in
        // `UnownedTurn` hold so the held message starts as soon as Codex ends that turn.
        let targets = vec![(self.codex_thread.clone(), native_turn_id.to_owned())];
        if self.goal_active {
            self.spawn_goal_pause(targets);
        } else {
            self.spawn_interrupts(targets);
        }
        Ok(goat2_contracts::StopHeldTurnOutcome::Stopping)
    }

    /// Direct non-chat 1-click goal control (`thread/goal/set` / `thread/goal/clear` with
    /// `origin: "user"`), matching ChatGPT.app without injecting chat messages, without empty
    /// `turn/start`, and without synthetic assistant turns.
    pub(super) fn direct_goal_control(
        &mut self,
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
        reply: oneshot::Sender<Result<goat2_engine_api::EngineGoalControlResult, EngineError>>,
    ) {
        use goat2_contracts::GoalControlAction;
        self.goal_revision = self.goal_revision.wrapping_add(1);
        match action {
            GoalControlAction::Resume => {
                if self.owned.is_some()
                    || self.dispatch.is_some()
                    || self.thread_active
                    || self.native_running.is_some()
                    || self.resume_busy
                {
                    let _ = reply.send(Err(EngineError::NotAllowed(
                        "Codex is already running a turn; wait for it to finish before resuming the goal."
                            .into(),
                    )));
                    return;
                }
                if self.goal_activating || self.goal_pausing > 0 {
                    let _ = reply.send(Err(EngineError::NotAllowed(
                        "The previous goal change is still settling; try again in a moment.".into(),
                    )));
                    return;
                }
                self.next_direct_goal += 1;
                let id = self.next_direct_goal;
                let host_turn = format!("goal-resume-{}-{id}", self.process_generation);
                // Arm a run-hold slot before sending `thread/goal/set { status: "active" }` so
                // Codex's server-side `continue_if_idle()` -> `start_goal_turn_if_idle()` turn
                // is adopted into this run instead of being killed as an unsolicited orphan.
                self.owned = Some(Owned {
                    model: None,
                    active_settings: None,
                    settings_unknown: false,
                    turn_id: host_turn.clone(),
                    host_turn: host_turn.clone(),
                    hold: Some((TurnOutcome::Done, far_future())),
                    started: false,
                    interrupting: false,
                    persistent: false,
                    pause_requested: false,
                    ordinal: 0,
                    ticket: self.rejected.ticket(),
                    run_id,
                    retry_attempt: None,
                    announced: std::cell::Cell::new(false),
                    positions: HashMap::new(),
                    outputs: HashMap::new(),
                    mcp_progress: Default::default(),
                    completed: HashSet::new(),
                    accepted_steers: HashMap::new(),
                    consumed_client_ids: HashSet::new(),
                    pending_finish: None,
                    answered_turn: None,
                    streamed_text: HashSet::new(),
                    saw_user_message: false,
                    hook_block_reason: None,
                    reported_hooks: HashSet::new(),
                    reviews: Default::default(),
                });
                self.goal_activating = true;
                self.goal_activation_stopped = false;
                self.last_finished_host_turn = None;
                self.goal_activation_generation += 1;
                let generation = self.goal_activation_generation;
                let goal_rev = self.goal_revision;
                self.direct_goals.insert(id, reply);
                let conn = self.conn.clone();
                let internal = self.internal.clone();
                let thread = self.codex_thread.clone();
                tokio::spawn(async move {
                    // P0-01.8: ungated on purpose; goal set carries only the goal's status.
                    let result = conn
                        .request_value(
                            methods::THREAD_GOAL_SET,
                            &json!({ "threadId": thread, "origin": "user", "status": "active" }),
                        )
                        .await;
                    let _ = internal.send(Internal::DirectGoalControlAnswered {
                        id,
                        generation,
                        goal_rev,
                        action,
                        host_turn: Some(host_turn),
                        result,
                    });
                });
            }
            GoalControlAction::Pause | GoalControlAction::Clear => {
                if self.goal_activating {
                    self.goal_activation_stopped = true;
                    self.stopped_goal_activations
                        .insert(self.goal_activation_generation);
                }
                self.next_direct_goal += 1;
                let id = self.next_direct_goal;
                self.direct_goals.insert(id, reply);
                let conn = self.conn.clone();
                let internal = self.internal.clone();
                let thread = self.codex_thread.clone();
                tokio::spawn(async move {
                    // P0-01.8: ungated on purpose; goal set/clear carry no GOAT context.
                    let (method, params) = match action {
                        GoalControlAction::Pause => (
                            methods::THREAD_GOAL_SET,
                            json!({ "threadId": thread, "origin": "user", "status": "paused" }),
                        ),
                        GoalControlAction::Clear => (
                            methods::THREAD_GOAL_CLEAR,
                            json!({ "threadId": thread, "origin": "user" }),
                        ),
                        GoalControlAction::Resume => unreachable!(),
                    };
                    let result = conn.request_value(method, &params).await;
                    let _ = internal.send(Internal::DirectGoalControlAnswered {
                        id,
                        generation: 0,
                        goal_rev: 0,
                        action,
                        host_turn: None,
                        result,
                    });
                });
            }
        }
    }

    pub(super) fn spawn_interrupt(&self, turn_id: &str) {
        self.spawn_interrupts(vec![(self.codex_thread.clone(), turn_id.to_string())]);
    }

    pub(super) fn spawn_interrupt_on(&self, thread_id: &str, turn_id: &str) {
        self.spawn_interrupts(vec![(thread_id.to_string(), turn_id.to_string())]);
    }

    /// turn/interrupt for each (thread, turn), written in this order (a request is written when
    /// first polled, so polling them together keeps the order without waiting for answers).
    pub(super) fn spawn_interrupts(&self, targets: Vec<(String, String)>) {
        self.spawn_ordered(None, targets);
    }

    /// thread/goal/set paused, then, once it answered, turn/interrupt for each target (v1 pauses
    /// the goal before it stops a goal turn, CodexAdapterV2.ts:4068-4095, 6401-6412). The pause is
    /// bounded at 10 s (v1 CodexAdapterV2.ts:5604-5610); until it answers, a turn Codex starts
    /// counts as continuing the goal.
    pub(super) fn spawn_goal_pause(&mut self, targets: Vec<(String, String)>) {
        self.goal_revision = self.goal_revision.wrapping_add(1);
        self.goal_pausing += 1;
        self.spawn_ordered(Some(self.internal.clone()), targets);
    }

    pub(super) fn spawn_ordered(
        &self,
        pause: Option<mpsc::UnboundedSender<Internal>>,
        targets: Vec<(String, String)>,
    ) {
        use std::future::Future;
        use std::pin::Pin;
        use std::task::Poll;
        let conn = self.conn.clone();
        let thread = self.codex_thread.clone();
        tokio::spawn(async move {
            let mut calls: Vec<Pin<Box<dyn Future<Output = ()> + Send>>> = Vec::new();
            if let Some(internal) = pause {
                let conn = conn.clone();
                // The pause is answered (or times out at 500 ms, ChatGPT.app parity) before any
                // interrupt goes out, so Codex never sees a goal turn stopped while its goal
                // still reads active (v1 awaits it, CodexAdapterV2.ts:4080-4090, 5605-5620).
                let params = json!({ "threadId": thread, "origin": "user", "status": "paused" });
                // P0-01.8: ungated on purpose. GOAT's context (frozen <goat_memory>) goes out only as turn/start additionalContext, under the send gate;
                // goal set carries only the goal's status (and the person's objective).
                let call = conn.request_value(methods::THREAD_GOAL_SET, &params);
                let goal = tokio::time::timeout(GOAL_PAUSE_BOUND, call)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|v| v.get("goal").cloned());
                let _ = internal.send(Internal::GoalPaused { goal });
            }
            calls.extend(targets.into_iter().map(|(thread_id, turn_id)| {
                let conn = conn.clone();
                Box::pin(async move {
                    let params = TurnInterruptParams { thread_id, turn_id };
                    let _ = conn.request_value(methods::TURN_INTERRUPT, &params).await;
                }) as Pin<Box<dyn Future<Output = ()> + Send>>
            }));
            std::future::poll_fn(|cx| {
                calls.retain_mut(|call| call.as_mut().poll(cx).is_pending());
                if calls.is_empty() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
        });
    }

    pub(super) fn answer(&mut self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let generation = key
            .strip_prefix("codex:")
            .and_then(|rest| rest.split(':').next())
            .and_then(|g| g.parse::<u64>().ok());
        if generation != Some(self.process_generation) {
            return Err(EngineError::Transport(format!(
                "request {key} belongs to another Codex process"
            )));
        }
        if let Some(answered) = self.answer_hook_notice(key, &answer.outcome) {
            return answered;
        }
        let Some(pending) = self.pending.get(key) else {
            return Err(EngineError::Transport(format!("no open request {key}")));
        };
        let outcome = answer.outcome;
        let mode = self.runtime_mode.clone();
        let body: Result<Value, String> = match &pending.kind {
            PendingKind::Command {
                allow_session,
                available_decisions,
            } => approvals::command_decision_for(
                outcome.clone(),
                *allow_session,
                available_decisions.as_deref(),
            )
            .map(|decision| json!({ "decision": decision.to_value() }))
            .map_err(|e| e.to_string()),
            PendingKind::FileChange => approvals::file_change_decision(outcome.clone())
                .map(|decision| json!({ "decision": decision }))
                .map_err(|e| e.to_string()),
            PendingKind::Permissions { requested } => {
                approvals::permissions_response(outcome.clone(), requested)
                    .map_err(|e| e.to_string())
            }
            PendingKind::UserInput { ids, .. } => match outcome {
                RequestOutcome::Answered => Ok(approvals::user_input_answers(
                    &answer.answers.clone().unwrap_or_default(),
                    ids,
                )),
                RequestOutcome::Cancel => Ok(approvals::user_input_answers(&Map::new(), ids)),
                ref other => Err(format!("a question is answered, not {other:?}")),
            },
            PendingKind::Elicitation { raw } => {
                approvals::elicitation::response(raw, outcome.clone()).map_err(|e| e.to_string())
            }
            PendingKind::ElicitationUrl => {
                Ok(approvals::elicitation::url_response(outcome.clone()))
            }
            PendingKind::ElicitationForm { raw } => Ok(approvals::elicitation::form_response(
                raw,
                outcome.clone(),
                answer.answers.as_ref(),
            )),
        };
        let body = body.map_err(EngineError::Transport)?;
        let allowance_kind = match pending.kind {
            // An "always allow" answered with a rule covers that rule, which Codex keeps itself,
            // and never every later command.
            PendingKind::Command {
                allow_session: true,
                ..
            } if body["decision"] == "acceptForSession" => Some(ProviderRequestKind::Command),
            PendingKind::FileChange => Some(ProviderRequestKind::FileChange),
            _ => None,
        };
        self.conn
            .respond(&pending.rpc_id, body)
            .map_err(|e| EngineError::Transport(e.to_string()))?;
        if let Some(kind) = allowance_kind
            && approvals::records_session_allowance(outcome)
            && pending.allowance_epoch == self.allowance_epoch
        {
            let thread = pending.subagent_thread.clone();
            self.allowance_for(thread.as_deref())
                .kinds_for(mode)
                .insert(kind);
        }
        if let Some(Pending {
            kind: PendingKind::UserInput { secret, .. },
            ..
        }) = self.pending.remove(key)
            && let Some(answers) = &answer.answers
        {
            self.remember_secret_answers(&secret, answers);
        }
        Ok(())
    }

    // ---- inbound ----

    pub(super) async fn on_inbound(&mut self, inbound: Inbound) {
        if let Some(Dispatch {
            phase: DispatchPhase::CompactWaiting { ticket, .. },
            ..
        }) = &self.dispatch
            && let Inbound::Notification(Notification::TurnStarted(n)) = &inbound
            && n.thread_id == self.codex_thread
        {
            let ticket = *ticket;
            let turn = n.turn.id.clone();
            let attempt = self.dispatch.as_ref().unwrap().attempt;
            self.early.push(inbound);
            self.on_turn_start_answer(
                attempt,
                ticket,
                Ok(json!({"turn":{"id":turn,"status":"inProgress"}})),
            )
            .await;
            return;
        }
        // While turn/start (or a steer that adopts a turn) is unanswered, frames for turns not
        // yet claimed wait for the answer. Once one waits, a child thread's end waits behind it:
        // applied first, an archive made the child's own spawn be refused and its row never show.
        let behind = !self.early.is_empty();
        let waits = match self.dispatch.as_ref().map(|d| &d.phase) {
            Some(DispatchPhase::Sending | DispatchPhase::Adopting { .. }) => {
                self.is_unclaimed(&inbound) || (behind && self.is_child_lifecycle(&inbound))
            }
            // Compaction is acknowledged but its turn is not named yet: what waited goes on
            // waiting, so nothing newer may overtake it.
            Some(DispatchPhase::CompactWaiting { .. }) => {
                behind && (self.is_unclaimed(&inbound) || self.is_child_lifecycle(&inbound))
            }
            _ => false,
        };
        if waits {
            self.early.push(inbound);
            return;
        }
        self.handle_inbound(inbound).await;
    }

    /// Another thread (a native subagent's) was archived, unarchived or closed. These frames name no
    /// turn, so [Self::is_unclaimed] never holds them.
    fn is_child_lifecycle(&self, inbound: &Inbound) -> bool {
        matches!(
            inbound,
            Inbound::Notification(
                Notification::ThreadArchived { thread_id }
                    | Notification::ThreadUnarchived { thread_id }
                    | Notification::ThreadClosed { thread_id }
            ) if *thread_id != self.codex_thread
        )
    }

    pub(super) fn is_unclaimed(&self, inbound: &Inbound) -> bool {
        // v1 awaits the registered turn for an elicitation that names none
        // (CodexAdapterV2.ts:5061-5066): hold it until the start answer registers ours.
        if let Inbound::Request {
            request: ServerRequest::Elicitation(p),
            ..
        } = inbound
            && p.turn_id.is_none()
        {
            return self.owned.is_none();
        }
        // Thread-scoped hook completions (turnId: null) that arrive while turn/start is in flight
        // belong to the starting turn and must not be dropped before self.owned is populated (#5531).
        if let Inbound::Notification(Notification::HookCompleted(p)) = inbound
            && p.turn_id.is_none()
        {
            return self.owned.is_none();
        }
        // A warning names no turn either, and follows the review it is about.
        if matches!(
            inbound,
            Inbound::Notification(Notification::GuardianWarning(_))
        ) {
            return self.owned.is_none();
        }
        let turn = match inbound {
            Inbound::Notification(n) => n.turn_id().map(str::to_string),
            Inbound::Request { request, .. } => request.turn_id().map(str::to_string),
            _ => None,
        };
        turn.is_some_and(|t| self.owned.as_ref().is_none_or(|o| o.turn_id != t))
    }

    pub(super) async fn handle_inbound(&mut self, inbound: Inbound) {
        // SB-04: every native subagent thread of this process is asked for background terminals,
        // and any turn or item movement (in any thread) asks again once quiet: a turn that starts
        // and ends inside one batch of events is never seen busy by the loop.
        if let Inbound::Notification(notification) = &inbound {
            if let Some(thread) = notification_thread(notification)
                && thread != self.codex_thread
                && !matches!(
                    notification,
                    Notification::ThreadArchived { .. } | Notification::ThreadClosed { .. }
                )
                && !self.subagents.is_archived(thread)
            {
                self.terminals.note_thread(thread);
            }
            if matches!(
                notification,
                Notification::TurnStarted(_)
                    | Notification::TurnCompleted(_)
                    | Notification::ItemStarted(_)
                    | Notification::ItemCompleted(_)
            ) {
                self.terminals.note_activity();
            }
        }
        match inbound {
            Inbound::Notification(notification) => self.on_notification(notification).await,
            Inbound::Request { id, request } => self.on_request(id, request),
            Inbound::LateResponse { method, result, .. } => {
                if method == methods::TURN_START {
                    self.on_late_turn_start(result);
                }
            }
            Inbound::Retired { .. } | Inbound::Closed | Inbound::Diagnostic(_) => {}
        }
    }

    /// v1 CodexAdapterV2.ts:6611-6640: stop a turn Codex started after its start timed out,
    /// unless a run owns it or a newer start is on its way.
    pub(super) fn on_late_turn_start(&mut self, result: Result<Value, RpcError>) {
        let Some(turn) = result.ok().and_then(|v| {
            v.pointer("/turn/id")
                .and_then(Value::as_str)
                .map(str::to_string)
        }) else {
            return;
        };
        let owned = self.owned.as_ref().is_some_and(|o| o.turn_id == turn);
        if owned || self.settled.contains(&turn) {
            return;
        }
        // A newer start is on its way and may adopt this turn (v1 CodexAdapterV2.ts:6622-6628);
        // once it settles without owning it, the turn is stopped ([Self::stop_deferred_late_turns]).
        if self.dispatch.is_some() {
            self.late_deferred.insert(turn);
            return;
        }
        self.stop_late_turn(turn);
    }

    /// Interrupts a late turn no run owns and bounds it with the stop grace: Codex may accept the
    /// interrupt and keep the turn running (v1 #3444), and the thread reads idle, so no Stop can
    /// reach it.
    pub(super) fn stop_late_turn(&mut self, turn: String) {
        self.stopped_turns.insert(turn.clone());
        self.late_stops
            .insert(turn.clone(), Instant::now() + self.options.stop_grace);
        self.spawn_interrupt(&turn);
    }

    pub(super) fn publish_goal(&mut self, goal: Option<goat2_contracts::ProviderGoal>) {
        let redacted = redact_goal(&self.redact, goal.clone());
        let publish = self
            .goal_delivery
            .lock()
            .expect("goal delivery")
            .should_publish(&redacted);
        if publish {
            self.emit(EngineEvent::GoalUpdated { goal });
        }
    }

    pub(super) fn observe_goal(&mut self, goal: Option<goat2_contracts::ProviderGoal>) {
        if self.goal_updates_held() {
            self.held_goal = Some(goal);
        } else {
            self.publish_goal(goal);
        }
    }

    pub(super) fn flush_goal(&mut self) {
        if let Some(goal) = self.held_goal.take() {
            self.publish_goal(goal);
        }
    }

    pub(super) fn goal_updates_held(&self) -> bool {
        self.goal_activating || self.dispatch.as_ref().is_some_and(|d| d.activate_goal)
    }

    /// After a start settled: each late turn that arrived meanwhile and that this start did not
    /// adopt is stopped as a late turn.
    pub(super) fn stop_deferred_late_turns(&mut self, adopted: Option<&str>) {
        for turn in std::mem::take(&mut self.late_deferred) {
            let owned = self.owned.as_ref().is_some_and(|o| o.turn_id == turn);
            if owned || adopted == Some(turn.as_str()) || self.settled.contains(&turn) {
                continue;
            }
            self.stop_late_turn(turn);
        }
    }
}

// ---- settings that change while the session runs ----

/// Runs a request up to its first wait, which writes its frame before anything sent later, and
/// leaves the answer to a task.
async fn write_then_wait(request: impl Future<Output = ()> + Send + 'static) {
    let mut request = Box::pin(request);
    let waits =
        std::future::poll_fn(|cx| std::task::Poll::Ready(request.as_mut().poll(cx).is_pending()))
            .await;
    if waits {
        tokio::spawn(request);
    }
}

/// Whether turn/settings/update can turn `active` into `next`: it cannot clear an effort, and
/// persistence mode starts and ends only with a turn.
fn can_change_in_turn(active: &ActiveTurnSettings, next: &ActiveTurnSettings) -> bool {
    let persistent = |s: &ActiveTurnSettings| s.effort.as_deref() == Some("persistent");
    (next.effort.is_some() || active.effort.is_none()) && persistent(active) == persistent(next)
}

/// Whether this Codex process will refuse the method every time: it does not know it (0.180 answers
/// that as an invalid request), or turn changes are behind a feature that is off.
fn is_unsupported(result: &Result<Value, CallError>) -> bool {
    matches!(result, Err(CallError::Rpc(e)) if e.code == crate::protocol::METHOD_NOT_FOUND
        || e.message.contains("unknown variant")
        || e.message.contains("step_model_switching"))
}

impl Actor {
    /// v1 endSessionApprovalsOnModeChange (CodexAdapterV2.ts:1150-1158): a mode change ends every
    /// session allowance, so A -> B -> A does not bring A's allowances back.
    pub(super) fn change_runtime_mode(&mut self, mode: &RuntimeMode) {
        if *mode != self.runtime_mode {
            self.allowance = SessionAllowance::default();
            self.subagent_allowances.clear();
            self.allowance_epoch += 1;
            self.runtime_mode = mode.clone();
        }
    }

    /// Settings for the next turn. The runtime mode counts at once for the approvals GOAT answers
    /// itself; the running turn changes too where Codex can do that, and `reply` waits for it, so
    /// a steer sent after it goes into a turn with these settings or is queued.
    pub(super) async fn set_config(
        &mut self,
        settings: TurnSettings,
        reply: oneshot::Sender<Result<(), EngineError>>,
    ) {
        let next = ActiveTurnSettings::from_selection(&settings.model_selection);
        self.configured_settings = Some(next.clone());
        let old_mode = self.runtime_mode.clone();
        if !self.bot_api_confined {
            self.change_runtime_mode(&settings.runtime_mode);
        }
        let old_reviewer = runtime::runtime_defaults(old_mode).approvals_reviewer;
        let defaults = runtime::runtime_defaults(self.runtime_mode.clone());
        let waits_for_codex_turn = self.owned.as_ref().is_none_or(|o| o.hold.is_some());
        if waits_for_codex_turn {
            if self.dispatch.is_none()
                && !self.bot_api_confined
                && self.strict_mcp_only_tools.is_none()
                && !self.thread_settings_unsupported
            {
                self.update_thread_settings(next, defaults).await;
            }
            let _ = reply.send(Ok(()));
            return;
        }
        // An unanswered change can still turn the settings into something else.
        let unsettled = self.turn_settings_in_flight > 0;
        let running = self
            .owned
            .as_ref()
            .filter(|o| o.started && !o.interrupting && o.pending_finish.is_none())
            .filter(|_| !self.turn_settings_unsupported);
        let Some(owned) = running else {
            let _ = reply.send(Ok(()));
            return;
        };
        // An effort Codex may have taken cannot be cleared.
        let known = !owned.settings_unknown || next.effort.is_some();
        let selection = known
            && owned.active_settings.as_ref().is_some_and(|active| {
                (unsettled || owned.settings_unknown || *active != next)
                    && can_change_in_turn(active, &next)
            });
        if !selection && !unsettled && defaults.approvals_reviewer == old_reviewer {
            let _ = reply.send(Ok(()));
            return;
        }
        let turn_id = owned.turn_id.clone();
        let params = crate::protocol::client::TurnSettingsUpdateParams {
            thread_id: self.codex_thread.clone(),
            turn_id: turn_id.clone(),
            model: selection.then(|| next.model.clone()),
            effort: next.effort.clone().filter(|_| selection),
            service_tier: selection.then(|| next.service_tier.clone()),
            approvals_reviewer: defaults.approvals_reviewer.to_owned(),
        };
        self.turn_settings_in_flight += 1;
        let conn = self.conn.clone();
        let answers = self.settings_answers.clone();
        write_then_wait(async move {
            let result = conn
                .request_without_probe(
                    methods::TURN_SETTINGS_UPDATE,
                    &params,
                    SETTINGS_UPDATE_LIMIT,
                )
                .await;
            let _ = answers.send(SettingsAnswer::Turn {
                turn_id,
                settings: selection.then_some(next),
                reply,
                result,
            });
        })
        .await;
    }

    /// Codex starts turns by itself too (a goal's next one): they run with the thread's settings.
    /// GOAT's own turn/start carries everything, so an answer changes nothing.
    async fn update_thread_settings(
        &mut self,
        next: ActiveTurnSettings,
        defaults: runtime::RuntimeDefaults,
    ) {
        // An effort cannot be cleared this way, so without one the thread keeps the one it had.
        let known = (next.effort.is_some()
            || self
                .thread_settings
                .as_ref()
                .is_some_and(|s| s.effort.is_none()))
        .then(|| next.clone());
        let params = crate::protocol::client::ThreadSettingsUpdateParams {
            thread_id: self.codex_thread.clone(),
            model: next.model,
            effort: next.effort,
            service_tier: next.service_tier,
            approval_policy: defaults.approval_policy,
            approvals_reviewer: defaults.approvals_reviewer.to_owned(),
            sandbox_policy: sandbox_policy(
                defaults.sandbox_policy,
                &self.additional_workspace_roots,
            ),
        };
        let conn = self.conn.clone();
        let answers = self.settings_answers.clone();
        write_then_wait(async move {
            let result = conn
                .request_without_probe(
                    methods::THREAD_SETTINGS_UPDATE,
                    &params,
                    SETTINGS_UPDATE_LIMIT,
                )
                .await;
            let _ = answers.send(SettingsAnswer::Thread {
                settings: known,
                result,
            });
        })
        .await;
    }

    pub(super) fn on_settings_answer(&mut self, answer: SettingsAnswer) {
        match answer {
            SettingsAnswer::Thread { settings, result } => {
                self.thread_settings_unsupported |= is_unsupported(&result);
                match result {
                    Ok(_) => self.thread_settings = settings,
                    // Refused: the thread keeps what it had.
                    Err(CallError::Rpc(_)) => {}
                    Err(_) => self.thread_settings = None,
                }
            }
            SettingsAnswer::Turn {
                turn_id,
                settings,
                reply,
                result,
            } => {
                self.turn_settings_in_flight = self.turn_settings_in_flight.saturating_sub(1);
                self.turn_settings_unsupported |= is_unsupported(&result);
                // A refusal leaves the turn's settings as they are known, so a steer that needs the
                // new ones waits for the next turn. Without an answer Codex may have applied them.
                let unanswered = matches!(&result, Err(e) if !matches!(e, CallError::Rpc(_)));
                if unanswered
                    && settings.is_some()
                    && let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == turn_id)
                {
                    owned.settings_unknown = true;
                }
                let applied = result.is_ok_and(|v| v["status"] == "applied");
                if applied
                    && let Some(settings) = settings
                    && let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == turn_id)
                {
                    if owned.model.is_some() {
                        owned.model = Some(settings.model.clone());
                    }
                    self.subagents.set_default_model(&settings.model);
                    owned.active_settings = Some(settings.clone());
                    owned.settings_unknown = false;
                    self.last_turn_settings = Some(settings);
                }
                let _ = reply.send(Ok(()));
            }
        }
    }
}
