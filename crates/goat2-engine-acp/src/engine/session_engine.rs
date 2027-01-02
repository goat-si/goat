//! The [EngineSession] impl of [AcpSession].

use super::shared_requests::{PendingPermissionRef, PermissionAnswer};
use super::*;

#[async_trait]
impl EngineSession for AcpSession {
    fn reports_turn_started(&self) -> bool {
        true
    }
    fn set_goat_turn(&self, goat_turn: Option<String>) {
        *self.shared.goat_turn.lock().expect("goat turn") = goat_turn;
    }
    fn live_capabilities(&self) -> Option<ProviderCapabilities> {
        self.shared.init.get()?;
        Some(self.negotiated_capabilities())
    }
    async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<Arc<goat2_engine_api::NativeSkillSnapshot>>, EngineError> {
        AcpSession::native_skill_snapshot(self).await
    }
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.start_turn_with(inputs, settings, None).await
    }

    /// P0-01.8: the session's instructions (session/new, load, resume, or the first prompt's
    /// preamble) and turn prompts go through their gates ([AcpSession::start_turn_with]).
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

    /// P0-01.8: an ACP continuation writes nothing to the agent (it replays a wake the agent
    /// already ran on its own, [EngineSession::start_continuation] below), and the host appends
    /// no recall to one, so there is no write to gate.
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

    async fn start_continuation(
        &self,
        key: &str,
        _inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        let shared = &self.shared;
        let _gate = shared.wake_gate.lock().expect("wake gate");
        let (turn_id, wake) = {
            let mut state = shared.state();
            let can_start = !shared.exited.load(Ordering::SeqCst)
                && !shared.closing.load(Ordering::SeqCst)
                && state.turn.is_none();
            let Some(wake) = state
                .wake
                .take_if(|wake| can_start && wake.key == key && wake.offered)
            else {
                return TurnStartResult::Declined {
                    reason: "continuation no longer available".into(),
                };
            };
            state.turn_counter += 1;
            state.prompt_counter += 1;
            state.drop_unresolved();
            let turn_id = turn_id_of(
                &shared.session_id(),
                &shared.launch_nonce,
                state.turn_counter,
            );
            let (settled_tx, _) = watch::channel(false);
            let projector = TurnProjector::new(
                shared.thread_id.clone(),
                shared.flavor.driver(),
                shared.session_id(),
                turn_id.clone(),
                state.ordinal,
            )
            .with_flavor(Arc::clone(&shared.flavor), shared.agent_env.set.clone());
            let projector = projector
                .with_redaction(Arc::clone(&shared.tool_redaction))
                .with_workspace(shared.cwd.as_str(), shared.workspace_root.clone());
            let outgoing_prompt = None;
            state.turn = Some(ActiveTurn {
                turn_id: turn_id.clone(),
                continuation: true,
                projector,
                prompt_seq: state.prompt_counter,
                interrupted: false,
                settled_tx,
                resend: Default::default(),
                work_accepted: false,
                prompt_settled: Some(Ok(json!({"stopReason": "end_turn"}))),
                finalize_generation: 0,
                last_deferred_update: std::time::Instant::now(),
                background_hold_armed: false,
                preserve_runtime: false,
                outgoing_prompt,
                consumed_prompt_message_id: None,
                consumed_prompt_without_id: false,
                schedule_tool_calls: HashSet::new(),
                schedule_settle_ready: false,
                background_command_tasks: HashSet::new(),
                unnamed_background_command_tasks: HashSet::new(),
                processed_task_kills: HashSet::new(),
                background_only_deferral: false,
                idle_generation: 0,
                idle_timer: None,
                transcript_baseline: None,
                transcript_settle_armed: false,
                transcript_generation: 0,
                transcript_timer: None,
                token_usage_emitted: false,
                pending_token_usage: None,
                prompt_aborts: Vec::new(),
                in_flight_prompts: BTreeSet::new(),
                active_prompts: BTreeSet::new(),
                succeeded_prompts: HashSet::new(),
                prompt_rpc_ids: HashMap::new(),
                steered_inputs: Vec::new(),
                permission_decline: None,
                last_message_id: None,
                steps: SteerSteps::for_flavor(shared.flavor.as_ref()),
            });
            if let Some(run_id) = settings.run_id.clone() {
                emit(
                    shared,
                    EngineEvent::TurnStarted {
                        run_id,
                        turn: goat2_contracts::EngineTurnRef {
                            driver: shared.flavor.engine_driver(),
                            id: turn_id.clone(),
                        },
                    },
                );
            }
            (turn_id, wake)
        };
        for frame in wake.buffer.into_frames() {
            shared.on_session_update_inner(&frame, true);
        }
        shared.rearm_deferred_finalize();
        shared.ensure_subagent_idle_watch();
        TurnStartResult::Accepted { turn_id }
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let shared = &self.shared;
        // A follow-up while the run's reply is in and only its native background commands hold
        // it ends that run now; the host starts the message as the next run (outliving.rs).
        if shared.detach_post_reply_hold(turn_id) {
            return SteerResult::Declined {
                reason: format!("turn {turn_id} finished; its background command keeps running"),
            };
        }
        let init = shared.init.get().cloned().unwrap_or_default();
        if shared
            .flavor
            .steers_with_interject(&shared.session_id(), &init)
        {
            return shared.steer_with_interject(turn_id, &inputs).await;
        }
        if !shared.flavor.steers_with_prompt(&init) {
            // ACP steers by interrupt and restart (capabilities.ts:39); the host does that.
            return SteerResult::Declined {
                reason: "this agent takes a new message only between turns".into(),
            };
        }
        let blocks = match shared.prompt_blocks(&inputs, None) {
            Ok((blocks, _)) => blocks,
            Err(reason) => return SteerResult::Declined { reason },
        };
        let replay_id = shared
            .flavor
            .prompt_replay_id(shared.thread_id.as_str(), &inputs);
        let transcript_baseline = if shared.transcript_settlement.is_some() {
            let flavor = Arc::clone(&shared.flavor);
            let session_id = shared.session_id();
            tokio::task::spawn_blocking(move || flavor.session_transcript_baseline(&session_id))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        if shared.conn().is_err() {
            return SteerResult::Declined {
                reason: "the agent connection is closed".into(),
            };
        }
        let steer_ids: Vec<InputId> = inputs.iter().map(|i| i.input_id.clone()).collect();
        let mut boundary_events = Vec::new();
        let (prompt_seq, prev_prompt_seq) = {
            let mut state = shared.state();
            if !state.pending.is_empty() {
                return SteerResult::Declined {
                    reason: "the running turn is waiting for a permission or question answer"
                        .into(),
                };
            }
            state.prompt_counter += 1;
            let next = state.prompt_counter;
            match state.turn.as_mut() {
                // A prompt already answered and waiting to finish (deferred finalize) takes no steer:
                // its next prompt's answer would be ignored (final review 7-1 finding 4).
                Some(turn) if turn.turn_id == turn_id && turn.prompt_settled.is_some() => {
                    return SteerResult::Declined {
                        reason: format!("turn {turn_id} is finishing"),
                    };
                }
                Some(turn) if turn.turn_id == turn_id && turn.interrupted => {
                    return SteerResult::Declined {
                        reason: format!("turn {turn_id} is stopping"),
                    };
                }
                Some(turn) if turn.turn_id == turn_id && turn.resend.is_writing() => {
                    return SteerResult::Declined {
                        reason: format!("the prompt of turn {turn_id} is being sent again"),
                    };
                }
                Some(turn) if turn.turn_id == turn_id => {
                    let prev = turn.prompt_seq;
                    turn.projector.close_segments_for_prompt_boundary(
                        &turn.schedule_tool_calls,
                        &mut boundary_events,
                    );
                    turn.prompt_seq = next;
                    turn.resend = Default::default();
                    turn.add_pending_steer(next, steer_ids.clone());
                    turn.permission_decline = None;
                    turn.set_outgoing_prompt(outgoing_v2_prompt(shared.init.get(), &blocks));
                    turn.schedule_settle_ready = false;
                    turn.idle_generation += 1;
                    if let Some(timer) = turn.idle_timer.take() {
                        timer.abort();
                    }
                    turn.transcript_baseline = transcript_baseline;
                    turn.transcript_settle_armed = false;
                    turn.transcript_generation += 1;
                    if let Some(timer) = turn.transcript_timer.take() {
                        timer.abort();
                    }
                    (next, prev)
                }
                Some(_) => {
                    return SteerResult::RefusedUnowned {
                        reason: format!("turn {turn_id} is not the running turn"),
                    };
                }
                None => {
                    return SteerResult::Declined {
                        reason: format!("turn {turn_id} ended before it could be steered"),
                    };
                }
            }
        };
        for event in boundary_events {
            emit(shared, event);
        }
        // P0-01.8: a steer carries no GOAT memory (no preamble, and the host appends recall
        // only to a turn start's input), so it is written ungated.
        match shared
            .send_prompt(
                turn_id.to_owned(),
                prompt_seq,
                blocks,
                PromptDelivery {
                    replay_id,
                    ..Default::default()
                },
            )
            .await
        {
            Ok(()) => {
                shared.rearm_idle_settlement();
                shared.rearm_transcript_settlement();
                SteerResult::Accepted
            }
            Err(not_sent) => {
                {
                    let mut state = shared.state();
                    if let Some(turn) = state.turn.as_mut()
                        && turn.turn_id == turn_id
                    {
                        turn.remove_pending_steer(prompt_seq);
                        if turn.prompt_seq == prompt_seq {
                            turn.prompt_seq = prev_prompt_seq;
                        }
                    }
                }
                shared.rearm_idle_settlement();
                shared.rearm_transcript_settlement();
                match not_sent {
                    PromptNotSent::Refused | PromptNotSent::Stopped | PromptNotSent::NotWritten => {
                        SteerResult::Declined {
                            reason: not_sent.to_string(),
                        }
                    }
                    PromptNotSent::Failed(_) => SteerResult::Unknown {
                        reason: not_sent.to_string(),
                    },
                }
            }
        }
    }

    async fn interject_withdraw(
        &self,
        interject_id: &str,
    ) -> Result<goat2_engine_api::InterjectWithdrawal, EngineError> {
        self.shared.withdraw_interject(interject_id).await
    }

    /// ACP `session/cancel` for the subagent's own session. It has no answer: the end is what the agent
    /// reports of that session, or what the idle watch reads.
    async fn stop_subagent(&self, target_id: &str) -> Result<(), EngineError> {
        let shared = &self.shared;
        let init = shared.init.get().cloned().unwrap_or_default();
        if !shared.flavor.cancels_child_sessions(&init) {
            return Err(EngineError::Unsupported(
                "this agent cannot stop one of its subagents".into(),
            ));
        }
        let target = shared.state().subagents.stop_target(target_id);
        let Some((item_id, bound)) = target else {
            return Err(EngineError::Unavailable("it is not running".into()));
        };
        let child = match bound {
            Some(child) => Some(child),
            None => shared.unbound_child(&item_id).await,
        };
        let own = shared.session_id();
        // The agent's own session would stop the whole turn.
        let Some(child) = child.filter(|child| !child.eq_ignore_ascii_case(&own)) else {
            // It runs, so this is not the Unavailable of work that has ended.
            return Err(EngineError::Transport(
                "the agent has not named its session yet".into(),
            ));
        };
        let mut cancel = CancelNotification::new(child);
        if let Some(meta) = meta_of(shared.flavor.cancel_meta()) {
            cancel = cancel.meta(meta);
        }
        shared.notify("session/cancel", json_or_null(&cancel))?;
        shared.state().subagents.note_stop_requested(target_id);
        Ok(())
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        let shared = &self.shared;
        // The host's stop during a start names no turn yet: it stops the start in flight, so a
        // turn not yet registered is declined and a prompt not yet written is withdrawn. Once the
        // start is accepted the host stops that turn by its id.
        if turn_id.is_empty() {
            let mut state = shared.state();
            if state.starting {
                state.starting_stopped = true;
            }
            return Ok(());
        }
        {
            let mut state = shared.state();
            if state
                .turn
                .as_ref()
                .is_some_and(|turn| turn.turn_id == turn_id)
            {
                state.stopped_wake_quarantine = true;
                if let Some(wake) = state.wake.take().filter(|wake| wake.offered) {
                    emit(shared, EngineEvent::ContinuationWithdrawn { key: wake.key });
                }
            }
        }
        // v1 adapter.ts:7874-8082: the prompt already answered and the turn waits for background
        // work. There is no prompt to cancel, so the turn ends here; with
        // `preserveRuntimeOnSettledInterrupt` the agent is neither cancelled nor restarted and its
        // MCP calls keep running (`stopMcpCalls: !settledSoftInterrupt`), so its background work
        // goes on.
        let settled = {
            let mut out = Vec::new();
            let settled = {
                let mut state = shared.state();
                let settled = match state.turn.as_mut() {
                    Some(turn) if turn.turn_id == turn_id && turn.prompt_settled.is_some() => {
                        turn.interrupted = true;
                        turn.idle_generation += 1;
                        if let Some(timer) = turn.idle_timer.take() {
                            timer.abort();
                        }
                        turn.transcript_generation += 1;
                        if let Some(timer) = turn.transcript_timer.take() {
                            timer.abort();
                        }
                        turn.preserve_runtime =
                            shared.flavor.preserve_runtime_on_settled_interrupt();
                        let preserve = turn.preserve_runtime;
                        if !preserve {
                            turn.background_command_tasks.clear();
                            turn.unnamed_background_command_tasks.clear();
                            turn.schedule_tool_calls.clear();
                            turn.processed_task_kills.clear();
                            turn.projector.clear_background_tracking();
                        }
                        Some((turn.prompt_seq, turn.prompt_settled.clone(), preserve))
                    }
                    _ => None,
                };
                if let Some((_, _, preserve)) = &settled {
                    shared.cancel_pending(&mut state, &mut out, false);
                    if !*preserve {
                        // T3Code #49409: settled-turn Stop clears carryover subagents and
                        // in-flight MCP calls when the runtime is not preserved.
                        state.subagents.interrupt_all(&mut out);
                        if let Some(bridge) = shared.mcp_over_acp.get() {
                            bridge.stop_calls();
                        }
                    }
                }
                settled
            };
            for event in out {
                emit(shared, event);
            }
            settled
        };
        if let Some((prompt_seq, Some(result), preserve)) = settled {
            if !preserve {
                let mut cancel = CancelNotification::new(shared.session_id());
                if let Some(meta) = meta_of(shared.flavor.cancel_meta()) {
                    cancel = cancel.meta(meta);
                }
                let _ = shared.notify("session/cancel", json_or_null(&cancel));
            }
            let will_restart = !preserve
                && shared.flavor.restart_after_interrupt()
                && !shared.exited.load(Ordering::SeqCst);
            shared.finalize_with_closing(turn_id, prompt_seq, result, will_restart);
            if will_restart {
                shared.force_stop("restart after interrupt".into()).await;
            }
            return Ok(());
        }
        let mut settled_rx = {
            let mut out = Vec::new();
            let rx = {
                let mut state = shared.state();
                let Some(turn) = state.turn.as_mut() else {
                    return Ok(());
                };
                if turn.turn_id != turn_id {
                    return Ok(());
                }
                turn.interrupted = true;
                turn.idle_generation += 1;
                if let Some(timer) = turn.idle_timer.take() {
                    timer.abort();
                }
                turn.transcript_generation += 1;
                if let Some(timer) = turn.transcript_timer.take() {
                    timer.abort();
                }
                let rx = turn.settled_tx.subscribe();
                shared.cancel_pending(&mut state, &mut out, false);
                // v1 cancelPendingRuntimeRequests: MCP calls the agent made over ACP stop too.
                if let Some(bridge) = shared.mcp_over_acp.get() {
                    bridge.stop_calls();
                }
                rx
            };
            for event in out {
                emit(shared, event);
            }
            rx
        };
        let mut cancel = CancelNotification::new(shared.session_id());
        if let Some(meta) = meta_of(shared.flavor.cancel_meta()) {
            cancel = cancel.meta(meta);
        }
        let notify_ok = shared
            .notify("session/cancel", json_or_null(&cancel))
            .is_ok();
        if shared.flavor.settles_prompt_on_cancel() {
            let prompt_seq = shared
                .state()
                .turn
                .as_ref()
                .filter(|t| t.turn_id == turn_id)
                .map(|t| t.prompt_seq);
            if let Some(seq) = prompt_seq {
                shared.settle(turn_id, seq, Ok(json!({"stopReason": "cancelled"})));
            }
        }
        let cancel_timeout = match shared.flavor.cancel_grace() {
            Some(grace) => shared.timeouts.cancel.min(grace),
            None => shared.timeouts.cancel,
        };
        let settled_within_grace = if notify_ok {
            tokio::time::timeout(cancel_timeout, async {
                while !*settled_rx.borrow() {
                    if settled_rx.changed().await.is_err() {
                        break;
                    }
                }
            })
            .await
            .is_ok()
        } else {
            false
        };
        if !settled_within_grace {
            // The agent did not settle its prompt within the bounded cancel grace (or its
            // transport is already broken): abort the local prompt task immediately, finalize
            // the turn deterministically as Interrupted, and hard-terminate + reap the wedged
            // process group before returning so the next turn respawns a clean session.
            let prompt_seq = {
                let mut state = shared.state();
                if let Some(turn) = state.turn.as_mut().filter(|t| t.turn_id == turn_id) {
                    turn.abort_prompts();
                    Some(turn.prompt_seq)
                } else {
                    None
                }
            };
            if let Some(seq) = prompt_seq {
                shared.settle_with_closing(turn_id, seq, Err("cancel timed out".into()), true);
            }
            shared
                .force_stop("the agent did not stop after session/cancel".into())
                .await;
        } else if shared.flavor.restart_after_interrupt() && !shared.exited.load(Ordering::SeqCst) {
            shared.force_stop("restart after interrupt".into()).await;
        }
        Ok(())
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        // The request leaves `pending` and a declined or refused permission taints the turn under
        // one lock (Shared::resolve_permission_answer): no root update or prompt settle can see the
        // request gone before the decline is recorded (STEER-01).
        let mut out = Vec::new();
        let (pending, permission) = {
            let mut guard = self.shared.state();
            let state = &mut *guard;
            let Some(pending) = state.pending.remove(key) else {
                let mode = self.shared.approval_mode(state);
                let held = state.answer_held(key, &answer, mode);
                drop(guard);
                if !held {
                    return Err(EngineError::Unavailable(format!("no open request {key}")));
                }
                self.shared.journal_requests();
                return Ok(());
            };
            state.note_closed(key, false);
            if answer.outcome == RequestOutcome::Accept
                && let Pending::Elicitation {
                    responder,
                    form: None,
                    url_attempt: Some(UrlAttempt { id, turn_id }),
                    nested,
                } = pending
            {
                let response = json!({"action":"accept"});
                let sent = responder.respond(if nested {
                    json!({"action":response})
                } else {
                    response
                });
                if sent.is_ok() && self.shared.wait_for_url(state, id, turn_id.clone()) {
                    return Ok(());
                }
                drop(guard);
                self.shared.rearm_idle_settlement_for(Some(&turn_id));
                self.shared.rearm_transcript_settlement_for(Some(&turn_id));
                return sent.map_err(|e| EngineError::Transport(e.to_string()));
            }
            let permission = match &pending {
                Pending::Permission {
                    options,
                    identity,
                    shown_command,
                    suppress_session,
                    computer,
                    ..
                } => self.shared.resolve_permission_answer(
                    state,
                    &answer.outcome,
                    PendingPermissionRef {
                        options,
                        identity: identity.as_ref(),
                        shown_command: shown_command.as_ref(),
                        suppress_session: *suppress_session,
                        computer: *computer,
                    },
                    &mut out,
                ),
                _ => PermissionAnswer::default(),
            };
            (pending, permission)
        };
        for event in out {
            emit(&self.shared, event);
        }
        self.shared.journal_requests();
        match pending {
            Pending::Permission {
                responder,
                options,
                execute_turn,
                ..
            } => {
                let PermissionAnswer {
                    choice,
                    option,
                    refusal,
                } = permission;
                if refusal.is_some() {
                    let _ = responder.respond(self.shared.decline_response(&options));
                    self.shared.rearm_idle_settlement();
                    self.shared.rearm_transcript_settlement();
                    return Ok(());
                }
                // v1 makeAcpClientPolicyGrants (clientPolicy.ts:357-373): an accepted execute
                // approval opens client terminals for its turn, or for the session.
                if let (Some(turn), Some(_)) = (&execute_turn, &option) {
                    let mut grants = self.shared.execute_grants.lock().expect("grants");
                    match choice {
                        Some(PermissionChoice::AcceptForSession) => grants.session = true,
                        Some(PermissionChoice::Accept) => grants.turn = Some(turn.clone()),
                        _ => {}
                    }
                }
                let response = option.map(|id| selected(&id)).unwrap_or_else(cancelled);
                responder
                    .respond(response)
                    .map_err(|e| EngineError::Transport(e.to_string()))?;
            }
            Pending::Elicitation {
                responder,
                form,
                nested,
                ..
            } => {
                let response = match (answer.outcome, form) {
                    (
                        RequestOutcome::Answered | RequestOutcome::Accept,
                        Some(QuestionForm::Parsed(form)),
                    ) => {
                        let answers = answer.answers.unwrap_or_default();
                        match form.content(&answers) {
                            Some(content) => json!({"action": "accept", "content": content}),
                            None => json!({"action": "cancel"}),
                        }
                    }
                    (
                        RequestOutcome::Answered | RequestOutcome::Accept,
                        Some(QuestionForm::Native(form, required)),
                    ) => {
                        let answers = answer.answers.unwrap_or_default();
                        // v1 withOptionalChoices: a required question left unanswered cancels.
                        if form
                            .questions
                            .iter()
                            .any(|q| required.contains(&q.id) && !answers.contains_key(&q.id))
                        {
                            json!({"action": "cancel"})
                        } else {
                            (form.respond)(&answers)
                        }
                    }
                    (RequestOutcome::Answered | RequestOutcome::Accept, None) => {
                        json!({"action": "accept"})
                    }
                    (RequestOutcome::Decline, _) => json!({"action": "decline"}),
                    _ => json!({"action": "cancel"}),
                };
                responder
                    .respond(if nested {
                        json!({ "action": response })
                    } else {
                        response
                    })
                    .map_err(|e| EngineError::Transport(e.to_string()))?;
            }
            Pending::ExtQuestion {
                responder,
                answer: build,
            } => {
                let reply = match answer.outcome {
                    RequestOutcome::Answered | RequestOutcome::Accept => {
                        build(Some(&answer.answers.unwrap_or_default()))
                    }
                    _ => build(None),
                };
                responder
                    .respond(reply)
                    .map_err(|e| EngineError::Transport(e.to_string()))?;
            }
        }
        self.shared.rearm_idle_settlement();
        self.shared.rearm_transcript_settlement();
        Ok(())
    }

    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        self.shared
            .apply_settings(settings)
            .await
            .map_err(EngineError::Unavailable)
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        let pgid = self.shared.pgid.get().copied()?;
        crate::process::group_rss_bytes_of(pgid as u32).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }

    fn process_group_id(&self) -> Option<i32> {
        self.shared.pgid.get().copied()
    }

    /// G25 2C: the child session comes from this session's own subagent state (never from a
    /// stored item); the flavor reads its transcript off the runtime, outside the state lock.
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        let redaction = Arc::clone(&self.shared.tool_redaction);
        let parent_session_id = self.shared.session_id.get().cloned();
        let (child, item_title, unbound, live_fallback) = {
            let state = self.shared.state();
            let child = state.subagents.child_session_of_item(item_id);
            let title = state.subagents.title_of_item(item_id);
            let unbound = state.subagents.unbound_lookup_for_item(item_id).is_some();
            let fallback = state
                .subagents
                .detail_for_item(item_id, &|text| redaction.replace_all(text));
            (child, title, unbound, fallback)
        };
        let flavor = Arc::clone(&self.shared.flavor);
        let resolved_child = if child.is_some() {
            child
        } else if unbound && parent_session_id.is_some() {
            self.shared.unbound_child(item_id).await
        } else if let (Some(parent), Some(role)) = (parent_session_id, item_title) {
            let lookup_flavor = Arc::clone(&flavor);
            tokio::task::spawn_blocking(move || lookup_flavor.find_subagent_session(&parent, &role))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        if let Some(child) = resolved_child {
            let scrub_redaction = Arc::clone(&redaction);
            // The session's own GOAT MCP token and home, as on the parent's tool rows, replaced in
            // every text before it is cut (review P1: the shared ruleset alone misses a bare token).
            let transcript = tokio::task::spawn_blocking(move || {
                flavor.subagent_transcript(&child, &|text| scrub_redaction.replace_all(text))
            })
            .await
            .ok()
            .flatten();
            if let Some(transcript) = transcript {
                let activity = transcript.activity();
                let merged_activity = if activity.steps.is_empty() {
                    live_fallback
                        .as_ref()
                        .map(|f| f.activity.clone())
                        .unwrap_or(activity)
                } else {
                    activity
                };
                return Ok(Some(goat2_engine_api::SubagentDetail {
                    activity: merged_activity,
                    result: transcript
                        .final_response
                        .clone()
                        .or_else(|| live_fallback.as_ref().and_then(|f| f.result.clone())),
                    model: transcript
                        .model
                        .clone()
                        .or_else(|| live_fallback.as_ref().and_then(|f| f.model.clone())),
                    duration_ms: transcript
                        .duration_ms
                        .or_else(|| live_fallback.as_ref().and_then(|f| f.duration_ms)),
                }));
            }
        }
        Ok(live_fallback)
    }

    fn program_status(&self) -> goat2_engine_api::ProgramStatus {
        self.shared
            .program_status_check
            .as_ref()
            .map_or(goat2_engine_api::ProgramStatus::Unknown, |check| check())
    }

    fn is_exited(&self) -> bool {
        self.shared.exited.load(Ordering::SeqCst) || self.shared.closing.load(Ordering::SeqCst)
    }

    /// Part 4 P4-D: only an agent that advertised session/load or session/resume continues this
    /// session in a later process; without either a new process starts an empty conversation.
    fn is_resumable(&self) -> bool {
        self.shared
            .init
            .get()
            .is_some_and(|init| init.load_session || init.session_resume)
    }

    /// Part 4 P4-D (v1 ProviderSessionManager.ts:1839: an unload kills background terminals):
    /// work that ends with this process and that the host cannot see. A client terminal whose
    /// command still runs after its turn (stopping the session disposes it), an in-flight
    /// MCP-over-ACP call, a wake the agent sent that is still buffered here, a turn start or open
    /// request, a running subagent, or a turn/outliving command this driver still holds open.
    fn has_pending_background_work(&self) -> bool {
        if self
            .shared
            .terminals
            .as_ref()
            .is_some_and(|terminals| terminals.has_running())
            || self
                .shared
                .mcp_over_acp
                .get()
                .is_some_and(|bridge| bridge.has_in_flight())
        {
            return true;
        }
        let mut state = self.shared.state();
        state.has_pending_work(
            std::time::Instant::now(),
            self.shared.background_command_hold,
        )
    }

    async fn shutdown(&self) {
        self.shared.stop("shutdown".into()).await;
    }

    async fn shutdown_for_idle_reclaim(&self) {
        self.shared.stop_for_idle_reclaim().await;
    }
    /// `shared_teardown.rs` `force_stop`: TERM, then KILL within 300 ms, the leader reaped. The wait is
    /// capped (a stuck MCP bridge or terminal dispose keeps running in the background): the thread's actor
    /// awaits this, and its stop that follows kills the process group if it is still there.
    async fn force_shutdown(&self, reason: &str) {
        let shared = Arc::clone(&self.shared);
        let reason = reason.to_owned();
        let teardown = tokio::spawn(async move { shared.force_stop(reason).await });
        let _ = tokio::time::timeout(FORCE_SHUTDOWN_CAP, teardown).await;
    }
}

/// How long [AcpSession]'s `force_shutdown` waits for its teardown.
const FORCE_SHUTDOWN_CAP: Duration = Duration::from_secs(2);
