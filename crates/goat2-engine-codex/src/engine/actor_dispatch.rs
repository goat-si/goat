//! Starting turns: goal control, the dispatch state machine, `turn/start`, compaction and steers.

use std::ops::Range;

use goat2_engine_api::CodexGoalCommand;

use super::*;

impl Dispatch {
    fn is_persistence_resume(&self) -> bool {
        self.inputs
            .iter()
            .any(|input| goat2_engine_api::persistence_resume_id(&input.input_id).is_some())
    }
}

/// The mode's sandbox with the thread's extra folders writable.
pub(super) fn sandbox_policy(mut policy: Value, extra_roots: &[String]) -> Value {
    if policy["type"] == "workspaceWrite" && !extra_roots.is_empty() {
        policy["writableRoots"] = json!(extra_roots);
    }
    policy
}

/// `items` with the skills the author names in `inputs`, as the host handed them over.
fn with_native_skills(
    mut items: Vec<UserInput>,
    inputs: &[EngineInput],
) -> Result<Vec<UserInput>, String> {
    items.extend(attachments::native_skill_items(inputs)?);
    Ok(items)
}

/// The goal command that opens `input`, and where its author's words stand in the text. A command
/// nobody vouches for is an ordinary message, and what the host added after one is no part of it.
fn goal_command(input: &EngineInput) -> Option<(CodexGoalCommand<'_>, Range<usize>)> {
    let range = input.verified_authored_range().ok().flatten()?;
    if !input.text[..range.start].trim().is_empty() {
        return None;
    }
    let command = goat2_engine_api::codex_goal_command(&input.text[range.clone()])?;
    Some((command, range))
}

impl Actor {
    pub(super) async fn start_turn(
        &mut self,
        inputs: Vec<EngineInput>,
        settings: TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
        reply: oneshot::Sender<TurnStartResult>,
    ) {
        self.subagents
            .set_default_model(&settings.model_selection.model);
        if self.owned.is_some() || self.dispatch.is_some() {
            let _ = reply.send(TurnStartResult::Declined {
                reason: "a turn is already running in this thread".into(),
            });
            return;
        }
        let goal_control = if inputs.len() == 1 && inputs[0].attachments.is_empty() {
            match goal_command(&inputs[0]).map(|(command, _)| command) {
                Some(CodexGoalCommand::Show) => Some(GoalControl::Show),
                Some(CodexGoalCommand::Pause) => Some(GoalControl::Pause),
                Some(CodexGoalCommand::Clear) => Some(GoalControl::Clear),
                Some(CodexGoalCommand::Resume) => Some(GoalControl::Resume),
                Some(CodexGoalCommand::Set(objective)) => {
                    let length = objective.chars().count();
                    if length > 4000 {
                        let _ = reply.send(TurnStartResult::Declined { reason: format!("The goal objective is {length} characters; Codex supports at most 4000. Shorten it and send /goal again. The current goal was not changed.") });
                        return;
                    }
                    Some(GoalControl::SetPaused)
                }
                _ => None,
            }
        } else {
            None
        };
        if goal_control.is_some() {
            self.goal_revision = self.goal_revision.wrapping_add(1);
        }
        if goal_control.is_some_and(|command| !matches!(command, GoalControl::Show))
            && (self.goal_activating || self.goal_pausing > 0)
        {
            let _ = reply.send(TurnStartResult::Declined {
                reason: "The previous goal is still settling; send /goal again when it finishes."
                    .into(),
            });
            return;
        }
        let mut codex_inputs = inputs.clone();
        if matches!(goal_control, Some(GoalControl::SetPaused)) {
            let Some((CodexGoalCommand::Set(objective), typed)) = goal_command(&inputs[0]) else {
                unreachable!()
            };
            let task = format!(
                "This thread's goal is already set. Do not call create_goal. Start working on it now: {objective}"
            );
            let input = &mut codex_inputs[0];
            input.authored_range = Some(typed.start..typed.start + task.len());
            input.text.replace_range(typed, &task);
            input.authored_text = Some(task);
        }
        let input = match attachments::codex_input(
            &self.spec_thread,
            &codex_inputs,
            self.options.attachment_resolver.as_ref(),
        )
        .and_then(|items| with_native_skills(items, &inputs))
        {
            Ok(input) => input,
            Err(reason) => {
                let _ = reply.send(TurnStartResult::Declined { reason });
                return;
            }
        };
        let input = if matches!(goal_control, Some(GoalControl::Resume)) {
            Vec::new()
        } else {
            input
        };
        // A confined session stays approval-required whatever the host's turn settings say.
        let mut settings = settings;
        if self.bot_api_confined {
            settings.runtime_mode = RuntimeMode::ApprovalRequired;
            settings.interaction_mode = goat2_contracts::ProviderInteractionMode::Default;
        }
        self.change_runtime_mode(&settings.runtime_mode);
        self.configured_settings = Some(ActiveTurnSettings::from_selection(
            &settings.model_selection,
        ));
        self.next_attempt += 1;
        if inputs.len() != 1
            && inputs.iter().any(|input| {
                matches!(
                    input.kind,
                    goat2_engine_api::EngineInputKind::Compact { .. }
                )
            })
        {
            let _ = reply.send(TurnStartResult::Declined {
                reason: "Context compaction must run as a separate turn.".into(),
            });
            return;
        }
        let compact_args = match inputs.as_slice() {
            [input] => match &input.kind {
                goat2_engine_api::EngineInputKind::Compact { instructions } => {
                    Some(instructions.as_str())
                }
                goat2_engine_api::EngineInputKind::Prompt => None,
            },
            _ => None,
        };
        if compact_args.is_some_and(|args| !args.is_empty()) {
            let _ = reply.send(TurnStartResult::Declined {
                reason: "Codex compaction does not support additional instructions.".into(),
            });
            return;
        }
        let compact = compact_args.is_some();
        self.dispatch = Some(Dispatch {
            attempt: self.next_attempt,
            inputs,
            compact,
            goal_mutated: false,
            activate_goal: matches!(
                goal_control,
                Some(GoalControl::SetPaused | GoalControl::Resume)
            ),
            input,
            settings,
            reply: Some(reply),
            gate,
            phase: if let Some(command) = goal_control {
                DispatchPhase::GoalRead { command }
            } else {
                DispatchPhase::Guarding {
                    listed: false,
                    quiet_wait: None,
                    refused_steer: None,
                    recheck: None,
                    failed_reads: 0,
                }
            },
        });
        if goal_control.is_some() {
            self.spawn_goal_control(false);
            return;
        }
        self.advance_dispatch().await;
    }

    pub(super) fn spawn_goal_control(&mut self, mutation: bool) {
        let Some(dispatch) = &mut self.dispatch else {
            return;
        };
        if mutation {
            dispatch.goal_mutated = true;
        }
        let command = match dispatch.phase {
            DispatchPhase::GoalRead { command } | DispatchPhase::GoalMutation { command } => {
                command
            }
            _ => return,
        };
        let attempt = dispatch.attempt;
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread = self.codex_thread.clone();
        let objective = (dispatch.inputs.first()).and_then(|input| match goal_command(input) {
            Some((CodexGoalCommand::Set(text), _)) => Some(text.to_owned()),
            _ => None,
        });
        tokio::spawn(async move {
            // P0-01.8: ungated on purpose. GOAT's context (frozen <goat_memory>) goes out only as turn/start additionalContext, under the send gate;
            // goal get/set/clear carry only the goal's status and the person's objective.
            let (method, params) = if !mutation {
                ("thread/goal/get", json!({"threadId": thread}))
            } else {
                match command {
                    GoalControl::Clear => ("thread/goal/clear", json!({"threadId": thread})),
                    GoalControl::Pause => (
                        "thread/goal/set",
                        json!({"threadId": thread, "status": "paused"}),
                    ),
                    GoalControl::SetClear => ("thread/goal/clear", json!({"threadId": thread})),
                    GoalControl::SetPaused => (
                        "thread/goal/set",
                        json!({"threadId": thread, "objective": objective, "status": "paused"}),
                    ),
                    GoalControl::Resume => return,
                    GoalControl::Show => return,
                }
            };
            let result = conn.request_value(method, &params).await;
            let _ = internal.send(Internal::GoalControlAnswer {
                attempt,
                mutation,
                result,
            });
        });
    }

    pub(super) fn complete_goal_control(&mut self, text: String) {
        let Some(dispatch) = self.dispatch.as_ref() else {
            return;
        };
        let settings = dispatch.settings.clone();
        let input_id = &dispatch
            .inputs
            .first()
            .expect("goal command input")
            .input_id;
        let turn = format!("goal:{input_id}");
        if let Some(run_id) = settings.run_id.clone() {
            self.emit(EngineEvent::TurnStarted {
                run_id,
                turn: EngineTurnRef {
                    driver: EngineDriver::Codex,
                    id: turn.clone(),
                },
            });
        }
        let now = goat2_engine_api::now_rfc3339();
        let item_id = format!("goal-message:{input_id}");
        self.emit(EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            locator: None,
            item: Box::new(TurnItem {
                id: ItemId::new(&item_id),
                thread_id: self.spec_thread.clone(),
                run_id: settings.run_id,
                provider_thread_id: Some(self.codex_thread.clone()),
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 0,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some(now.clone()),
                completed_at: Some(now.clone()),
                updated_at: now,
                body: TurnItemBody::AssistantMessage {
                    phase: None,
                    delivery: None,
                    message_id: goat2_contracts::MessageId::new(&item_id),
                    text,
                    attachments: None,
                    streaming: false,
                },
            }),
        });
        self.emit(EngineEvent::TurnFinished {
            turn_id: turn.clone(),
            outcome: TurnOutcome::Done,
        });
        self.finish_dispatch(TurnStartResult::Accepted { turn_id: turn });
    }

    /// v1 CodexAdapterV2.ts:6716-6741 releases the hold when activation fails; make the failure
    /// visible in the run as well.
    pub(super) fn goal_activation_failure_notice(&self) {
        let Some(owned) = &self.owned else { return };
        if owned.interrupting {
            return;
        }
        let turn = owned.host_turn.clone();
        let item_id = format!("{turn}-goal-activation-failed");
        let now = goat2_engine_api::now_rfc3339();
        self.emit(EngineEvent::ItemCompleted {
            turn_id: turn,
            locator: None,
            item: Box::new(TurnItem {
                id: ItemId::new(&item_id),
                thread_id: self.spec_thread.clone(),
                run_id: owned.run_id.clone(),
                provider_thread_id: Some(self.codex_thread.clone()),
                provider_turn_id: Some(owned.turn_id.clone()),
                native_item_ref: None,
                parent_item_id: None,
                ordinal: owned.ordinal,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some(now.clone()),
                completed_at: Some(now.clone()),
                updated_at: now,
                body: TurnItemBody::AssistantMessage {
                    phase: None,
                    delivery: None,
                    message_id: goat2_contracts::MessageId::new(&item_id),
                    text:
                        "Could not activate the goal. Its status may need checking before resuming."
                            .into(),
                    attachments: None,
                    streaming: false,
                },
            }),
        });
    }

    pub(super) fn emit_start_hold(&mut self, hold: Option<goat2_contracts::RunStartHold>) {
        if self.start_hold == hold {
            return;
        }
        let Some(run_id) = hold
            .as_ref()
            .map(|h| h.run_id.clone())
            .or_else(|| self.start_hold.as_ref().map(|h| h.run_id.clone()))
            .or_else(|| {
                self.dispatch
                    .as_ref()
                    .and_then(|d| d.settings.run_id.clone())
            })
        else {
            self.start_hold = hold;
            return;
        };
        self.start_hold = hold.clone();
        self.emit(EngineEvent::StartHoldChanged { run_id, hold });
    }

    pub(super) fn clear_start_hold(&mut self) {
        self.emit_start_hold(None);
    }

    /// v1 CodexTurnStartGuard.ts:77-105 classify + 113-172 dispatch, for a start (not a steer).
    pub(super) async fn advance_dispatch(&mut self) {
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        let run_id = dispatch.settings.run_id.clone();
        let compact = dispatch.compact;
        let DispatchPhase::Guarding {
            listed,
            quiet_wait,
            refused_steer,
            recheck,
            ..
        } = &mut dispatch.phase
        else {
            return;
        };
        let busy_turn = self.native_running.clone();
        // A wait for a turn that no longer runs is over. Left in place it ran out with nothing to
        // end it, and the actor's timer was due again at once, forever. A second stopped turn in its
        // place gets what is left of the ten seconds.
        let waited_until = match quiet_wait {
            Some((turn, at)) if busy_turn.as_deref() != Some(turn.as_str()) => {
                let at = *at;
                *quiet_wait = None;
                Some(at)
            }
            _ => None,
        };
        if !self.thread_active && busy_turn.is_none() && !self.resume_busy {
            self.clear_start_hold();
            if compact {
                self.send_compact_start();
            } else {
                self.send_turn_start();
            }
            return;
        }
        match busy_turn {
            Some(turn) if self.stopped_turns.contains(&turn) => {
                if let Some((_, at)) = quiet_wait {
                    if Instant::now() >= *at {
                        self.finish_dispatch(TurnStartResult::Declined {
                            reason: "A turn GOAT already stopped is still running in Codex and did not stop within 10 seconds, so this message was not sent. Stop the thread and send it again.".into(),
                        });
                    } else if let Some(run_id) = run_id {
                        self.emit_start_hold(Some(goat2_contracts::RunStartHold {
                            run_id,
                            reason: goat2_contracts::RunStartHoldReason::RestartSurvivor,
                            native_turn_id: Some(turn),
                        }));
                    }
                    return;
                }
                let until =
                    waited_until.unwrap_or_else(|| Instant::now() + self.options.stop_grace);
                *quiet_wait = Some((turn.clone(), until));
                self.spawn_interrupt(&turn);
                if let Some(run_id) = run_id {
                    self.emit_start_hold(Some(goat2_contracts::RunStartHold {
                        run_id,
                        reason: goat2_contracts::RunStartHoldReason::RestartSurvivor,
                        native_turn_id: Some(turn),
                    }));
                }
            }
            // Codex refused this start as a steer into that turn: wait for it to end (owner
            // 2026-12-04: the input waits instead of failing the run). A GOAT stop interrupts it.
            Some(turn) if refused_steer.as_deref() == Some(turn.as_str()) => {
                recheck.get_or_insert_with(|| Instant::now() + self.options.foreign_turn_recheck);
                if let Some(run_id) = run_id {
                    self.emit_start_hold(Some(goat2_contracts::RunStartHold {
                        run_id,
                        reason: goat2_contracts::RunStartHoldReason::UnownedTurn,
                        native_turn_id: Some(turn),
                    }));
                }
            }
            // A compaction cannot go into a running turn: it waits for the turn to end.
            Some(turn) if compact => {
                *refused_steer = Some(turn.clone());
                recheck.get_or_insert_with(|| Instant::now() + self.options.foreign_turn_recheck);
                if let Some(run_id) = run_id {
                    self.emit_start_hold(Some(goat2_contracts::RunStartHold {
                        run_id,
                        reason: goat2_contracts::RunStartHoldReason::UnownedTurn,
                        native_turn_id: Some(turn),
                    }));
                }
            }
            Some(_) if dispatch.activate_goal => {
                self.finish_dispatch(TurnStartResult::RefusedUnowned {
                    reason: "Codex is still running a turn; send /goal again when it ends.".into(),
                });
            }
            // A steer cannot set or clear the previous effort.
            Some(_)
                if dispatch
                    .settings
                    .model_selection
                    .persistence_mode()
                    .is_some() =>
            {
                self.finish_dispatch(TurnStartResult::RefusedUnowned {
                    reason: "Wait for the running turn to finish before changing persistence mode."
                        .into(),
                });
            }
            // `turn/steer` carries no model, effort, or service_tier fields, so do not adopt a
            // running turn when the new start changes those settings relative to the previous turn.
            Some(_)
                if self.last_turn_settings.as_ref().is_some_and(|prev| {
                    *prev != ActiveTurnSettings::from_selection(&dispatch.settings.model_selection)
                }) =>
            {
                self.finish_dispatch(TurnStartResult::RefusedUnowned {
                    reason: "Wait for the running turn to finish before changing model, effort, or service tier."
                        .into(),
                });
            }
            // v1 CodexTurnStartGuard.ts:139-213: an ordinary start onto a turn GOAT never owned is
            // sent into it as a steer, and the run adopts that turn.
            Some(turn) => {
                self.clear_start_hold();
                self.send_adopting_steer(turn);
            }
            None if !*listed => {
                *listed = true;
                self.spawn_turns_list();
            }
            None => {
                self.finish_dispatch(TurnStartResult::RefusedUnowned {
                    reason: "Codex is running a turn on this conversation that GOAT did not start, so this could not start. Try again when that turn ends.".into(),
                });
            }
        }
    }

    pub(super) fn finish_dispatch(&mut self, result: TurnStartResult) {
        self.clear_start_hold();
        let result = if self.dispatch.as_ref().is_some_and(|d| d.goal_mutated) {
            match result {
                TurnStartResult::Declined { reason }
                | TurnStartResult::RefusedUnowned { reason } => TurnStartResult::Unknown {
                    reason: format!("{reason} (the goal may already have changed)"),
                },
                other => other,
            }
        } else {
            result
        };
        // A start that ran nothing (refused or declined) leaves no turn for a pending stop.
        if std::mem::take(&mut self.interrupt_pending)
            && self.owned.is_none()
            && matches!(
                result,
                TurnStartResult::Declined { .. } | TurnStartResult::RefusedUnowned { .. }
            )
        {
            self.stop_deadline = None;
        }
        if let Some(mut dispatch) = self.dispatch.take()
            && let Some(reply) = dispatch.reply.take()
        {
            let adopted = match &result {
                TurnStartResult::Accepted { turn_id } => Some(turn_id.clone()),
                _ => None,
            };
            let _ = reply.send(result);
            self.stop_deferred_late_turns(adopted.as_deref());
        } else {
            self.stop_deferred_late_turns(None);
        }
        if !self.goal_activating {
            self.flush_goal();
        }
        self.interrupt_pending = false;
    }

    /// v1 listedRunningTurn (CodexTurnStartGuard.ts:58-73): newest turns, 5 s bound.
    pub(super) fn spawn_turns_list(&self) {
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread = self.codex_thread.clone();
        let limit = self.options.guard_list_timeout;
        let status_gen = self.status_gen;
        tokio::spawn(async move {
            let params = ThreadTurnsListParams::recent(&thread);
            let call = conn.request_value(methods::THREAD_TURNS_LIST, &params);
            let result =
                tokio::time::timeout(limit, call)
                    .await
                    .unwrap_or(Err(CallError::Deadline {
                        method: methods::THREAD_TURNS_LIST.into(),
                    }));
            let _ = internal.send(Internal::TurnsListed { status_gen, result });
        });
    }

    /// thread/read, bounded like the guard's list, for a start that waits behind a refused steer.
    pub(super) fn spawn_status_read(&self) {
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread = self.codex_thread.clone();
        let limit = self.options.guard_list_timeout;
        let status_gen = self.status_gen;
        tokio::spawn(async move {
            let params = json!({ "threadId": thread, "includeTurns": false });
            let call = conn.request_value(methods::THREAD_READ, &params);
            let quiet = tokio::time::timeout(limit, call)
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|v| {
                    v.pointer("/thread/status/type")
                        .and_then(Value::as_str)
                        .map(|t| matches!(t, "idle" | "notLoaded" | "systemError"))
                });
            let _ = internal.send(Internal::StatusRead { status_gen, quiet });
        });
    }

    /// The thread is free: read the reasoning-summary setting for this start, then send it
    /// (v1 reads it once the start is admitted, CodexAdapterV2.ts:6597-6606; a failed read
    /// leaves the setting unset).
    pub(super) fn send_turn_start(&mut self) {
        self.clear_start_hold();
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        dispatch.phase = DispatchPhase::Configuring;
        let attempt = dispatch.attempt;
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let cwd = self.cwd.clone();
        let mut goal_ready = dispatch
            .is_persistence_resume()
            .then(|| self.goal_knowledge.subscribe());
        let selection = &dispatch.settings.model_selection;
        let check_persistence = selection.persistence_mode() == Some(true);
        let ticket = self.rejected.credential_ticket(&self.instance);
        let wants_audio = ticket.is_some() && attachments::has_audio_candidate(&dispatch.inputs);
        let cached_audio = self.audio.cached(ticket, &selection.model);
        let check_audio = wants_audio && (check_persistence || cached_audio.is_none());
        let model = selection.model.clone();
        let redact = self.redact.clone();
        let limit = self.options.guard_list_timeout;
        tokio::spawn(async move {
            let reply = conn
                .request_value(
                    methods::CONFIG_READ,
                    &json!({ "cwd": cwd, "includeLayers": false }),
                )
                .await
                .ok();
            let summary = reply.as_ref().and_then(|v| {
                v.pointer("/config/model_reasoning_summary")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
            let native_code_mode = reply.as_ref().and_then(extract_codex_native_code_mode);
            let (supported, audio_supported) = crate::probe::model_turn_capabilities(
                &conn,
                &redact,
                &model,
                Instant::now() + limit,
                check_persistence,
                check_audio,
            )
            .await;
            if supported
                && let Some(ready) = &mut goal_ready
                && ready
                    .wait_for(|state| *state != GoalKnowledge::Pending)
                    .await
                    .is_err()
            {
                return; // The session ended.
            }
            let _ = internal.send(Internal::ConfigRead {
                ticket,
                audio_supported: if check_audio {
                    audio_supported
                } else {
                    cached_audio.filter(|_| wants_audio)
                },
                attempt,
                supported,
                summary,
                native_code_mode,
            });
        });
    }

    pub(super) fn send_compact_start(&mut self) {
        self.clear_start_hold();
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        dispatch.phase = DispatchPhase::Sending;
        let attempt = dispatch.attempt;
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread = self.codex_thread.clone();
        let rejected = Arc::clone(&self.rejected);
        tokio::spawn(async move {
            let ticket = rejected.ticket();
            // P0-01.8: ungated on purpose. GOAT's context (frozen <goat_memory>) goes out only as turn/start additionalContext, under the send gate;
            // compaction carries only the thread id.
            let result = conn
                .request_value("thread/compact/start", &json!({"threadId": thread}))
                .await;
            let _ = internal.send(Internal::CompactAnswered {
                attempt,
                ticket,
                result,
            });
        });
    }

    pub(super) fn send_configured_turn_start(
        &mut self,
        attempt: u64,
        summary: Option<String>,
        audio_supported: Option<bool>,
    ) {
        let goal_busy = self.persistence_goal_busy();
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        if dispatch.attempt != attempt || !matches!(dispatch.phase, DispatchPhase::Configuring) {
            return;
        }
        // The native goal may have changed while the host was admitting the
        // continuation or while this connection was reading its catalog.
        if dispatch.is_persistence_resume()
            && (dispatch.settings.model_selection.persistence_mode() != Some(true) || goal_busy)
        {
            self.finish_dispatch(TurnStartResult::Declined {
                reason:
                    "Cannot resume until persistence mode is on and the goal is confirmed inactive."
                        .into(),
            });
            return;
        }
        dispatch.phase = DispatchPhase::Sending;
        let settings = &dispatch.settings;
        let selection = &settings.model_selection;
        let defaults =
            runtime::turn_defaults(settings.runtime_mode.clone(), &settings.interaction_mode);
        let effort = runtime::reasoning_effort(selection);
        let client_id = dispatch.inputs.first().map(|i| i.input_id.to_string());
        // A foreign turn can still be adopted during configuration. Never put
        // native audio into the dispatch shared with the adopting steer.
        let mut input = dispatch.input.clone();
        if audio_supported == Some(true)
            && let Err(reason) = attachments::append_codex_audio_inputs(
                &self.spec_thread,
                &dispatch.inputs,
                self.options.attachment_resolver.as_ref(),
                &mut input,
            )
        {
            self.finish_dispatch(TurnStartResult::Declined { reason });
            return;
        }
        let mut params = turn_start_params(
            &self.codex_thread,
            input,
            client_id.as_deref(),
            Some(&selection.model),
            effort.as_deref(),
        );
        params.client_turn_id = settings
            .run_id
            .as_ref()
            .map(|id| id.as_str().trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        params.cwd = Some(PathBuf::from(&self.cwd));
        params.approval_policy = Some(defaults.approval_policy);
        params.approvals_reviewer = Some(defaults.approvals_reviewer.to_string());
        params.sandbox_policy = Some(sandbox_policy(
            defaults.sandbox_policy,
            &self.additional_workspace_roots,
        ));
        params.summary = Some(summary.unwrap_or_else(|| "auto".into()));
        params.service_tier = runtime::service_tier(selection);
        params.collaboration_mode = Some(runtime::collaboration_mode(
            &selection.model,
            effort.as_deref(),
            &settings.interaction_mode,
        ));
        params.additional_context = self.context.clone();
        let attempt = dispatch.attempt;
        let gate = dispatch.gate.clone();
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let rejected = Arc::clone(&self.rejected);
        tokio::spawn(async move {
            // The ticket is taken in the task that writes turn/start, right before it is handed
            // to the writer (API-key final review P2: not when the task was scheduled). The send
            // gate's wait (P0-01.8) can sit between the ticket and the write; that only widens
            // the window a credential change must miss, so a counted turn stays a true reading.
            // Across sessions the ticket order can differ slightly from the order Codex reads the
            // writes. That cannot misjudge a turn: a turn counts only if no credential change
            // overlapped it, so two counted turns ran on the same credentials and either one's
            // result is a true reading of them.
            let ticket = rejected.ticket();
            // P0-01.8: the transport's writer takes the gate's permit right before the write.
            let result = conn
                .request_value_gated(methods::TURN_START, &params, gate)
                .await;
            let _ = internal.send(Internal::TurnStartAnswered {
                attempt,
                ticket,
                result,
            });
        });
    }

    fn steer_settings_mismatch(&self) -> Option<String> {
        let owned = self.owned.as_ref()?;
        let configured = self.configured_settings.as_ref()?;
        if self.turn_settings_in_flight > 0 {
            return Some(
                "Codex has not answered a settings change of this turn yet, so this message must wait for the next turn.".into(),
            );
        }
        let active = owned
            .active_settings
            .as_ref()
            .filter(|_| !owned.settings_unknown);
        if active.is_none() && !owned.settings_unknown {
            return None;
        }
        (active != Some(configured)).then(|| {
            format!(
                "Active turn settings ({}) differ from requested settings ({}); turn/steer cannot change model, effort, or service tier, so this message must wait for the next turn.",
                active.map_or_else(|| "unknown".into(), ActiveTurnSettings::summary),
                configured.summary(),
            )
        })
    }

    pub(super) fn steer(
        &mut self,
        turn_id: String,
        inputs: Vec<EngineInput>,
        reply: oneshot::Sender<SteerResult>,
    ) {
        if inputs.iter().any(|input| {
            matches!(
                input.kind,
                goat2_engine_api::EngineInputKind::Compact { .. }
            )
        }) {
            let _ = reply.send(SteerResult::Declined {
                reason: "Context compaction must run as a separate turn.".into(),
            });
            return;
        }
        match &self.owned {
            Some(owned)
                if (owned.turn_id == turn_id || owned.host_turn == turn_id)
                    && (owned.interrupting || owned.pending_finish.is_some()) =>
            {
                let _ = reply.send(SteerResult::Declined {
                    reason: format!("turn {turn_id} is stopping"),
                });
                return;
            }
            // The run's turn id reaches its current Codex turn (a goal continuation included).
            Some(owned) if owned.turn_id == turn_id || owned.host_turn == turn_id => {
                if let Some(reason) = self.steer_settings_mismatch() {
                    let _ = reply.send(SteerResult::Declined { reason });
                    return;
                }
            }
            Some(_) => {
                let _ = reply.send(SteerResult::RefusedUnowned {
                    reason: format!("turn {turn_id} is not the turn GOAT is running"),
                });
                return;
            }
            None if self.native_running.as_deref() == Some(turn_id.as_str()) => {
                let _ = reply.send(SteerResult::RefusedUnowned {
                    reason: "Codex is running a turn GOAT did not start".into(),
                });
                return;
            }
            None => {
                let _ = reply.send(SteerResult::Declined {
                    reason: format!("turn {turn_id} is not active and cannot be steered"),
                });
                return;
            }
        }
        let mut input = match attachments::codex_input(
            &self.spec_thread,
            &inputs,
            self.options.attachment_resolver.as_ref(),
        )
        .and_then(|items| with_native_skills(items, &inputs))
        {
            Ok(input) => input,
            Err(reason) => {
                let _ = reply.send(SteerResult::Declined { reason });
                return;
            }
        };
        let warm = match self.prepare_steer_audio(&inputs, &mut input) {
            Ok(warm) => warm,
            Err(reason) => {
                let _ = reply.send(SteerResult::Declined { reason });
                return;
            }
        };
        self.next_steer += 1;
        let id = self.next_steer;
        let (started, turn_id) = match self.owned.as_ref() {
            Some(o) => (o.started, o.host_turn.clone()),
            None => (false, turn_id),
        };
        self.steers.insert(
            id,
            WaitingSteer {
                turn_id,
                inputs,
                input,
                reply: Some(reply),
                start_deadline: (!started).then(|| Instant::now() + self.options.steer_start_wait),
            },
        );
        if started {
            self.send_steer_with_warm(id, warm);
        } else if let Some((ticket, model)) = warm {
            self.warm_audio(ticket, model);
        }
    }

    pub(super) fn send_steer(&mut self, id: u64) {
        self.send_steer_with_warm(id, None);
    }

    fn send_steer_with_warm(&mut self, id: u64, warm: Option<(u64, String)>) {
        if let Some(reason) = self.steer_settings_mismatch() {
            if let Some(mut steer) = self.steers.remove(&id)
                && let Some(reply) = steer.reply.take()
            {
                let _ = reply.send(SteerResult::Declined { reason });
            }
            return;
        }
        let Some(steer) = self.steers.get_mut(&id) else {
            if let Some((ticket, model)) = warm {
                self.warm_audio(ticket, model);
            }
            return;
        };
        steer.start_deadline = None;
        let client_id = steer.inputs.first().map(|i| i.input_id.to_string());
        // Kept by the run's turn id: it goes into the run's current Codex turn.
        let expected = match &self.owned {
            Some(o) if o.host_turn == steer.turn_id => o.turn_id.as_str(),
            _ => steer.turn_id.as_str(),
        };
        let params = turn_steer_params(
            &self.codex_thread,
            expected,
            steer.input.clone(),
            client_id.as_deref(),
        );
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let warm = warm.map(|(ticket, model)| {
            (
                ticket,
                model,
                self.redact.clone(),
                Instant::now() + self.options.guard_list_timeout,
            )
        });
        tokio::spawn(async move {
            // P0-01.8: ungated on purpose. GOAT's context (frozen <goat_memory>) goes out only as turn/start additionalContext, under the send gate;
            // turn/steer has no additionalContext and carries only the steer's own input.
            // Poll the steer RPC first in tokio::join! so Connection::call_inner enqueues
            // turn/steer onto the writer channel before any background model/list warm frame.
            let steer_fut = async {
                let result = conn.request_value(methods::TURN_STEER, &params).await;
                let _ = internal.send(Internal::SteerAnswered { steer: id, result });
            };
            let warm_fut = async {
                if let Some((ticket, model, redact, deadline)) = warm {
                    let supported =
                        crate::probe::supports_audio_input(&conn, &redact, &model, deadline).await;
                    let _ = internal.send(Internal::AudioSupportCached {
                        ticket,
                        model,
                        supported,
                    });
                }
            };
            tokio::join!(steer_fut, warm_fut);
        });
    }
}
