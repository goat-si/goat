//! Results of the actor's own background reads and writes (`Internal` messages).

use super::*;

impl Actor {
    /// Hand the host the account's limits when they changed and the session's route allows them
    /// ([read_usage]): native OpenAI sessions report as `ProviderUsage`; routed sessions report
    /// live post-turn `account/rateLimits/updated` readings from the routed endpoint's own
    /// response headers as `ProviderUsageRouted` (with `account_id: None`).
    pub(super) fn report_usage(&mut self) {
        let instance = goat2_contracts::ProviderInstanceId::new(self.instance.clone());
        match self.usage_route {
            UsageRouteState::Native => {
                if let Some(usage) = self.usage.changed(&instance, now_ms()) {
                    self.emit(EngineEvent::ProviderUsage { usage });
                }
            }
            UsageRouteState::Routed => {
                if let Some(mut usage) = self.usage.changed(&instance, now_ms())
                    && !usage.windows.is_empty()
                {
                    usage.account_id = None;
                    self.emit(EngineEvent::ProviderUsageRouted { usage });
                }
            }
            UsageRouteState::Pending | UsageRouteState::Unread => {}
        }
    }

    // ---- internal completions ----

    pub(super) async fn on_internal(&mut self, internal: Internal) {
        match internal {
            Internal::HooksListed { result } => self.on_hooks_listed(result),
            Internal::TerminalsListed {
                generation,
                answers,
            } => self
                .terminals
                .answered(generation, &answers, Instant::now()),
            Internal::PersistenceInterrupt {
                ticket,
                turn_id,
                accepted,
                reply,
            } => {
                let current = self
                    .owned
                    .as_mut()
                    .filter(|o| o.ticket == ticket && o.turn_id == turn_id);
                if !accepted || current.as_ref().is_some_and(|o| !o.pause_requested) {
                    if let Some(owned) = current.filter(|o| o.pause_requested) {
                        owned.interrupting = false;
                        owned.pause_requested = false;
                    }
                    let _ = reply.send(Err(EngineError::Transport(
                        "The server did not confirm the pause request.".into(),
                    )));
                    return;
                }
                let running = current.is_some_and(|o| o.pending_finish.is_none());
                if running {
                    self.stopped_turns.insert(turn_id.clone());
                    self.stop_deadline = Some(Instant::now() + self.options.stop_grace);
                }
                let targets = self.subagents.stop(&turn_id);
                self.spawn_interrupts(targets);
                if !running {
                    for emit in self.subagents.sweep(&turn_id) {
                        self.emit_subagent(emit);
                    }
                }
                let _ = reply.send(Ok(()));
            }
            Internal::GoalRead { revision, result } => {
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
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
                    self.goal_active = goal.as_ref().is_some_and(|goal| {
                        goal.status == goat2_contracts::ProviderGoalStatus::Active
                    });
                    self.observe_goal(goal);
                    if !self.goal_active && !self.goal_activating {
                        self.release_hold();
                    }
                } else {
                    self.goal_knowledge.send_replace(GoalKnowledge::Unknown);
                }
            }
            Internal::GoalActivated {
                generation,
                goal_rev,
                result,
            } => {
                // Drain queued notifications first; ignore a pre-activation transient Paused
                // notification while refusing to clobber any post-answer or terminal goal state.
                let revision_before = self.goal_revision;
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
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
                        if value.pointer("/goal/status").and_then(Value::as_str)
                            == Some("active") =>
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
            Internal::GoalControlAnswer {
                attempt,
                mutation,
                result,
            } => {
                // Match the other RPC answer handlers: queued frames are applied before the
                // answer, including the same possible post-answer frames described above.
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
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
                            reason: "Codex is still running a turn; send /goal again when it ends."
                                .into(),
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
                    } else if goal.is_null()
                        && matches!(command, GoalControl::Pause | GoalControl::Resume)
                    {
                        self.publish_goal(None);
                        self.complete_goal_control("No goal is set.".into());
                    } else if matches!(command, GoalControl::Resume) {
                        if let Some(dispatch) = self.dispatch.as_mut() {
                            dispatch.phase = DispatchPhase::Guarding {
                                listed: false,
                                quiet_wait: None,
                                refused_steer: None,
                                recheck: None,
                                failed_reads: 0,
                            };
                        }
                        self.advance_dispatch().await;
                    } else {
                        if let Some(dispatch) = self.dispatch.as_mut() {
                            let command =
                                if matches!(command, GoalControl::SetPaused) && !goal.is_null() {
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
                        if let Some(dispatch) = self.dispatch.as_mut() {
                            dispatch.phase = DispatchPhase::Guarding {
                                listed: false,
                                quiet_wait: None,
                                refused_steer: None,
                                recheck: None,
                                failed_reads: 0,
                            };
                        }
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
                            if value.pointer("/goal/status").and_then(Value::as_str)
                                == Some("paused") =>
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
            Internal::DirectGoalControlAnswered {
                id,
                generation,
                goal_rev,
                action,
                host_turn,
                result,
            } => {
                use goat2_contracts::GoalControlAction;
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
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
                            self.owned.take_if(|o| {
                                host_turn.as_deref() == Some(o.host_turn.as_str())
                                    && o.hold.is_some()
                            });
                            self.flush_goal();
                            let _ = reply.send(Err(EngineError::NotAllowed(
                                "Goal resume was interrupted.".into(),
                            )));
                            return;
                        }
                        match result {
                            Ok(value) => {
                                let parsed_goal = value.get("goal").and_then(provider_goal);
                                if value.pointer("/goal/status").and_then(Value::as_str)
                                    == Some("active")
                                {
                                    // Preserve any newer non-active goal state observed in the
                                    // drained inbound batch instead of forcing goal_active=true.
                                    let drained_non_active =
                                        self.goal_revision != goal_rev && !self.goal_active;
                                    let drained_goal = drained_non_active
                                        .then(|| self.held_goal.clone())
                                        .flatten();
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
                                        *until =
                                            Instant::now() + self.options.goal_continuation_grace;
                                    }
                                    let still_owned = self.owned.as_ref().is_some_and(|o| {
                                        host_turn.as_deref() == Some(o.host_turn.as_str())
                                    });
                                    let finished_in_drain = self
                                        .last_finished_host_turn
                                        .as_deref()
                                        .is_some_and(|t| host_turn.as_deref() == Some(t));
                                    let resumed_turn_id = if still_owned || finished_in_drain {
                                        host_turn
                                    } else {
                                        None
                                    };
                                    let reported_goal = if let Some(goal) = drained_goal {
                                        redact_goal(&self.redact, goal)
                                    } else {
                                        redact_goal(&self.redact, parsed_goal.flatten())
                                    };
                                    let cleared = drained_non_active && reported_goal.is_none();
                                    let _ =
                                        reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                                            goal: reported_goal,
                                            cleared,
                                            resumed_turn_id,
                                        }));
                                } else if let Some(goal) = parsed_goal {
                                    self.goal_active = false;
                                    self.held_goal = Some(goal.clone());
                                    self.flush_goal();
                                    // As on the active answer above: an unstarted hold goes
                                    // silently, but a goal turn Codex started in the drain was
                                    // announced (TurnStarted), so it finishes (TurnFinished) and is
                                    // reported, or, still running, is reported (E-RACE).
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
                                    let adopted = self.owned.as_ref().is_some_and(|o| {
                                        host_turn.as_deref() == Some(o.host_turn.as_str())
                                    }) || self
                                        .last_finished_host_turn
                                        .as_deref()
                                        .is_some_and(|t| host_turn.as_deref() == Some(t));
                                    let _ =
                                        reply.send(Ok(goat2_engine_api::EngineGoalControlResult {
                                            goal: redact_goal(&self.redact, goal),
                                            cleared: false,
                                            resumed_turn_id: host_turn.filter(|_| adopted),
                                        }));
                                } else {
                                    self.goal_active = false;
                                    self.flush_goal();
                                    self.owned.take_if(|o| {
                                        host_turn.as_deref() == Some(o.host_turn.as_str())
                                            && o.hold.is_some()
                                    });
                                    let _ = reply.send(Err(EngineError::Transport(
                                        "Malformed goal set response".into(),
                                    )));
                                }
                            }
                            Err(error) => {
                                self.goal_active = false;
                                self.flush_goal();
                                self.owned.take_if(|o| {
                                    host_turn.as_deref() == Some(o.host_turn.as_str())
                                        && o.hold.is_some()
                                });
                                let _ = reply.send(Err(EngineError::Transport(format!(
                                    "Goal resume failed: {error}"
                                ))));
                            }
                        }
                    }
                    GoalControlAction::Pause => match result {
                        Ok(value)
                            if value.pointer("/goal/status").and_then(Value::as_str)
                                == Some("paused") =>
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
            Internal::TurnsListed { status_gen, result } => {
                // Notifications Codex sent before answering the list are queued: apply them
                // first, so the list is judged against the state at its answer (v1 re-checks
                // after the list, CodexTurnStartGuard.ts:78-86).
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
                }
                let list = result
                    .ok()
                    .and_then(|value| serde_json::from_value::<TurnsListResponse>(value).ok())
                    // The schema requires every turn's status; one without it cannot be judged.
                    .filter(|list| list.data.iter().all(|turn| turn.status.is_some()));
                if status_gen != self.status_gen {
                    // A status or turn notification came after the list was asked for (so after
                    // the open answer too): the live status is current and settles a busy
                    // resume. As v1 re-checks after the list (CodexTurnStartGuard.ts:78-86), the
                    // listed turn counts only while the thread is still working.
                    self.resume_busy = false;
                    if self.thread_active
                        && self.native_running.is_none()
                        && let Some(list) = list
                    {
                        self.native_running = list
                            .data
                            .into_iter()
                            .find(|t| t.status == Some(TurnStatusWire::InProgress))
                            .map(|t| t.id);
                    }
                    self.advance_dispatch().await;
                    return;
                }
                match list {
                    Some(list) => {
                        // Only a readable list settles a busy resume.
                        self.resume_busy = false;
                        if self.native_running.is_none() {
                            self.native_running = list
                                .data
                                .into_iter()
                                .find(|t| t.status == Some(TurnStatusWire::InProgress))
                                .map(|t| t.id);
                        }
                    }
                    None if self.resume_busy && self.native_running.is_none() => {
                        // v1 classify: busy with no turn named is "unknown" and fails closed;
                        // the busy resume stays unsettled, so a retry lists again.
                        self.finish_dispatch(TurnStartResult::RefusedUnowned {
                            reason: "Codex reported this conversation busy and its turns could not be listed, so this could not start. Try again when that turn ends.".into(),
                        });
                        return;
                    }
                    None => {}
                }
                self.advance_dispatch().await;
            }
            Internal::TurnStartAnswered {
                attempt,
                ticket,
                result,
            } => {
                if self.dispatch.as_ref().is_some_and(|d| {
                    d.attempt == attempt && d.settings.model_selection.persistence_mode().is_some()
                }) {
                    // A different run's start or late reply may already be queued.
                    while let Ok(inbound) = self.inbound.try_recv() {
                        Box::pin(self.on_inbound_event(Some(inbound))).await;
                        if self.exited {
                            return;
                        }
                    }
                }
                self.on_turn_start_answer(attempt, ticket, result).await;
            }
            Internal::CompactAnswered {
                attempt,
                ticket,
                result,
            } => {
                if !self.dispatch.as_ref().is_some_and(|d| {
                    d.attempt == attempt && d.compact && matches!(d.phase, DispatchPhase::Sending)
                }) {
                    return;
                }
                match result {
                    Ok(_) => {
                        let turn = self.early.iter().find_map(|inbound| match inbound {
                            Inbound::Notification(Notification::TurnStarted(n))
                                if n.thread_id == self.codex_thread =>
                            {
                                Some(n.turn.id.clone())
                            }
                            _ => None,
                        });
                        if let Some(turn) = turn {
                            self.on_turn_start_answer(
                                attempt,
                                ticket,
                                Ok(json!({"turn":{"id":turn,"status":"inProgress"}})),
                            )
                            .await;
                        } else if let Some(dispatch) = self.dispatch.as_mut() {
                            dispatch.phase = DispatchPhase::CompactWaiting {
                                ticket,
                                deadline: Instant::now() + Duration::from_secs(30),
                            };
                        }
                    }
                    Err(CallError::Rpc(error)) => {
                        let active_writer = crate::retry::is_active_writer_conflict(&error);
                        let reason = crate::retry::active_writer_message(&error)
                            .map(str::to_owned)
                            .unwrap_or(error.message);
                        self.finish_dispatch(TurnStartResult::Declined {
                            reason: reason.clone(),
                        });
                        if active_writer {
                            self.exit(&reason, false).await;
                        } else {
                            for inbound in std::mem::take(&mut self.early) {
                                Box::pin(self.handle_inbound(inbound)).await;
                            }
                        }
                    }
                    Err(error) => {
                        self.finish_dispatch(TurnStartResult::Unknown {
                            reason: error.to_string(),
                        });
                        self.exit("Codex compaction outcome is unknown", false)
                            .await;
                    }
                }
            }
            Internal::AudioSupportCached {
                ticket,
                model,
                supported,
            } => {
                self.audio.complete_warm(
                    self.rejected.credential_ticket(&self.instance),
                    ticket,
                    model,
                    supported,
                );
            }
            Internal::ConfigRead {
                ticket,
                audio_supported,
                attempt,
                supported,
                summary,
                native_code_mode,
            } => {
                // What Codex sent before answering config/read is queued: apply it first.
                while let Ok(inbound) = self.inbound.try_recv() {
                    Box::pin(self.on_inbound_event(Some(inbound))).await;
                    if self.exited {
                        return;
                    }
                }
                if let Some(has_native_code_mode) = native_code_mode
                    && self.native_code_mode_reported != Some(has_native_code_mode)
                {
                    self.native_code_mode_reported = Some(has_native_code_mode);
                    self.emit(EngineEvent::NativeCodeModeDetected {
                        has_native_code_mode,
                        source: "codex_config_read".into(),
                    });
                }
                let current = self.dispatch.as_ref().is_some_and(|d| {
                    d.attempt == attempt && matches!(d.phase, DispatchPhase::Configuring)
                });
                if !current {
                    return;
                }
                if !supported {
                    self.finish_dispatch(TurnStartResult::Declined {
                        reason: "Could not verify persistence mode for this model. Refresh models or turn persistence mode off.".into(),
                    });
                    return;
                }
                if self.thread_active || self.native_running.is_some() || self.resume_busy {
                    // A turn GOAT does not own appeared while the setting was read: judge the
                    // start again before anything is sent (v1 CodexTurnStartGuard.ts:113-116).
                    if let Some(dispatch) = self.dispatch.as_mut() {
                        dispatch.phase = DispatchPhase::Guarding {
                            listed: false,
                            quiet_wait: None,
                            refused_steer: None,
                            recheck: None,
                            failed_reads: 0,
                        };
                    }
                    self.advance_dispatch().await;
                    return;
                }
                let audio = self.record_start_audio(ticket, audio_supported);
                self.send_configured_turn_start(attempt, summary, audio);
            }
            Internal::UsageRead { generation, read } => {
                // `account/rateLimits/read` always queries the native ChatGPT backend, never a
                // custom/routed endpoint: drop it once the session is known to be routed.
                if self.usage_route == UsageRouteState::Routed {
                    return;
                }
                // A failed or timed-out read changes nothing (no status field yet, lane C C5-17).
                if let Some(read) = read {
                    self.usage.on_read(generation, *read);
                    self.report_usage();
                }
            }
            Internal::UsageRoute { route } => match route {
                Some(crate::probe::UsageRoute::Native) => {
                    self.usage_route = UsageRouteState::Native;
                    self.report_usage();
                }
                Some(crate::probe::UsageRoute::Routed(named)) => {
                    // Discard any pre-route sign-in reading (from `account/rateLimits/read` or
                    // startup updates) before advertising the routed state; live post-turn
                    // `account/rateLimits/updated` notifications from the routed endpoint's own
                    // response headers can then populate windows cleanly without leaking the
                    // local sign-in's limits.
                    self.usage.clear();
                    self.usage_route = UsageRouteState::Routed;
                    let instance = goat2_contracts::ProviderInstanceId::new(self.instance.clone());
                    self.emit(EngineEvent::ProviderUsageRouted {
                        usage: goat2_usage::codex::usage::unavailable_snapshot(
                            &instance,
                            crate::items::rfc3339_ms(now_ms()),
                            Some(format!(
                                "Routed through {named}: the Codex sign-in's own limits do not apply"
                            )),
                        ),
                    });
                }
                None => {
                    // Whether the sign-in's limits gate this session is unknown: what the host
                    // held is replaced, so no banner shows limits that may not apply.
                    self.usage_route = UsageRouteState::Unread;
                    let instance = goat2_contracts::ProviderInstanceId::new(self.instance.clone());
                    self.emit(EngineEvent::ProviderUsage {
                        usage: goat2_usage::codex::usage::unavailable_snapshot(
                            &instance,
                            crate::items::rfc3339_ms(now_ms()),
                            Some(
                                "Codex configuration unreadable: the sign-in's limits may not apply"
                                    .to_owned(),
                            ),
                        ),
                    });
                }
            },
            Internal::AdoptAnswered {
                attempt,
                ticket,
                result,
            } => self.on_adopt_answer(attempt, ticket, result).await,
            Internal::StatusRead { status_gen, quiet } => {
                // Codex reports the thread quiet and nothing newer arrived since the read: the
                // turn the start waits for no longer runs (a stale list entry).
                let waiting = matches!(
                    &self.dispatch,
                    Some(Dispatch {
                        phase: DispatchPhase::Guarding {
                            refused_steer: Some(_),
                            ..
                        },
                        ..
                    })
                );
                if !waiting {
                    return;
                }
                if quiet == Some(true) && status_gen == self.status_gen {
                    self.thread_active = false;
                    self.resume_busy = false;
                    self.native_running = None;
                    self.advance_dispatch().await;
                    return;
                }
                // A read that failed or did not answer counts; one that answered resets the count.
                // Codex that cannot report its thread at all for that long gets the start
                // declined: nothing was sent, so the input waits for the person (review r2 P1).
                let mut give_up = false;
                if let Some(Dispatch {
                    phase: DispatchPhase::Guarding { failed_reads, .. },
                    ..
                }) = self.dispatch.as_mut()
                {
                    if quiet.is_none() {
                        *failed_reads += 1;
                        give_up = *failed_reads >= FOREIGN_TURN_READ_FAILURES;
                    } else {
                        *failed_reads = 0;
                    }
                }
                if give_up {
                    self.finish_dispatch(TurnStartResult::Declined {
                        reason: "Codex is running a turn GOAT did not start and could not report whether it is still running, so this message was not sent. Send it again.".into(),
                    });
                }
            }
            Internal::GoalPaused { goal } => {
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
            Internal::SteerAnswered { steer, result } => {
                let Some(mut waiting) = self.steers.remove(&steer) else {
                    return;
                };
                let answer = match result {
                    Ok(value) => {
                        if value
                            .get("turnId")
                            .and_then(Value::as_str)
                            .is_some_and(|id| !id.is_empty())
                        {
                            SteerResult::Accepted
                        } else {
                            // Codex accepted something GOAT cannot confirm (v1 treats it as maybe-taken).
                            self.decode_failure("turn/steer answered without a turnId")
                                .await;
                            SteerResult::Unknown {
                                reason: "Codex answered the steer with a body GOAT cannot read"
                                    .into(),
                            }
                        }
                    }
                    Err(CallError::Rpc(error)) => SteerResult::Declined {
                        reason: error.message,
                    },
                    Err(error) => SteerResult::Unknown {
                        reason: error.to_string(),
                    },
                };
                let accepted = matches!(answer, SteerResult::Accepted);
                if let Some(reply) = waiting.reply.take() {
                    let _ = reply.send(answer);
                }
                if accepted
                    && let Some(cid) = waiting.inputs.first().map(|i| i.input_id.to_string())
                {
                    let input_ids: Vec<InputId> =
                        waiting.inputs.iter().map(|i| i.input_id.clone()).collect();
                    let completed_now =
                        if let Some(owned) = self.owned.as_mut().filter(|o| {
                            o.host_turn == waiting.turn_id || o.turn_id == waiting.turn_id
                        }) {
                            if owned.consumed_client_ids.remove(&cid) {
                                Some((owned.host_turn.clone(), input_ids))
                            } else {
                                owned.accepted_steers.insert(cid, input_ids);
                                None
                            }
                        } else {
                            None
                        };
                    if let Some((turn_id, input_ids)) = completed_now {
                        self.emit(EngineEvent::SteerUpdated {
                            turn_id,
                            input_ids,
                            status: SteerStatus::Completed,
                        });
                    }
                }
                if let Some(host_turn) = self
                    .owned
                    .as_ref()
                    .filter(|o| o.pending_finish.is_some())
                    .map(|o| o.host_turn.clone())
                    && !self
                        .steers
                        .values()
                        .any(|s| s.start_deadline.is_none() && s.turn_id == host_turn)
                    && let Some(owned) = self.owned.take()
                    && let Some(outcome) = owned.pending_finish
                {
                    self.cancel_unread_steers(&host_turn, owned.accepted_steers);
                    self.decline_waiting_steers(&host_turn);
                    self.last_finished_host_turn = Some(host_turn.clone());
                    self.emit(EngineEvent::TurnFinished {
                        turn_id: host_turn,
                        outcome,
                    });
                    self.after_quiet().await;
                }
            }
        }
    }
}
