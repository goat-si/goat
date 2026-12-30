use super::super::*;

impl Actor {
    pub(super) async fn on_goal_read(&mut self, revision: u64, result: Result<Value, CallError>) {
        if !self.drain_inbound().await {
            return;
        }
        if revision != self.goal_revision {
            // A newer observation wins. A command alone does not prove inactivity.
            self.goal_knowledge.send_if_modified(|state| {
                if *state != GoalKnowledge::Pending {
                    return false;
                }
                *state = GoalKnowledge::Unknown;
                true
            });
            return;
        }
        if let Ok(value) = result
            && let Some(raw) = value.get("goal")
            && let Some(goal) = provider_goal(raw)
            && (raw.is_null() || goal.is_some())
        {
            self.goal_knowledge.send_replace(GoalKnowledge::Verified);
            self.goal_active = goal
                .as_ref()
                .is_some_and(|goal| goal.status == goat2_contracts::ProviderGoalStatus::Active);
            self.observe_goal(goal);
            if !self.goal_active && !self.goal_activating {
                self.release_hold();
            }
        } else {
            self.goal_knowledge.send_replace(GoalKnowledge::Unknown);
        }
    }

    pub(super) async fn on_goal_activated(
        &mut self,
        generation: u64,
        goal_rev: u64,
        result: Result<Value, CallError>,
    ) {
        // Drain queued notifications first; ignore a pre-activation transient Paused
        // notification while refusing to clobber any post-answer or terminal goal state.
        let revision_before = self.goal_revision;
        if !self.drain_inbound().await {
            return;
        }
        let stopped = self.stopped_goal_activations.remove(&generation);
        if generation != self.goal_activation_generation {
            if stopped && !matches!(result, Err(CallError::Rpc(_))) {
                self.spawn_goal_pause(Vec::new());
            }
            return;
        }
        self.goal_activating = false;
        if stopped {
            if matches!(result, Err(CallError::Rpc(_))) {
                self.note("goal_activation", "Goal activation failed after Stop");
                self.flush_goal();
            } else {
                self.spawn_goal_pause(Vec::new());
            }
            return;
        }
        match result {
            Ok(value)
                if value.pointer("/goal/status").and_then(Value::as_str) == Some("active") =>
            {
                let drained_newer = self.goal_revision != revision_before;
                let terminal_while_activating = self.goal_revision != goal_rev
                    && match self.held_goal.as_ref() {
                        Some(None) => true,
                        Some(Some(goal)) => {
                            goal.status != goat2_contracts::ProviderGoalStatus::Paused
                        }
                        None => false,
                    };
                if !drained_newer && !terminal_while_activating {
                    self.goal_active = true;
                    if let Some(goal) = value.get("goal").and_then(provider_goal) {
                        self.held_goal = Some(goal);
                    }
                }
                self.flush_goal();
                if self.goal_activation_stopped && self.goal_active {
                    self.spawn_goal_pause(Vec::new());
                }
                if !self.goal_active {
                    self.release_hold();
                }
                if self.goal_active
                    && let Some(owned) = self.owned.as_mut()
                    && let Some((_, until)) = &mut owned.hold
                {
                    *until = Instant::now() + self.options.goal_continuation_grace;
                }
            }
            _ => {
                self.flush_goal();
                self.goal_active = false;
                self.goal_activation_failure_notice();
                self.release_hold();
                self.note(
                    "goal_activation",
                    "Goal activation failed or returned a malformed response",
                );
            }
        }
    }

    pub(super) async fn on_goal_control_answer(
        &mut self,
        attempt: u64,
        mutation: bool,
        result: Result<Value, CallError>,
    ) {
        // Match the other RPC answer handlers: queued frames are applied before the
        // answer, including the same possible post-answer frames described above.
        if !self.drain_inbound().await {
            return;
        }
        let command = match self.dispatch.as_ref() {
            Some(Dispatch {
                attempt: current,
                phase: DispatchPhase::GoalRead { command },
                ..
            }) if *current == attempt && !mutation => *command,
            Some(Dispatch {
                attempt: current,
                phase: DispatchPhase::GoalMutation { command },
                ..
            }) if *current == attempt && mutation => *command,
            _ => return,
        };
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                let reason = format!("Goal command failed: {error}");
                let result = if mutation && !matches!(error, CallError::Rpc(_)) {
                    TurnStartResult::Unknown { reason }
                } else {
                    TurnStartResult::Declined { reason }
                };
                self.finish_dispatch(result);
                return;
            }
        };
        if !mutation {
            let Some(goal) = value.get("goal") else {
                self.finish_dispatch(TurnStartResult::Declined {
                    reason: "Malformed goal read".into(),
                });
                return;
            };
            if !goal.is_null()
                && (!matches!(
                    goal.get("status").and_then(Value::as_str),
                    Some(
                        "active"
                            | "paused"
                            | "blocked"
                            | "usageLimited"
                            | "budgetLimited"
                            | "complete"
                    )
                ) || goal.get("objective").and_then(Value::as_str).is_none())
            {
                self.finish_dispatch(TurnStartResult::Declined {
                    reason: "Malformed goal read".into(),
                });
                return;
            }
            // v1 CodexTurnStartGuard.ts:113-137 classifies unknown turns and waits for
            // stopped turns. Goal commands conservatively refuse both until the thread
            // is quiet, avoiding a goal mutation while that classification is uncertain.
            if matches!(command, GoalControl::SetPaused | GoalControl::Resume)
                && (self.thread_active || self.native_running.is_some() || self.resume_busy)
            {
                self.finish_dispatch(TurnStartResult::RefusedUnowned {
                    reason: "Codex is still running a turn; send /goal again when it ends.".into(),
                });
                return;
            }
            if matches!(command, GoalControl::Show) {
                if let Some(goal) = provider_goal(goal) {
                    self.publish_goal(goal);
                }
                let text = if goal.is_null() {
                    "No goal is set.".into()
                } else {
                    format!(
                        "Goal {}: {}",
                        match goal["status"].as_str().expect("validated") {
                            "usageLimited" => "usage limited",
                            "budgetLimited" => "budget limited",
                            status => status,
                        },
                        goal["objective"].as_str().expect("validated")
                    )
                };
                self.complete_goal_control(text);
            } else if goal.is_null() && matches!(command, GoalControl::Pause | GoalControl::Resume)
            {
                self.publish_goal(None);
                self.complete_goal_control("No goal is set.".into());
            } else if matches!(command, GoalControl::Resume) {
                self.begin_guarding();
                self.advance_dispatch().await;
            } else {
                if let Some(dispatch) = self.dispatch.as_mut() {
                    let command = if matches!(command, GoalControl::SetPaused) && !goal.is_null() {
                        GoalControl::SetClear
                    } else {
                        command
                    };
                    dispatch.phase = DispatchPhase::GoalMutation { command };
                }
                self.spawn_goal_control(true);
            }
        } else {
            if matches!(command, GoalControl::SetClear) {
                if value.get("cleared").and_then(Value::as_bool).is_none() {
                    self.finish_dispatch(TurnStartResult::Unknown {
                        reason: "Malformed goal clear response".into(),
                    });
                    return;
                }
                self.held_goal = Some(None);
                if let Some(dispatch) = self.dispatch.as_mut() {
                    dispatch.phase = DispatchPhase::GoalMutation {
                        command: GoalControl::SetPaused,
                    };
                }
                self.spawn_goal_control(true);
                return;
            }
            if matches!(command, GoalControl::SetPaused) {
                if value.pointer("/goal/status").and_then(Value::as_str) != Some("paused") {
                    self.finish_dispatch(TurnStartResult::Unknown {
                        reason: "Malformed goal set response".into(),
                    });
                    return;
                }
                if let Some(goal) = value.get("goal").and_then(provider_goal) {
                    self.held_goal = Some(goal);
                }
                self.goal_active = false;
                self.begin_guarding();
                self.advance_dispatch().await;
                return;
            }
            let text = match command {
                GoalControl::Clear => match value.get("cleared").and_then(Value::as_bool) {
                    Some(true) => "Goal cleared.",
                    Some(false) => "No goal is set.",
                    None => {
                        self.finish_dispatch(TurnStartResult::Unknown {
                            reason: "Malformed goal clear response".into(),
                        });
                        return;
                    }
                },
                GoalControl::Pause
                    if value.pointer("/goal/status").and_then(Value::as_str) == Some("paused") =>
                {
                    "Goal paused."
                }
                _ => {
                    self.finish_dispatch(TurnStartResult::Unknown {
                        reason: "Malformed goal pause response".into(),
                    });
                    return;
                }
            };
            self.goal_active = false;
            self.goal_knowledge.send_replace(GoalKnowledge::Verified);
            match command {
                GoalControl::Clear => self.publish_goal(None),
                GoalControl::Pause => {
                    if let Some(goal) = value.get("goal").and_then(provider_goal) {
                        self.publish_goal(goal);
                    }
                }
                _ => {}
            }
            self.complete_goal_control(text.into());
        }
    }

    fn take_matching_hold(&mut self, host_turn: Option<&str>) {
        self.owned
            .take_if(|o| host_turn == Some(o.host_turn.as_str()) && o.hold.is_some());
    }

    fn has_adopted_host_turn(&self, host_turn: Option<&str>) -> bool {
        self.owned
            .as_ref()
            .is_some_and(|o| host_turn == Some(o.host_turn.as_str()))
            || self
                .last_finished_host_turn
                .as_deref()
                .is_some_and(|t| host_turn == Some(t))
    }

    pub(super) async fn on_direct_goal_control_answered(
        &mut self,
        id: u64,
        generation: u64,
        goal_rev: u64,
        action: goat2_contracts::GoalControlAction,
        host_turn: Option<String>,
        result: Result<Value, CallError>,
    ) {
        use goat2_contracts::GoalControlAction;
        if !self.drain_inbound().await {
            return;
        }
        let Some(reply) = self.direct_goals.remove(&id) else {
            return;
        };
        match action {
            GoalControlAction::Resume => {
                let stopped = self.stopped_goal_activations.remove(&generation)
                    || self.goal_activation_stopped;
                if generation == self.goal_activation_generation {
                    self.goal_activating = false;
                    self.goal_activation_stopped = false;
                }
                if stopped {
                    if !matches!(result, Err(CallError::Rpc(_))) {
                        self.spawn_goal_pause(Vec::new());
                    }
                    self.take_matching_hold(host_turn.as_deref());
                    self.flush_goal();
                    let _ = reply.send(Err(EngineError::NotAllowed(
                        "Goal resume was interrupted.".into(),
                    )));
                    return;
                }
                match result {
                    Ok(value) => {
                        let parsed_goal = value.get("goal").and_then(provider_goal);
                        if value.pointer("/goal/status").and_then(Value::as_str) == Some("active") {
                            // Preserve any newer non-active goal state observed in the
                            // drained inbound batch instead of forcing goal_active=true.
                            let drained_non_active =
                                self.goal_revision != goal_rev && !self.goal_active;
                            let drained_goal =
                                drained_non_active.then(|| self.held_goal.clone()).flatten();
                            if !drained_non_active {
                                self.goal_active = true;
                                if let Some(goal) = parsed_goal.clone() {
                                    self.held_goal = Some(goal);
                                }
                            }
                            self.flush_goal();
                            if !self.goal_active {
                                if self.owned.as_ref().is_some_and(|o| {
                                    host_turn.as_deref() == Some(o.host_turn.as_str())
                                        && o.hold.is_some()
                                        && !o.announced.get()
                                }) {
                                    // Unstarted hold: drop silently so no spurious
                                    // TurnFinished is emitted when no host run is armed.
                                    self.owned = None;
                                } else {
                                    self.release_hold();
                                }
                            }
                            if self.goal_active
                                && let Some(owned) = self.owned.as_mut()
                                && host_turn.as_deref() == Some(owned.host_turn.as_str())
                                && let Some((_, until)) = &mut owned.hold
                            {
                                *until = Instant::now() + self.options.goal_continuation_grace;
                            }
                            let resumed_turn_id = self
                                .has_adopted_host_turn(host_turn.as_deref())
                                .then_some(host_turn)
                                .flatten();
                            let reported_goal = if let Some(goal) = drained_goal {
                                redact_goal(&self.redact, goal)
                            } else {
                                redact_goal(&self.redact, parsed_goal.flatten())
                            };
                            let cleared = drained_non_active && reported_goal.is_none();
                            let _ = reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                                goal: reported_goal,
                                cleared,
                                resumed_turn_id,
                            }));
                        } else if let Some(goal) = parsed_goal {
                            self.goal_active = false;
                            self.held_goal = Some(goal.clone());
                            self.flush_goal();
                            // An unstarted hold ends silently. A goal turn announced during
                            // drain still needs a report and, if finished, TurnFinished.
                            if self.owned.as_ref().is_some_and(|o| {
                                host_turn.as_deref() == Some(o.host_turn.as_str())
                                    && o.hold.is_some()
                            }) {
                                if self.owned.as_ref().is_some_and(|o| o.announced.get()) {
                                    self.release_hold();
                                } else {
                                    self.owned = None;
                                }
                            }
                            let adopted = self.has_adopted_host_turn(host_turn.as_deref());
                            let _ = reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                                goal: redact_goal(&self.redact, goal),
                                cleared: false,
                                resumed_turn_id: host_turn.filter(|_| adopted),
                            }));
                        } else {
                            self.goal_active = false;
                            self.flush_goal();
                            self.take_matching_hold(host_turn.as_deref());
                            let _ = reply.send(Err(EngineError::Transport(
                                "Malformed goal set response".into(),
                            )));
                        }
                    }
                    Err(error) => {
                        self.goal_active = false;
                        self.flush_goal();
                        self.take_matching_hold(host_turn.as_deref());
                        let _ = reply.send(Err(EngineError::Transport(format!(
                            "Goal resume failed: {error}"
                        ))));
                    }
                }
            }
            GoalControlAction::Pause => match result {
                Ok(value)
                    if value.pointer("/goal/status").and_then(Value::as_str) == Some("paused") =>
                {
                    self.goal_active = false;
                    self.goal_knowledge.send_replace(GoalKnowledge::Verified);
                    let goal = value.get("goal").and_then(provider_goal).flatten();
                    self.held_goal = None;
                    self.publish_goal(goal.clone());
                    self.release_hold();
                    let _ = reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                        goal: redact_goal(&self.redact, goal),
                        cleared: false,
                        resumed_turn_id: None,
                    }));
                }
                Ok(_) => {
                    let _ = reply.send(Err(EngineError::Transport(
                        "Malformed goal pause response".into(),
                    )));
                }
                Err(error) => {
                    let _ = reply.send(Err(EngineError::Transport(format!(
                        "Goal pause failed: {error}"
                    ))));
                }
            },
            GoalControlAction::Clear => match result {
                Ok(value) => {
                    if let Some(cleared) = value.get("cleared").and_then(Value::as_bool) {
                        self.goal_active = false;
                        self.goal_knowledge.send_replace(GoalKnowledge::Verified);
                        self.held_goal = None;
                        self.publish_goal(None);
                        self.release_hold();
                        let _ = reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                            goal: None,
                            cleared,
                            resumed_turn_id: None,
                        }));
                    } else {
                        let _ = reply.send(Err(EngineError::Transport(
                            "Malformed goal clear response".into(),
                        )));
                    }
                }
                Err(error) => {
                    let _ = reply.send(Err(EngineError::Transport(format!(
                        "Goal clear failed: {error}"
                    ))));
                }
            },
        }
    }

    pub(super) fn on_goal_paused(&mut self, goal: Option<Value>) {
        self.goal_pausing = self.goal_pausing.saturating_sub(1);
        match goal
            .as_ref()
            .and_then(|g| g.get("status"))
            .and_then(Value::as_str)
        {
            Some(status) => {
                self.goal_active = status == "active";
                if let Some(goal) = goal.as_ref().and_then(provider_goal) {
                    self.held_goal = None;
                    self.publish_goal(goal);
                }
            }
            // Codex may continue the goal; a turn it starts is stopped as an orphan while
            // the goal reads active.
            None => self.note(
                "goal_pause",
                "thread/goal/set paused failed or did not answer within 500 ms",
            ),
        }
    }
}
