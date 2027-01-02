//! JSON-RPC to the agent, notifications, flavor events and `session/update`.

use super::*;

impl Shared {
    pub(super) fn conn(&self) -> Result<&Conn, EngineError> {
        self.conn
            .get()
            .ok_or_else(|| EngineError::Transport("ACP connection is not open".into()))
    }

    pub(super) fn session_id(&self) -> String {
        self.session_id.get().cloned().unwrap_or_default()
    }

    /// Send a request and wait for its JSON answer.
    pub(super) async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, agent_client_protocol::Error> {
        let conn = self
            .conn
            .get()
            .ok_or_else(agent_client_protocol::Error::internal_error)?;
        let message = UntypedMessage::new(method, params)?;
        match tokio::time::timeout(timeout, conn.send_request(message).block_task()).await {
            Ok(result) => result,
            Err(_) => Err(agent_client_protocol::Error::new(
                agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                format!("{method} timed out after {} s", timeout.as_secs()),
            )),
        }
    }

    /// [Self::request] whose write carries GOAT memory: with a gate, the request is written only
    /// under a permit of it (see [crate::send_gate]). The deadline covers the gate wait too; a
    /// request still waiting at its deadline is never written. A refusal writes nothing, marks the
    /// session refused ([Self::send_refused]) and is an error here (never retried).
    pub(super) async fn request_gated(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        gate: Option<&Arc<dyn SendGate>>,
    ) -> Result<Value, agent_client_protocol::Error> {
        let Some(gate) = gate else {
            return self.request(method, params, timeout).await;
        };
        let conn = self
            .conn
            .get()
            .ok_or_else(agent_client_protocol::Error::internal_error)?;
        let prepared = conn.prepare_request(UntypedMessage::new(method, params)?);
        let id = serde_json::to_string(prepared.raw_id()).unwrap_or_default();
        let verdict = self.gated.register(id.clone(), Arc::clone(gate));
        let response = prepared.block_task();
        let refusal = || {
            self.send_refused.store(true, Ordering::SeqCst);
            agent_client_protocol::Error::new(
                agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                format!("{method}: {SEND_REFUSED_MEMORY_WITHDRAWN}"),
            )
        };
        let answer = async {
            tokio::pin!(response);
            tokio::pin!(verdict);
            tokio::select! {
                biased;
                sent = &mut verdict => match sent {
                    Ok(crate::send_gate::Sent::Written) => response.await,
                    Ok(crate::send_gate::Sent::Refused) => Err(refusal()),
                    // Only a turn's prompt carries a check before its write; kept exhaustive.
                    Ok(crate::send_gate::Sent::Withdrawn) => Err(agent_client_protocol::Error::new(
                        agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                        format!("{method} was withdrawn before it was sent"),
                    )),
                    Ok(crate::send_gate::Sent::WriteFailed) | Err(_) => Err(
                        agent_client_protocol::Error::new(
                            agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                            format!("{method} was not sent: the ACP connection closed"),
                        ),
                    ),
                },
                // Answered (so written), or failed before the writer's verdict (the connection
                // closed or it was never published): then it is dropped unwritten.
                answer = &mut response => {
                    if answer.is_err() {
                        self.gated.forget(&id);
                        if verdict.try_recv() == Ok(crate::send_gate::Sent::Refused) {
                            return Err(refusal());
                        }
                    }
                    answer
                }
            }
        };
        match tokio::time::timeout(timeout, answer).await {
            Ok(result) => result,
            Err(_) => Err(agent_client_protocol::Error::new(
                agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                format!("{method} timed out after {} s", timeout.as_secs()),
            )),
        }
    }

    pub(super) fn scrub_error_text(&self, text: &str) -> String {
        let clean = crate::stderr::sanitize_error_text(text, &self.extra_secrets);
        self.tool_redaction.scrub_text(&clean)
    }

    pub(super) fn notify(&self, method: &str, params: Value) -> Result<(), EngineError> {
        let message = UntypedMessage::new(method, params)
            .map_err(|e| EngineError::Transport(e.to_string()))?;
        self.conn()?
            .send_notification(message)
            .map_err(|e| EngineError::Transport(e.to_string()))
    }

    // ---- inbound -------------------------------------------------------------------------

    pub(super) fn on_notification(self: &Arc<Self>, method: &str, params: Value) {
        // An update says itself whether it is work; anything else the agent sends counts as such.
        if quota::is_benign_internal_summary(method) {
            return;
        }
        if method == "quota/status_update" {
            self.apply_quota_snapshot(&params);
            return;
        }
        if method != "session/update" {
            self.note_agent_work();
        }
        if let ("mcp/message", Some(bridge)) = (method, self.mcp_over_acp.get().cloned()) {
            tokio::spawn(async move {
                let _ = bridge.notify(&params).await;
            });
            return;
        }
        match method {
            "session/update" => {
                let params = normalize_v1_session_update(params);
                if params
                    .pointer("/update/sessionUpdate")
                    .and_then(Value::as_str)
                    .is_some_and(quota::is_benign_internal_summary)
                {
                    return;
                }
                if !matches!(
                    self.state().v2_resume.on_update(&params),
                    v2_resume::ResumeUpdateAction::PassThrough
                ) {
                    return;
                }
                // P0 replay suppression: unconditionally drop explicit replay notifications
                // (`_meta.isReplay`, `update._meta.isReplay`, `update.isReplay`) even mid-turn,
                // and drop all non-metadata updates during `session/load` / startup / before the
                // first live `session/prompt` turn starts so historical replay chunks can NEVER
                // leak into live turns, `call_records`, `unread_tool_calls`, or `subagents`.
                let pre_turn = self.loading_session.load(Ordering::SeqCst)
                    || self.session_id.get().is_none()
                    || !self.any_turn_started.load(Ordering::SeqCst);
                if should_drop_session_update(&params, pre_turn) {
                    return;
                }
                self.deliver_live_session_update(params);
            }
            "elicitation/complete" | "session/elicitation/complete" => {
                if let Some(id) = str_field(&params, "elicitationId")
                    && self.matches_elicitation_session(&params)
                {
                    self.release_url_wait(id, false);
                }
            }
            _ => {
                let events = self.flavor.ext_notification(method, &params);
                let had_events = !events.is_empty();
                for event in events {
                    self.on_flavor_event(event);
                }
                if had_events {
                    self.rearm_deferred_finalize();
                    self.rearm_idle_settlement();
                    self.rearm_transcript_settlement();
                }
            }
        }
    }

    pub(super) fn on_flavor_event(self: &Arc<Self>, event: FlavorEvent) {
        match event {
            FlavorEvent::SessionUpdate(mut params) => {
                if let Some(update) = params.get_mut("update").and_then(Value::as_object_mut)
                    && update.get("sessionUpdate").and_then(Value::as_str) == Some("notice")
                {
                    for key in ["title", "description"] {
                        if let Some(text) = update.get(key).and_then(Value::as_str) {
                            update.insert(key.into(), json!(self.scrub_error_text(text)));
                        }
                    }
                }
                let _ = self.on_session_update(&params);
            }
            FlavorEvent::Notice { message, warning } => {
                let message = self.scrub_error_text(&message);
                let mut out = Vec::new();
                {
                    let mut state = self.state();
                    if let Some(turn) = state.turn.as_mut() {
                        turn.projector.notice(message, warning, &mut out);
                    }
                }
                for event in out {
                    emit(self, event);
                }
            }
            FlavorEvent::ProviderRetry {
                session_id,
                failure,
                retry,
            } => self.provider_retry(&session_id, failure, retry),
            FlavorEvent::AuthUrl(url) => self.auth_required(Some(url), None),
            FlavorEvent::PromptComplete {
                session_id,
                prompt_id,
                stop_reason,
            } => {
                // v1 xaiAcpExtension.ts:1381-1390: only a pending prompt of this session settles
                // (round 7 part 4.2). One session has at most one prompt pending here, which is
                // v1's "exactly one pending" rule for a notification without a prompt id.
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let current = self
                    .state()
                    .turn
                    .as_ref()
                    .map(|t| (t.turn_id.clone(), t.prompt_seq));
                if let Some((turn_id, seq)) = current
                    && prompt_id.is_none_or(|id| id == prompt_id_of(&turn_id, seq))
                {
                    self.settle(&turn_id, seq, Ok(json!({ "stopReason": stop_reason })));
                }
            }
            FlavorEvent::PromptFailed {
                session_id,
                prompt_id,
                message,
            } => {
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let current = self
                    .state()
                    .turn
                    .as_ref()
                    .map(|t| (t.turn_id.clone(), t.prompt_seq));
                if let Some((turn_id, seq)) = current
                    && prompt_id.is_none_or(|id| id == prompt_id_of(&turn_id, seq))
                {
                    self.settle(&turn_id, seq, Err(self.scrub_error_text(&message)));
                }
            }
            FlavorEvent::PromptUsageLimited {
                session_id,
                prompt_id,
                message,
                reset_at,
            } => {
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let current = self
                    .state()
                    .turn
                    .as_ref()
                    .map(|t| (t.turn_id.clone(), t.prompt_seq));
                if let Some((turn_id, seq)) = current
                    && prompt_id.is_none_or(|id| id == prompt_id_of(&turn_id, seq))
                {
                    emit(
                        self,
                        crate::usage_limit::rate_limited_event(reset_at.as_deref()),
                    );
                    self.settle_with_options(
                        &turn_id,
                        seq,
                        Err(message.clone()),
                        false,
                        Some((message, reset_at)),
                    );
                }
            }
            FlavorEvent::FinishSubagent {
                session_id,
                child_session_id,
                status,
                result,
            } => {
                // v1 adapter.ts:5431-5439: only for the session this runtime serves.
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let mut out = Vec::new();
                {
                    let mut guard = self.state();
                    let state = &mut *guard;
                    let mut turn = state.turn.as_mut().map(|t| TurnRef {
                        turn_id: &t.turn_id,
                        projector: &mut t.projector,
                    });
                    state.subagents.finish(
                        self.flavor.as_ref(),
                        &child_session_id,
                        status,
                        result,
                        &mut turn,
                        &mut out,
                    );
                }
                for event in out {
                    emit(self, event);
                }
            }
            FlavorEvent::BackgroundTask {
                session_id,
                task_id,
                status,
                output,
            } => {
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let mut out = Vec::new();
                if let Some(turn) = self.state().turn.as_mut() {
                    turn.projector
                        .background_task(&task_id, status, output.as_deref(), &mut out);
                }
                for event in out {
                    emit(self, event);
                }
            }
            FlavorEvent::ForegroundWork {
                session_id,
                running,
            } => {
                // v1 adapter.ts:5440-5478: idle after running during the turn completes it.
                if self.session_id.get() != Some(&session_id) {
                    return;
                }
                let settle = {
                    let mut state = self.state();
                    match state.turn.as_mut() {
                        Some(turn) if !turn.interrupted => {
                            if running {
                                turn.work_accepted = true;
                                None
                            } else if turn.work_accepted {
                                Some((turn.turn_id.clone(), turn.prompt_seq))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                };
                if let Some((turn_id, seq)) = settle {
                    self.settle(&turn_id, seq, Ok(json!({ "stopReason": "end_turn" })));
                }
            }
        }
    }

    pub(super) fn auth_required(&self, url: Option<String>, message: Option<String>) {
        if self.probe || self.suppress_instance_notifications {
            self.flavor.sign_in_required();
        } else {
            self.flavor
                .sign_in_required_for_instance(&self.provider_instance_key);
        }
        let turn_id = self.state().turn.as_ref().map(|t| t.turn_id.clone());
        let message =
            message.unwrap_or_else(|| format!("Sign in to {} to continue.", self.flavor.driver()));
        emit(
            self,
            EngineEvent::AuthRequired {
                turn_id,
                url,
                message,
                key: None,
            },
        );
    }

    /// v1 `followsAgentWorkState` (adapter.ts:499-502): only on negotiated ACP v2.
    pub(super) fn native_children(&self) -> bool {
        self.flavor.follows_agent_work_state()
            && self.init.get().is_some_and(|i| i.protocol_version == 2)
    }

    pub(super) fn on_session_update(self: &Arc<Self>, params: &Value) -> bool {
        let _gate = self.wake_gate.lock().expect("wake gate");
        self.on_session_update_inner(params, false)
    }

    pub(super) fn on_session_update_inner(self: &Arc<Self>, params: &Value, replay: bool) -> bool {
        // v1 makeUndecodableNotificationHandler (autoAcceptEdits.ts:133-155): what an unreadable
        // update may have changed stays unknown to auto-accept (final review finding 2).
        if let Some((session, tool_call)) = unread_tool_call_update(params) {
            self.state()
                .unread_tool_calls
                .add(session.as_deref(), tool_call.as_deref());
        }
        // v1 adapter.ts:4873-4879: a tool call's embedded terminal shows that terminal's output.
        let resolved = self.terminals.as_ref().and_then(|terminals| {
            crate::client_terminals::resolve_embedded_terminals(params, terminals)
        });
        let params = resolved.as_ref().unwrap_or(params);
        let Some(update) = params.get("update") else {
            return false;
        };
        // Updates of other sessions are the agent's subagents (v1 adapter.ts:3817-3879). Some
        // runtimes (e.g. `agy_acp_server 1.5.20`) emit child tool updates on the root `sessionId`
        // with `<childUuid>:<callId>` as `toolCallId`; route those through `child_update` too.
        let session = text_field(params, "sessionId");
        let child = session
            .as_deref()
            .filter(|s| self.session_id.get().is_some_and(|own| own != s))
            .map(str::to_owned)
            .or_else(|| {
                let own = self.session_id.get().map(String::as_str)?;
                if session.as_deref() != Some(own) {
                    return None;
                }
                self.flavor
                    .subagent_tool_session(update)
                    .filter(|child_session| !child_session.eq_ignore_ascii_case(own))
            });
        // v1 adapter.ts:3880-3899: the wake belongs to a new provider turn.
        if child.is_none() && session.as_deref() == self.session_id.get().map(String::as_str) {
            self.forget_reported_outliving(update);
        }
        let (continuation, held, idle, quarantined, finish) = {
            let state = self.state();
            let finish = match state.turn.as_ref() {
                Some(_) if state.wake.as_ref().is_some_and(|wake| wake.offered) => None,
                Some(turn) if turn.prompt_settled.is_some() => Some((
                    turn.turn_id.clone(),
                    turn.prompt_seq,
                    (!deferred_work(&state, turn))
                        .then(|| turn.prompt_settled.clone())
                        .flatten(),
                )),
                _ => None,
            };
            (
                state.turn.as_ref().is_some_and(|turn| turn.continuation),
                state.wake.is_some(),
                state.turn.is_none(),
                state.stopped_wake_quarantine,
                finish,
            )
        };
        let is_wake = self.flavor.is_wake_notification(params);
        let generic_wake = idle
            && self
                .init
                .get()
                .is_some_and(|init| self.flavor.enables_post_settle_continuation(init));
        if !replay
            && is_wake
            && quarantined
            && child.is_none()
            && session.as_deref() == self.session_id.get().map(String::as_str)
        {
            return false;
        }
        if !replay
            && !continuation
            && child.is_none()
            && (is_wake || held && idle || generic_wake)
            && session.as_deref() == self.session_id.get().map(String::as_str)
        {
            if let Some((turn_id, seq, Some(result))) = finish {
                self.finalize(&turn_id, seq, result);
            }
            let mut state = self.state();
            if state.stopped_wake_quarantine {
                return false;
            }
            let background_running = state
                .turn
                .as_ref()
                .is_some_and(|turn| turn.prompt_settled.is_some() && deferred_work(&state, turn));
            if state.turn.is_none() || held && is_wake || background_running {
                if generic_wake
                    && !is_wake
                    && let Some(wake) = state.wake.as_mut()
                {
                    wake.note_generic_frame(std::time::Instant::now(), GENERIC_WAKE_QUIET);
                }
                let (evidence, result) = crate::wake::evidence(params, self.flavor.as_ref());
                if !evidence || !crate::wake::should_buffer(params, background_running) {
                    return false;
                }
                if state.wake.is_none() {
                    let key = format!("wake:{}", uuid::Uuid::new_v4());
                    state.wake = Some(HeldWake {
                        key,
                        buffer: Default::default(),
                        offered: false,
                        last_generic_frame: None,
                        new_generic_cycle: false,
                        generic_replacements: 0,
                    });
                }
                let wake = state.wake.as_mut().expect("wake");
                if generic_wake && !is_wake && wake.last_generic_frame.is_none() {
                    wake.note_generic_frame(std::time::Instant::now(), GENERIC_WAKE_QUIET);
                }
                // v1 adapter.ts:3071-3081 keeps one offer. GOAT 2's host can drop a queued
                // offer without notifying us, so a new wake replaces it with a fresh key.
                let admitted = wake.buffer.append(params.clone(), result);
                if result
                    && !background_running
                    && ((!wake.offered && admitted)
                        || (wake.offered
                            && (is_wake
                                || (wake.new_generic_cycle
                                    && wake.generic_replacements < MAX_GENERIC_WAKE_REPLACEMENTS))))
                {
                    if wake.offered {
                        wake.key = format!("wake:{}", uuid::Uuid::new_v4());
                        if !is_wake {
                            wake.generic_replacements += 1;
                        }
                    }
                    wake.offered = true;
                    wake.new_generic_cycle = false;
                    emit(
                        self,
                        EngineEvent::ContinuationRequested {
                            key: wake.key.clone(),
                            text: "The agent continued after background work finished.".into(),
                            trigger: None,
                        },
                    );
                }
                return false;
            }
        }
        let native_children = self.native_children();
        let negotiated_v2 = self.init.get().is_some_and(|i| i.protocol_version == 2);
        let flavor = self.flavor.as_ref();
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // Extract standard ACP v2 subagent_update / session_message frames for any ACP v2 agent,
        // decoupled from follows_agent_work_state() (which stays scoped to provisional tool rows).
        let subagent_event = negotiated_v2
            .then(|| flavor.extract_subagent_session_event(params))
            .flatten();
        let subagent_frame = subagent_event.is_some();
        let mut counts_as_activity = true;
        let mut out = Vec::new();
        let mut updated_config_options: Option<Vec<Value>> = None;
        {
            let mut guard = self.state();
            let state = &mut *guard;
            Self::note_v2_update_metadata(
                state,
                params,
                update,
                kind,
                session.as_deref(),
                self.session_id.get().map(String::as_str),
            );
            if kind == "session_rewound"
                && child.is_none()
                && let Some(cursor_id) =
                    text_field(update, "cursorId").or_else(|| text_field(params, "cursorId"))
            {
                let _ = rewind::apply_rewind_cursor_locked(state, &cursor_id);
                return false;
            }
            // v1 adapter.ts:3911-3929: drop a v2 agent's echoed prompt before user-message
            // handlers see it.
            if subagent_event.is_none()
                && child.is_none()
                && matches!(kind, "user_message" | "user_message_chunk")
                && state
                    .turn
                    .as_mut()
                    .is_some_and(|turn| turn.consumes_echoed_prompt(kind, update))
            {
                return false;
            }
            // Drop Antigravity's generic `"stopped due to server restart"` wire notice on the
            // first resumed turn after a verified planned idle reclaim (idle_resume.rs).
            if subagent_event.is_none()
                && child.is_none()
                && kind == "notice"
                && state.turn.as_ref().is_some_and(|turn| {
                    state.suppress_false_restart_notice_turn_id.as_deref()
                        == Some(turn.turn_id.as_str())
                })
                && idle_resume::is_false_server_restart_notice(update)
            {
                return false;
            }
            // ACP: after session/cancel the agent may still report what it was doing until it
            // answers the prompt; those updates belong to the turn.
            let mut updated_tool_id: Option<String> = None;
            let mut handled_root_tool: Option<(bool, Option<String>)> = None;
            let mut user_wake_text: Option<String> = None;
            let mut substantive_turn_output = false;
            let mut assistant_message_output = false;
            let mut pending_usage_update: Option<prompt_usage::PendingUsageUpdate> = None;
            // The agent's own update of the root session (not a subagent's or a child session's).
            let root_update = subagent_event.is_none() && child.is_none();
            if root_update && let Some(turn) = state.turn.as_mut() {
                turn.before_root_update(kind, update, &mut out);
                // Metadata can arrive before the prompt is written, and a refused prompt drops the turn.
                if !is_startup_metadata_update(params)
                    && std::mem::take(&mut state.goat_tools_missing)
                {
                    let message = mcp_ready::MISSING_TOOLS_NOTICE.to_owned();
                    turn.projector.notice(message, true, &mut out);
                }
            }
            {
                let mut turn = state.turn.as_mut().map(|t| TurnRef {
                    turn_id: &t.turn_id,
                    projector: &mut t.projector,
                });
                if let Some(event) = subagent_event {
                    state
                        .subagents
                        .session_event(flavor, event, &mut turn, &mut out);
                } else if let Some(child) = &child {
                    state.subagents.child_update(
                        flavor,
                        native_children || (negotiated_v2 && flavor.child_sessions_are_subagents()),
                        child,
                        update,
                        &mut turn,
                        &mut out,
                    );
                } else {
                    match kind {
                        "current_mode_update" => {
                            counts_as_activity = false;
                            if let (Some(modes), Some(id)) =
                                (state.modes.as_mut(), text_field(update, "currentModeId"))
                            {
                                modes.current_mode_id = id;
                            }
                        }
                        "config_option_update" => {
                            counts_as_activity = false;
                            if let Some(options) =
                                update.get("configOptions").and_then(Value::as_array)
                            {
                                let filtered = wire_safety::filter_valid_config_options(options);
                                prompt_usage::apply_config_option_model_update(
                                    state, &filtered, true,
                                );
                                updated_config_options = Some(filtered);
                            }
                            self.advertised.send_modify(|n| *n += 1);
                        }
                        "available_commands_update" => {
                            counts_as_activity = false;
                            state.available_commands = Some(
                                update
                                    .get("availableCommands")
                                    .and_then(Value::as_array)
                                    .cloned()
                                    .unwrap_or_default(),
                            );
                            flavor.available_commands_updated(
                                &self.provider_instance_key,
                                state.available_commands.as_deref().unwrap_or_default(),
                            );
                            if let Some(session_id) = session.as_ref() {
                                out.push(provider_catalog_event(
                                    &self.provider_instance_id,
                                    session_id,
                                    self.provider_catalog_epoch,
                                    state.available_commands.as_deref().unwrap_or_default(),
                                ));
                            }
                            self.advertised.send_modify(|n| *n += 1);
                            // The turn still shows the commands (v1 projects them too).
                            if let Some(turn) = turn.as_mut() {
                                turn.projector.apply(update, &mut out);
                            }
                        }
                        "usage_update" | "session_info_update" => {
                            counts_as_activity = false;
                            if kind == "usage_update" {
                                let size = update
                                    .get("size")
                                    .and_then(Value::as_u64)
                                    .filter(|s| *s > 0);
                                if let Some(size) = size {
                                    state.context_size = Some(size);
                                }
                                let used = update.get("used").and_then(Value::as_u64);
                                let cost = update.get("cost").and_then(|c| {
                                    serde_json::from_value::<goat2_contracts::TokenUsageCost>(
                                        c.clone(),
                                    )
                                    .ok()
                                });
                                let breakdown = update
                                    .get("usage")
                                    .and_then(|u| prompt_usage::parse_acp_usage(u, flavor.driver()))
                                    .or_else(|| {
                                        prompt_usage::parse_acp_usage(update, flavor.driver())
                                    });
                                if used.is_some() || breakdown.is_some() {
                                    pending_usage_update = Some(prompt_usage::PendingUsageUpdate {
                                        used,
                                        size,
                                        cost,
                                        breakdown,
                                    });
                                }
                            }
                            if let Some(turn) = turn.as_mut() {
                                turn.projector.apply(update, &mut out);
                            }
                        }
                        "tool_call" | "tool_call_update" => {
                            let route = state.subagents.root_tool(
                                flavor,
                                native_children,
                                update,
                                &mut turn,
                                &mut out,
                            );
                            match (route, turn.as_mut()) {
                                (ToolRoute::Project(update), Some(turn)) => {
                                    updated_tool_id = text_field(&update, "toolCallId");
                                    turn.projector.apply(&update, &mut out);
                                    substantive_turn_output = true;
                                }
                                (ToolRoute::Handled, Some(_)) => {
                                    handled_root_tool = Some((
                                        kind == "tool_call",
                                        text_field(update, "toolCallId"),
                                    ));
                                }
                                _ => {}
                            }
                        }
                        // v1 adapter.ts:4047-4111: injected user text carries background output (the
                        // projector's) and subagent ends (the tracker's, also after the turn).
                        "user_message_chunk" | "user_message" => {
                            if kind == "user_message_chunk"
                                && let Some(turn) = turn.as_mut()
                            {
                                turn.projector.apply(update, &mut out);
                            }
                            user_wake_text = user_message_text(update.get("content"));
                            if kind == "user_message_chunk"
                                && let Some(text) = user_wake_text.as_deref()
                            {
                                state
                                    .subagents
                                    .injected_user_text(flavor, text, &mut turn, &mut out);
                            }
                        }
                        "agent_message_chunk" | "agent_message" => {
                            if let Some(turn) = turn.as_mut() {
                                let seq_before = turn.projector.assistant_text_seq();
                                turn.projector.apply(update, &mut out);
                                if turn.projector.assistant_text_seq() > seq_before {
                                    substantive_turn_output = true;
                                    assistant_message_output = true;
                                }
                            }
                        }
                        _ => {
                            if let Some(turn) = turn.as_mut() {
                                turn.projector.apply(update, &mut out);
                            }
                        }
                    }
                }
            }
            let no_pending_request = state.pending.is_empty();
            if let Some(active) = state.turn.as_mut() {
                // An image is output of the model step like text ([ActiveTurn::before_root_update]).
                if assistant_message_output {
                    active.steps.on_root_output(true, false, false);
                }
                if let Some((is_start, tool_id)) = handled_root_tool {
                    active
                        .steps
                        .on_non_completing_root_tool(is_start, tool_id.as_deref());
                }
                // The agent's step message on this turn's root output: a fork from this turn
                // forks at it (src/engine/fork.rs).
                if !subagent_frame
                    && child.is_none()
                    && matches!(
                        kind,
                        "agent_message_chunk"
                            | "agent_message"
                            | "agent_thought_chunk"
                            | "agent_thought"
                    )
                    && let Some(message_id) = update
                        .get("messageId")
                        .and_then(Value::as_str)
                        .filter(|id| !id.trim().is_empty())
                    && active.last_message_id.as_deref() != Some(message_id)
                {
                    active.last_message_id = Some(message_id.to_owned());
                    if self
                        .init
                        .get()
                        .is_some_and(|init| flavor.forks_at_message(init))
                    {
                        self.fork_points
                            .record(&self.session_id(), &active.turn_id, message_id);
                    }
                }
                if let Some(update) = pending_usage_update
                    && !active.token_usage_emitted
                {
                    let existing = active.pending_token_usage.take();
                    active.pending_token_usage =
                        prompt_usage::merge_usage_update(existing, update, state.context_size);
                }
                let mut completed_tool_step: Option<u64> = None;
                if root_update && kind == "usage_update" {
                    completed_tool_step = active.end_model_step(&mut out);
                }
                if substantive_turn_output {
                    if !active.has_earlier_in_flight_prompt() {
                        active.transcript_settle_armed = true;
                    }
                    if !active.schedule_tool_calls.is_empty() {
                        active.schedule_settle_ready = true;
                    }
                }
                // NEW-P1-STEER: assistant reply text arriving after every prior prompt RPC
                // finished proves the agent read and answered the steer (without violating
                // STEER-01 when a tool_call/echo precedes a silent permission refusal). Nothing
                // settles while a permission or question waits for the person: a decline must
                // still be able to cancel the steer.
                if assistant_message_output
                    && !active.interrupted
                    && no_pending_request
                    && active.permission_decline_without_reply().is_none()
                {
                    let completed_steers = active.take_steers_consumed_by_reply();
                    if !completed_steers.is_empty() {
                        out.push(EngineEvent::SteerUpdated {
                            turn_id: active.turn_id.clone(),
                            input_ids: completed_steers,
                            status: SteerStatus::Completed,
                        });
                    }
                }
                if let Some(text) = user_wake_text.as_deref() {
                    for (task_id, status) in flavor.ended_background_command_tasks(text) {
                        active.background_command_tasks.remove(&task_id);
                        // The command handed to this task ends with it (GOAT 1 #3822).
                        active
                            .projector
                            .background_task(&task_id, status, None, &mut out);
                    }
                }
                // Native background tasks this tool call ended (a report or a kill): their
                // commands end with them, so a run held open for them can finish (GOAT 1 #3822).
                let mut ended = Vec::new();
                if let Some(tool_id) = updated_tool_id
                    && let Some(tool) = active.projector.tool(&tool_id)
                {
                    let is_schedule_tool = flavor.is_turn_holding_schedule_tool(tool);
                    if is_schedule_tool {
                        active.schedule_tool_calls.insert(tool.tool_call_id.clone());
                        active.schedule_settle_ready = true;
                    } else if tool.status.as_deref() == Some("failed") {
                        active.schedule_tool_calls.remove(&tool.tool_call_id);
                    }
                    let tool_call_id = tool.tool_call_id.clone();
                    let tool_status = tool.status.clone();
                    let is_terminal = tool.is_terminal();
                    if is_terminal {
                        if let Some(task_id) = flavor.background_command_task_id(tool) {
                            if task_id == tool.tool_call_id {
                                active
                                    .unnamed_background_command_tasks
                                    .insert(task_id.clone());
                            }
                            active.background_command_tasks.insert(task_id);
                        }
                        if let Some(task_id) = flavor.cleared_background_command_task_id(tool)
                            && active
                                .processed_task_kills
                                .insert(tool.tool_call_id.clone())
                        {
                            ended.push((task_id, BackgroundStatus::Completed));
                        }
                        ended.extend(
                            flavor
                                .background_task_completions(tool)
                                .into_iter()
                                .filter(|c| c.status != BackgroundStatus::Running)
                                .map(|c| (c.task_id, c.status)),
                        );
                    }
                    if root_update {
                        if is_schedule_tool {
                            active.steps.on_non_completing_root_tool(
                                kind == "tool_call",
                                Some(&tool_call_id),
                            );
                        } else if let Some(step_idx) = active
                            .steps
                            .on_root_tool_update(&tool_call_id, tool_status.as_deref())
                        {
                            completed_tool_step = Some(
                                completed_tool_step.map_or(step_idx, |prev| prev.max(step_idx)),
                            );
                        }
                    }
                }
                if let Some(step_idx) = completed_tool_step
                    && !active.interrupted
                    && no_pending_request
                    && active.permission_decline_without_reply().is_none()
                    && !active
                        .projector
                        .has_running_tools_except(&active.schedule_tool_calls)
                {
                    let completed_steers = active.take_steers_consumed_by_tool_step(step_idx);
                    if !completed_steers.is_empty() {
                        out.push(EngineEvent::SteerUpdated {
                            turn_id: active.turn_id.clone(),
                            input_ids: completed_steers,
                            status: SteerStatus::Completed,
                        });
                    }
                }
                for (task_id, status) in ended {
                    active.background_command_tasks.remove(&task_id);
                    state.outliving_commands.forget(&task_id);
                    active
                        .projector
                        .background_task(&task_id, status, None, &mut out);
                }
                // Invalidate a pending quiet timer only on real activity (never on `usage_update`
                // or dropped prompt echoes) while holding the same lock that projects the frame.
                if counts_as_activity && active.prompt_settled.is_some() {
                    active.finalize_generation += 1;
                    active.last_deferred_update = std::time::Instant::now();
                }
            }
            // A tool can finish after usage_update with no later model output.
            if !replay
                && root_update
                && matches!(kind, "usage_update" | "tool_call" | "tool_call_update")
                && flavor.driver() == "antigravity"
                && self
                    .init
                    .get()
                    .is_some_and(|init| flavor.steers_with_prompt(init))
            {
                surface_background_hold(state, &mut out);
            }
        }
        if let Some(options) = updated_config_options {
            if self.probe || self.suppress_instance_notifications {
                self.flavor.config_options_updated(&options);
            } else {
                self.flavor
                    .config_options_updated_for_instance(&self.provider_instance_key, &options);
            }
        }
        for event in out {
            emit(self, event);
        }
        counts_as_activity
    }
}
