//! `ClaudeSession` turn start and its `EngineSession` implementation.

use super::flag_settings::FlagSettingsError;
use super::*;

impl ClaudeSession {
    /// Stage an inline context handoff to be consumed by the next ordinary user prompt (deferred
    /// past slash commands and provider wake-up turns).
    pub fn stage_inline_handoff(&self, handoff: String) {
        if let Ok(mut state) = self.inner.state.lock() {
            state.deferred.stage_inline_handoff(handoff);
        }
    }

    /// Stage missed image attachments to be re-attached on the next ordinary user prompt
    /// (deferred past slash commands and provider wake-up turns).
    pub fn stage_missed_images(&self, images: impl IntoIterator<Item = ChatAttachment>) {
        if let Ok(mut state) = self.inner.state.lock() {
            state.deferred.stage_missed_images(images);
        }
    }

    /// True when an inline handoff or missed image attachment is still waiting for an ordinary
    /// user prompt.
    pub fn has_pending_deferred_context(&self) -> bool {
        self.inner
            .state
            .lock()
            .is_ok_and(|state| !state.deferred.is_empty())
    }

    /// [EngineSession::start_turn]; with a gate (P0-01.8, [EngineSession::start_turn_gated]) the
    /// user frame, which carries the turn's memory (recall, brief notes), is written only under a
    /// permit of it. A refusal writes nothing and the turn is Declined(SEND_REFUSED), never
    /// retried here. A reopen this turn needs is checked against the session's own gate.
    pub(super) async fn start_turn_with(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let inner = &self.inner;
        let _gate = inner.stop_gate.lock().await;
        {
            let Ok(state) = inner.state.lock() else {
                return TurnStartResult::Declined {
                    reason: "Claude session state is unavailable".into(),
                };
            };
            if state.exited || state.shutting_down {
                return TurnStartResult::Declined {
                    reason: "Claude is not running".into(),
                };
            }
            if state.turn.is_some() {
                return TurnStartResult::Declined {
                    reason: "A Claude turn is already running".into(),
                };
            }
        }
        if let Err(reason) = inner.apply_settings(settings).await {
            return TurnStartResult::Declined { reason };
        }
        let (active_model, taken_deferred) = match inner.state.lock() {
            Ok(mut state) => {
                state.prompt_effort = CompiledModel::compile(&settings.model_selection).prompt_effort;
                let taken = state.deferred.take_for_turn(&inputs, false);
                (state.model.api_model_id.clone(), taken)
            }
            Err(_) => {
                return TurnStartResult::Declined {
                    reason: "Claude session state is unavailable".into(),
                };
            }
        };
        let restore_deferred = |taken: Option<handoff_deferral::TakenDeferredContext>| {
            if let Some(taken) = taken
                && let Ok(mut state) = inner.state.lock()
            {
                taken.restore_into(&mut state.deferred);
            }
        };
        let effective_inputs = match taken_deferred.as_ref() {
            Some(taken) => taken.apply_to_inputs(&inputs),
            None => inputs,
        };
        let content = match inner.content(&effective_inputs).await {
            Ok(content) => content,
            Err(reason) => {
                restore_deferred(taken_deferred);
                return TurnStartResult::Declined { reason };
            }
        };
        // Claude review R1 P2: a turn that will take a pending wake announces itself and replays
        // the wake before its frame is written, so a refusal there would decline a turn the host
        // already saw start and drop the wake. Ask the gate once first and drop the permit: a
        // refusal declines here with the wake still held (and offered). The frame's own permit is
        // still taken by the writer; a memory pause between the two keeps the edge in the lane doc.
        if let Some(gate) = gate.as_ref() {
            let wake_pending = inner.state.lock().is_ok_and(|state| state.wake.is_some());
            if wake_pending && gate.acquire().await.is_err() {
                restore_deferred(taken_deferred);
                return TurnStartResult::Declined {
                    reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                };
            }
        }
        let auto_compact_window = inner.auto_compact_window();
        let prompt_uuid = util::uuid();
        // Claude writes the prompt's uuid into its transcript, so the turn id GOAT logs tells GOAT's
        // prompts from the ones a person sends in the terminal app (session_removal).
        let turn_id = crate::session_removal::turn_id_of(&prompt_uuid);
        {
            let Ok(mut state) = inner.state.lock() else {
                restore_deferred(taken_deferred);
                return TurnStartResult::Declined {
                    reason: "Claude session state is unavailable".into(),
                };
            };
            if state.turn.is_some() {
                if let Some(taken) = taken_deferred {
                    taken.restore_into(&mut state.deferred);
                }
                return TurnStartResult::Declined {
                    reason: "A Claude turn is already running".into(),
                };
            }
            let mut turn = Turn::new(
                turn_id.clone(),
                auto_compact_window,
                Some(prompt_uuid.clone()),
                settings.run_id.clone(),
            );
            turn.empty.plain_prompt = empty_reply::is_plain_prompt(&content);
            state.turn = Some(turn);
            state.suggestion_turn.started();
            // A wake Claude began before this message is folded into this turn: its frames so far
            // are shown here and its result does not end the turn (Claude runs the message after it).
            // They are this turn's first events, so the turn is announced before them.
            if let Some(wake) = state.wake.take() {
                inner.emit(EngineEvent::ContinuationWithdrawn {
                    key: wake.key.clone(),
                });
                inner.report_turn_started(&mut state);
                inner.replay_wake(&mut state, wake, true);
            }
            // Auto-memory writes from here on belong to this prompt; a wake's writes replayed above
            // ran before Claude read it, so a rewind to this prompt leaves them (they stay with the
            // prompt before, as Claude's own checkpoint at this message does).
            state.auto_memory.begin_turn(&prompt_uuid);
        }
        let delivery = inner
            .deliver_gated(
                &protocol::user_message_for_model(
                    content,
                    Some(&prompt_uuid),
                    None,
                    Some(&active_model),
                ),
                gate,
            )
            .await;
        let Ok(mut state) = inner.state.lock() else {
            return TurnStartResult::Unknown {
                reason: "Claude session state is unavailable".into(),
            };
        };
        let ours = state.turn.as_ref().is_some_and(|t| t.id == turn_id);
        match delivery {
            Delivery::Written if ours => {
                // The prompt reached Claude: the turn is under way (if no frame of it came first).
                inner.report_turn_started(&mut state);
                if let Some(turn) = state.turn.as_mut() {
                    turn.confirmed = true;
                }
                TurnStartResult::Accepted { turn_id }
            }
            // Claude answered and settled the turn before the write was acknowledged: its
            // TurnFinished is already out, so the start stands.
            Delivery::Written if state.last_finished.as_deref() == Some(turn_id.as_str()) => {
                TurnStartResult::Accepted { turn_id }
            }
            // Written, but Claude exited before the turn could be confirmed.
            Delivery::Written => TurnStartResult::Unknown {
                reason: "Claude exited right after the message was sent".into(),
            },
            Delivery::NotRunning => {
                if ours {
                    state.turn = None;
                    state.auto_memory.cancel_turn(&prompt_uuid);
                }
                if let Some(taken) = taken_deferred {
                    taken.restore_into(&mut state.deferred);
                }
                TurnStartResult::Declined {
                    reason: "Claude is not running".into(),
                }
            }
            // The gate refused the frame: nothing was written.
            Delivery::Refused => {
                if ours {
                    state.turn = None;
                    state.auto_memory.cancel_turn(&prompt_uuid);
                }
                if let Some(taken) = taken_deferred {
                    taken.restore_into(&mut state.deferred);
                }
                TurnStartResult::Declined {
                    reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                }
            }
            Delivery::Failed(reason) => {
                if ours {
                    state.turn = None;
                }
                if let Some(taken) = taken_deferred {
                    taken.restore_into(&mut state.deferred);
                }
                TurnStartResult::Unknown { reason }
            }
        }
    }
}

#[async_trait]
impl EngineSession for ClaudeSession {
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        if let Some(detail) = self.inner.read_workflow_detail(item_id).await {
            return Ok(Some(detail));
        }
        let trace = {
            let Ok(state) = self.inner.state.lock() else {
                return Ok(None);
            };
            state.subagent_traces.get(item_id).cloned()
        };
        Ok(trace.map(|trace| {
            trace.to_detail(&|text| {
                let scrubbed = self.inner.tool_redaction.scrub_output_text(text);
                self.inner.redact_secrets(&scrubbed)
            })
        }))
    }

    async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<std::sync::Arc<goat2_engine_api::NativeSkillSnapshot>>, EngineError> {
        let options = crate::probe::skill_discovery_options(
            &self.inner.launch,
            Some(std::path::Path::new(&self.inner.cwd)),
        )
        .ok_or_else(|| EngineError::Unavailable("Claude skill discovery is unavailable".into()))?;
        tokio::task::spawn_blocking(move || {
            Some(std::sync::Arc::new(goat2_engine_api::NativeSkillSnapshot(
                crate::skills::discover(&options)
                    .into_iter()
                    .filter(|s| s.enabled && s.user_invocable && !s.name.starts_with("goat:"))
                    .map(|s| goat2_engine_api::NativeSkill {
                        name: s.name,
                        path: s.path,
                        user_invocation_only: s.user_invocation_only,
                    })
                    .collect(),
            )))
        })
        .await
        .map_err(|_| EngineError::Unavailable("Claude skill discovery failed".into()))
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, None).await
    }

    /// P0-01.8: turn frames and the session's reopens go through their gates
    /// ([ClaudeSession::start_turn_with]).
    fn send_gate_support(&self) -> bool {
        true
    }

    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, gate).await
    }

    /// P0-01.8: a continuation writes nothing to Claude (it replays a wake turn Claude already
    /// runs on its own, [EngineSession::start_continuation] below), and the host appends no
    /// recall to one, so there is no write to gate.
    async fn start_continuation_gated(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _ = gate;
        self.start_continuation(key, inputs, settings).await
    }

    /// Runs a wake Claude began on its own (`ContinuationRequested`): its held frames are replayed
    /// into a new turn and the rest arrives live. Nothing is written to Claude: the turn is
    /// already Claude's, so the continuation's own input text stays GOAT's system line.
    async fn start_continuation(
        &self,
        key: &str,
        _inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        let inner = &self.inner;
        let _gate = inner.stop_gate.lock().await;
        let auto_compact_window = inner.auto_compact_window();
        let Ok(mut state) = inner.state.lock() else {
            return TurnStartResult::Declined {
                reason: "Claude session state is unavailable".into(),
            };
        };
        if state.exited || state.shutting_down || state.turn.is_some() {
            return TurnStartResult::Declined {
                reason: "continuation no longer available".into(),
            };
        }
        let Some(wake) = state.wake.take_if(|wake| wake.key == key) else {
            return TurnStartResult::Declined {
                reason: "continuation no longer available".into(),
            };
        };
        let turn_id = format!("turn:{}", util::uuid());
        state.turn = Some(Turn::new(
            turn_id.clone(),
            auto_compact_window,
            None,
            settings.run_id.clone(),
        ));
        inner.report_turn_started(&mut state);
        inner.replay_wake(&mut state, wake, false);
        TurnStartResult::Accepted { turn_id }
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let inner = &self.inner;
        let content = match inner.content(&inputs).await {
            Ok(content) => content,
            Err(reason) => return SteerResult::Declined { reason },
        };
        let input_ids: Vec<InputId> = inputs.iter().map(|i| i.input_id.clone()).collect();
        // Owner decision 2026-11-29 (a deliberate difference from v1, which steers blindly): only a
        // CLI that reports `command_lifecycle` says whether it read a steer, so only such a CLI is
        // steered. Otherwise the steer is Declined before anything is written; the host queues it
        // as the next turn's followup, so it is neither lost nor repeated.
        match inner.known_lifecycle(turn_id).await {
            Lifecycle::Reported => {}
            Lifecycle::Absent => {
                return SteerResult::Declined {
                    reason: "This Claude CLI does not report whether it read a message sent during a turn; it is queued for the next turn".into(),
                };
            }
            Lifecycle::Unknown => {
                return SteerResult::Declined {
                    reason: "Claude has not shown yet whether it reports messages sent during a turn; it is queued for the next turn".into(),
                };
            }
        }
        let uuid = util::uuid();
        let (tx, mut rx) = oneshot::channel();
        {
            let Ok(mut state) = inner.state.lock() else {
                return SteerResult::Declined {
                    reason: "Claude session state is unavailable".into(),
                };
            };
            let Some(turn) = state.turn.as_mut() else {
                return SteerResult::Declined {
                    reason: "The Claude turn already ended".into(),
                };
            };
            if turn.id != turn_id {
                return SteerResult::Declined {
                    reason: "The Claude turn already ended".into(),
                };
            }
            if turn.interrupted {
                return SteerResult::Declined {
                    reason: "The Claude turn is stopping".into(),
                };
            }
            turn.steered = true;
            // Provisional until Claude's verdict (queued/started/echo/refusal).
            turn.steers.insert(
                uuid.clone(),
                Steer {
                    phase: SteerPhase::Sent,
                    input_ids,
                    accepted: false,
                    completed_sent: false,
                },
            );
            state.steer_waiters.insert(uuid.clone(), tx);
        }
        // P0-01.8: a steer stays ungated. The host never puts GOAT memory in one (recall is
        // appended only to a turn start's input, the session's instructions go only in
        // `initialize`), so this frame carries none and never waits for a memory pause.
        let active_model = inner
            .state
            .lock()
            .ok()
            .map(|state| state.model.api_model_id.clone());
        let delivery = inner
            .deliver(&protocol::user_message_for_model(
                content,
                Some(&uuid),
                Some("next"),
                active_model.as_deref(),
            ))
            .await;
        let undelivered = match delivery {
            Delivery::Written => None,
            Delivery::NotRunning => Some(SteerResult::Declined {
                reason: "Claude is not running".into(),
            }),
            // Not reached (the steer has no gate); a refusal wrote nothing.
            Delivery::Refused => Some(SteerResult::Declined {
                reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            }),
            Delivery::Failed(reason) => Some(SteerResult::Unknown { reason }),
        };
        if let Some(result) = undelivered {
            if let Ok(mut state) = inner.state.lock() {
                state.steer_waiters.remove(&uuid);
                if let Some(turn) = state.turn.as_mut() {
                    turn.steers.remove(&uuid);
                }
                inner.release_held_result_if_idle(&mut state);
            }
            return result;
        }
        {
            // The write landed; Claude's verdict (queued/started/refused) decides below.
            let Ok(mut state) = inner.state.lock() else {
                return SteerResult::Unknown {
                    reason: "Claude session state is unavailable".into(),
                };
            };
            let mut present = false;
            let mut answer = None;
            if let Some(turn) = state.turn.as_mut()
                && turn.id == turn_id
                && turn.steers.contains_key(&uuid)
            {
                present = true;
            }
            if !present {
                // The turn settled while the message was being written. A verdict that arrived
                // first stands; otherwise Claude may run it as its own next prompt, outside any
                // GOAT turn.
                answer = Some(match rx.try_recv() {
                    Ok(Ok(())) => SteerResult::Accepted,
                    Ok(Err(reason)) => SteerResult::Declined { reason },
                    Err(_) => SteerResult::Unknown {
                        reason: "The Claude turn ended while the message was being written".into(),
                    },
                });
            }
            if let Some(answer) = answer {
                state.steer_waiters.remove(&uuid);
                return answer;
            }
        }
        match tokio::time::timeout(inner.options.steer_ack_timeout, &mut rx).await {
            Ok(Ok(Ok(()))) => SteerResult::Accepted,
            Ok(Ok(Err(reason))) => SteerResult::Declined { reason },
            Ok(Err(_)) => SteerResult::Unknown {
                reason: "Claude ended the turn or exited before acknowledging the message".into(),
            },
            Err(_) => {
                let pending = inner
                    .state
                    .lock()
                    .map(|mut state| {
                        let removed = state.steer_waiters.remove(&uuid).is_some();
                        if removed {
                            if let Some(turn) = state.turn.as_mut()
                                && turn.id == turn_id
                                && turn.steers.get(&uuid).is_some_and(|steer| !steer.accepted)
                            {
                                turn.steers.remove(&uuid);
                            }
                            inner.release_held_result_if_idle(&mut state);
                        }
                        removed
                    })
                    .unwrap_or(true);
                if pending {
                    return SteerResult::Unknown {
                        reason: "Claude did not acknowledge the message".into(),
                    };
                }
                // The verdict arrived as the deadline passed: it stands.
                match rx.try_recv() {
                    Ok(Ok(())) => SteerResult::Accepted,
                    Ok(Err(reason)) => SteerResult::Declined { reason },
                    Err(_) => SteerResult::Unknown {
                        reason: "Claude did not acknowledge the message".into(),
                    },
                }
            }
        }
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        let inner = Arc::clone(&self.inner);
        inner.stop_asked.notify_waiters();
        let _gate = inner.stop_gate.lock().await;
        // The stop intent and its pending request are set together, so a result read meanwhile
        // is either before both (a normal result) or after both (held for the answer).
        let request_id = inner.request_id();
        {
            let Ok(mut state) = inner.state.lock() else {
                return Err(EngineError::Transport("state poisoned".into()));
            };
            if state.exited {
                return Ok(());
            }
            match state.turn.as_mut() {
                Some(turn) if turn.id == turn_id => {
                    turn.interrupted = true;
                    turn.empty.stop_asked = true;
                }
                // No such active turn: nothing to stop.
                _ => return Ok(()),
            }
            state.interrupt_request = Some((request_id.clone(), turn_id.to_string()));
        }
        let deadline = inner.options.interrupt_settle_timeout;
        let generation = inner.generation.load(Ordering::SeqCst);
        // v1 `interruptUnlessClosed`: the interrupt control (10 s; a timeout still closes), then
        // close. A refused interrupt while Claude is still running fails and keeps the turn.
        let answer = inner
            .control_with_id(request_id, json!({"subtype": "interrupt"}), deadline)
            .await;
        if let Ok(mut state) = inner.state.lock() {
            state.interrupt_request = None;
            // No answer came (timeout or exit): a held result settles as the interrupt.
            let held = state
                .turn
                .as_mut()
                .filter(|turn| turn.id == turn_id)
                .and_then(|turn| turn.held_for_interrupt.take());
            if let Some(held) = held {
                inner.on_result(&mut state, &held);
            }
        }
        if let Err(error) = answer {
            let exited = inner.state.lock().map(|s| s.exited).unwrap_or(true);
            if !exited && !error.starts_with("Control request timeout") {
                // Claude refused: the turn goes on and its own result decides the outcome.
                if let Ok(mut state) = inner.state.lock()
                    && let Some(turn) = state.turn.as_mut()
                    && turn.id == turn_id
                {
                    turn.interrupted = false;
                }
                return Err(EngineError::Transport(error));
            }
        }
        if let Ok(mut state) = inner.state.lock() {
            state.stopping = true;
        }
        inner
            .close_process(generation, "Claude was stopped".into())
            .await;
        // v1 awaits the closed query for CLAUDE_STOP_CONFIRM_TIMEOUT_MS; unconfirmed, the turn
        // stays open (the CLI may still be working) and the interrupt reports the timeout.
        let confirmed = tokio::time::timeout(deadline, async {
            loop {
                let settled = inner.settled.notified();
                tokio::pin!(settled);
                settled.as_mut().enable();
                if !inner.turn_active(turn_id) {
                    return;
                }
                settled.await;
            }
        })
        .await;
        match confirmed {
            Ok(()) => Ok(()),
            Err(_) => Err(EngineError::Transport(format!(
                "Claude did not confirm the stop within {} ms",
                deadline.as_millis()
            ))),
        }
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let inner = &self.inner;
        // Taken in one step: a replacement closes the requests under the same lock, so this is the
        // input of the process that asked.
        let pending = inner
            .state
            .lock()
            .ok()
            .and_then(|mut state| Some((state.take_pending(key)?, inner.input())));
        let Some((pending, input)) = pending else {
            return Err(EngineError::Unavailable(format!(
                "Claude request {key} is no longer open"
            )));
        };
        let response = match pending {
            Pending::Approval {
                tool_name,
                tool_use_id,
                input,
                suggestions,
            } => permission_result(
                &tool_name,
                &tool_use_id,
                &input,
                suggestions.as_ref(),
                &answer,
            ),
            Pending::Question { tool_use_id, input } => match (&answer.outcome, &answer.answers) {
                (RequestOutcome::Answered, Some(answers)) => json!({
                    "behavior": "allow",
                    "updatedInput": {
                        "questions": input.get("questions").cloned().unwrap_or(json!([])),
                        "answers": items::sdk_answers(answers),
                    },
                    "toolUseID": tool_use_id,
                }),
                _ => json!({
                    "behavior": "deny",
                    "message": "User cancelled tool execution.",
                    "toolUseID": tool_use_id,
                }),
            },
            Pending::Elicitation { mode, schema } => match answer.outcome {
                RequestOutcome::Accept
                | RequestOutcome::AcceptForSession
                | RequestOutcome::AcceptAlways => {
                    if mode == "url" {
                        json!({"action": "accept"})
                    } else {
                        json!({"action": "accept", "content": elicitation_default_content(&schema)})
                    }
                }
                // MCP: "decline" is the person's no, "cancel" a request closed without an answer.
                RequestOutcome::Decline => json!({"action": "decline"}),
                _ => json!({"action": "cancel"}),
            },
            Pending::ElicitationForm { schema } => match (&answer.outcome, &answer.answers) {
                (RequestOutcome::Answered, Some(answers)) => json!({
                    "action": "accept",
                    "content": elicitation_answers_to_content(&schema, answers),
                }),
                (RequestOutcome::Decline, _) => json!({"action": "decline"}),
                _ => json!({"action": "cancel"}),
            },
            Pending::UiRequest { kind, _timeout } => {
                drop(_timeout);
                encode_ui_request_answer(&kind, &answer)
            }
        };
        match Inner::deliver_to(input, &protocol::control_success(key, response), None).await {
            Delivery::Written => Ok(()),
            Delivery::NotRunning => Err(EngineError::Transport("Claude is not running".into())),
            // Not reached (an answer has no gate); a refusal wrote nothing.
            Delivery::Refused => Err(EngineError::NotAllowed(
                SEND_REFUSED_MEMORY_WITHDRAWN.into(),
            )),
            Delivery::Failed(reason) => Err(EngineError::Transport(reason)),
        }
    }

    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        let inner = &self.inner;
        // One configuration change at a time, never beside a turn start's settings or reopen, so
        // each change acts on the mode the previous one left.
        let _gate = inner.stop_gate.lock().await;
        inner
            .restate_controls()
            .await
            .map_err(EngineError::Transport)?;
        let mut model = CompiledModel::compile(&settings.model_selection);
        apply_instance_model_route(&inner.model_routes, &inner.provider_instance_id, &mut model);
        let (current_model, current_mode, pinned) = {
            let state = inner
                .state
                .lock()
                .map_err(|_| EngineError::Transport("state poisoned".into()))?;
            (
                state.model.clone(),
                state.permission_mode,
                state.pinned_mode,
            )
        };
        // Thinking is a launch setting, and so are effort, fast mode and ultracode on a CLI without
        // `apply_flag_settings`.
        let new_process = || {
            EngineError::Unsupported(
                "changing effort, thinking or fast mode needs a new Claude process".into(),
            )
        };
        if inner.thinking_limits_differ(&current_model, &model) {
            return Err(new_process());
        }
        let flags = inner
            .live_flag_change(&current_model, &model)
            .ok_or_else(new_process)?;
        let mode = if inner.bot_api_confined {
            PermissionMode::Default
        } else if settings.interaction_mode == goat2_contracts::ProviderInteractionMode::Plan {
            PermissionMode::Plan
        } else if matches!(
            settings.runtime_mode,
            goat2_contracts::RuntimeMode::Unknown(_)
        ) {
            PermissionMode::Default
        } else {
            PermissionMode::for_runtime_mode(settings.runtime_mode.clone()).narrowed_to(pinned)
        };
        // Every refusal comes before any change, so a refused request leaves the session as it was.
        if mode != current_mode
            && (mode == PermissionMode::BypassPermissions
                || current_mode == PermissionMode::BypassPermissions)
        {
            return Err(EngineError::Unsupported(
                "switching to or from full access needs a new Claude process".into(),
            ));
        }
        // First, because a refusal of it leaves everything as it was.
        if !flags.is_empty() {
            match inner.apply_flag_settings(flags).await {
                Ok(()) => inner.note_applied_flags(&model),
                Err(FlagSettingsError::Unsupported(_)) => return Err(new_process()),
                Err(FlagSettingsError::NotApplied(error)) => {
                    inner.abandon_if_unconfirmed(&error).await;
                    return Err(EngineError::Transport(error));
                }
            }
        }
        let changed = inner
            .set_live_model_and_mode(&current_model, &model, current_mode, mode)
            .await;
        if changed.is_err()
            && let Some(back) = inner.live_flag_change(&model, &current_model)
            && !back.is_empty()
            && inner.apply_flag_settings(back).await.is_ok()
        {
            inner.note_applied_flags(&current_model);
        }
        changed
    }

    async fn stop_subagent(&self, target_id: &str) -> Result<(), EngineError> {
        self.stop_task(target_id).await.map(drop)
    }

    async fn read_task_output(&self, task_id: &str) -> Result<Option<String>, EngineError> {
        /// More than Claude keeps, so only a broken CLI reaches it.
        const MAX_OUTPUT_CHARS: usize = 32 * 1024;
        match self.get_task_output(task_id).await {
            Ok(answer) if answer.output.trim().is_empty() => Ok(None),
            Ok(answer) => Ok(Some(items::truncate(&answer.output, MAX_OUTPUT_CHARS))),
            // Claude keeps no output for this kind of task.
            Err(EngineError::Unsupported(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Every GOAT-started turn with a run is announced once with `TurnStarted` before its events.
    fn reports_turn_started(&self) -> bool {
        true
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        let pgid = self.inner.pgid.load(Ordering::SeqCst);
        if pgid == 0 {
            return None;
        }
        group_rss_bytes_of(pgid).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }

    fn process_group_id(&self) -> Option<i32> {
        let pgid = self.inner.pgid.load(Ordering::SeqCst);
        (pgid != 0).then_some(pgid as i32)
    }

    fn is_exited(&self) -> bool {
        self.inner
            .state
            .lock()
            .map(|state| state.exited || state.shutting_down)
            .unwrap_or(true)
    }

    /// Part 4 P4-D: a later process continues the session with `--resume`.
    fn is_resumable(&self) -> bool {
        true
    }

    /// Part 4 P4-D (`#49438` parity): background commands, async subagents, live subagent
    /// tasks and a held wake turn end with the CLI process ([ClaudeSession::should_defer_idle_cleanup]).
    fn has_pending_background_work(&self) -> bool {
        self.inner.has_pending_background_work()
    }

    async fn shutdown(&self) {
        self.stop(false).await;
    }

    async fn shutdown_for_idle_reclaim(&self) {
        self.stop(true).await;
    }
}

impl ClaudeSession {
    async fn stop(&self, idle_reclaim: bool) {
        let inner = &self.inner;
        if let Ok(mut state) = inner.state.lock() {
            state.shutting_down = true;
        }
        let input = inner.writer.lock().ok().and_then(|mut w| w.take());
        // Claude's input stays open until its process tree is read: at the end of its input Claude exits, and the reader
        // would end the process as one that exited on its own.
        if idle_reclaim && let Some(process) = inner.process.lock().await.as_mut() {
            process.child.begin_idle_reclaim();
        }
        drop(input);
        // Hold the process while it stops: the reader's EOF settles the session meanwhile and
        // reports Exited once this returns. Settle here too in case no reader is left.
        {
            let mut process = inner.process.lock().await;
            if let Some(mut process) = process.take() {
                process.child.shutdown().await;
            }
        }
        inner.mark_exited("shutdown");
    }
}
