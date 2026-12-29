//! Agent-to-client requests: terminals, client execution and permission prompts.

use super::held_requests::{Filed, HeldRequest};
use super::*;
use crate::computer_use::{self, ComputerUseArbitration};

impl State {
    pub(super) fn in_plan_mode(&self) -> bool {
        is_plan_session_mode(self.modes.as_ref(), &self.config_options)
            || self.interaction_mode == Some(goat2_contracts::ProviderInteractionMode::Plan)
    }
}

impl Shared {
    pub(super) fn on_request(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        responder: ValueResponder,
    ) {
        // Any inbound agent-to-client request (MCP, fs/read, terminal, permission, elicitation,
        // extension) proves the agent is actively working or waiting on the client.
        self.note_agent_work();
        if (self.idle_turn_settlement.is_some() || self.transcript_settlement.is_some())
            && let Some(turn) = self.state().turn.as_mut()
        {
            turn.idle_generation += 1;
            if let Some(timer) = turn.idle_timer.take() {
                timer.abort();
            }
            turn.transcript_generation += 1;
            if let Some(timer) = turn.transcript_timer.take() {
                timer.abort();
            }
        }
        if let ("mcp/connect" | "mcp/message" | "mcp/disconnect", Some(bridge)) =
            (method, self.mcp_over_acp.get().cloned())
        {
            let method = method.to_owned();
            let shared = Arc::clone(self);
            tokio::spawn(async move {
                let result = match method.as_str() {
                    "mcp/connect" => bridge.connect(&params),
                    "mcp/message" => bridge.message(&params).await,
                    _ => bridge.disconnect(&params).await,
                };
                let _ = match result {
                    Ok(value) => responder.respond(value),
                    Err(message) => {
                        responder.respond_with_error(agent_client_protocol::Error::new(
                            agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                            message,
                        ))
                    }
                };
                shared.rearm_idle_settlement();
                shared.rearm_transcript_settlement();
            });
            return;
        }
        if self.text_generation {
            match text_generation_request_reply(method) {
                Some(reply) => {
                    let _ = responder.respond(reply);
                }
                None => {
                    let _ = responder.respond_with_error(agent_client_protocol::Error::new(
                        -32601,
                        "Tools and user input are disabled for text generation.",
                    ));
                }
            }
            return;
        }
        if self.strict_mcp_only_tools.is_some() && method != "session/request_permission" {
            match text_generation_request_reply(method) {
                Some(reply) => {
                    let _ = responder.respond(reply);
                }
                None => {
                    let _ = responder.respond_with_error(agent_client_protocol::Error::new(
                        -32601,
                        "Disabled in strict MCP sandbox.",
                    ));
                }
            }
            return;
        }
        match method {
            "session/request_permission" => self.on_permission(params, responder),
            "elicitation/create" => self.on_elicitation(params, responder, false),
            "session/elicitation" | "_session/elicitation" => {
                self.on_elicitation(params, responder, true)
            }
            // v1 adapter.ts:5081-5087 + #48738: the flavor's client file reader, with the thread's
            // folder, added workspace folders (`policy.extra_roots`), this session's attachments,
            // and host-resolved read-only skill roots.
            "fs/read_text_file" => {
                let policy = self.policy_now();
                let cwd = policy.cwd;
                let extra_roots: Vec<PathBuf> =
                    policy.extra_roots.into_iter().map(PathBuf::from).collect();
                let attachments = self.attachment_files.lock().expect("attachments").clone();
                let readable_roots =
                    readable_roots_for_client_read(&attachments, &self.skill_read_roots);
                match self.flavor.read_text_file(
                    &params,
                    cwd.as_deref(),
                    &extra_roots,
                    &readable_roots,
                ) {
                    None => {
                        let _ = responder
                            .respond_with_error(agent_client_protocol::Error::method_not_found());
                    }
                    Some(read) => {
                        let _ = match read.response {
                            Ok(value) => responder.respond(value),
                            Err((code, message)) => responder.respond_with_error(
                                agent_client_protocol::Error::new(code, message),
                            ),
                        };
                        for event in read.events {
                            self.on_flavor_event(event);
                        }
                    }
                }
            }
            "terminal/create"
            | "terminal/output"
            | "terminal/wait_for_exit"
            | "terminal/kill"
            | "terminal/release"
                if self.terminals.is_some() =>
            {
                self.on_terminal_request(method, params, responder);
            }
            _ => match self.flavor.ext_request_action(method, &params) {
                ExtRequest::Respond(result) => {
                    let _ = responder.respond(result);
                }
                ExtRequest::RespondWithEvents { response, events } => {
                    for event in events {
                        self.on_flavor_event(event);
                    }
                    let _ = responder.respond(response);
                }
                ExtRequest::Unhandled => {
                    let _ = responder
                        .respond_with_error(agent_client_protocol::Error::method_not_found());
                }
                ExtRequest::CapturePlan {
                    markdown,
                    fallback,
                    response,
                } => {
                    let mut out = Vec::new();
                    if let Some(turn) = self.state().turn.as_mut() {
                        // v1 `extractXAiExitPlanMarkdown(params, lastProposedPlanMarkdown)`.
                        let markdown = markdown
                            .or_else(|| turn.projector.last_proposed_plan())
                            .unwrap_or(fallback);
                        turn.projector.proposed_plan(markdown, &mut out);
                    }
                    for event in out {
                        emit(self, event);
                    }
                    let _ = responder.respond(response);
                }
                ExtRequest::ReviewPlan {
                    markdown,
                    fallback,
                    native_id,
                    summary,
                    questions,
                    answer,
                } => {
                    let mut out = Vec::new();
                    if let Some(turn) = self.state().turn.as_mut() {
                        let markdown = markdown
                            .or_else(|| turn.projector.last_proposed_plan())
                            .unwrap_or(fallback);
                        turn.projector.proposed_plan(markdown, &mut out);
                    }
                    for event in out {
                        emit(self, event);
                    }
                    self.on_ext_question(
                        native_id,
                        summary,
                        questions,
                        answer,
                        self.provider_native_request(&params),
                        responder,
                    );
                }
                ExtRequest::AskUser {
                    native_id,
                    summary,
                    questions,
                    answer,
                } => self.on_ext_question(
                    native_id,
                    summary,
                    questions,
                    answer,
                    self.provider_native_request(&params),
                    responder,
                ),
            },
        }
        self.answer_repeated_requests();
        self.journal_requests();
        self.rearm_idle_settlement();
        self.rearm_transcript_settlement();
    }

    /// v1 `wireAcpRuntimeTerminalHandlers` (adapter.ts:4950-4961).
    pub(super) fn on_terminal_request(
        &self,
        method: &str,
        params: Value,
        responder: ValueResponder,
    ) {
        let Some(terminals) = self.terminals.clone() else {
            return;
        };
        if self.strict_mcp_only_tools.is_some() && method != "session/request_permission" {
            match text_generation_request_reply(method) {
                Some(reply) => {
                    let _ = responder.respond(reply);
                }
                None => {
                    let _ = responder.respond_with_error(agent_client_protocol::Error::new(
                        -32601,
                        "Disabled in strict MCP sandbox.",
                    ));
                }
            }
            return;
        }
        match method {
            "terminal/create" => {
                let result = self
                    .allow_client_execute()
                    .and_then(|()| terminals.create(&params));
                respond_terminal(responder, result);
            }
            "terminal/output" => match terminals.output(&params) {
                Ok(output) => {
                    tokio::spawn(async move {
                        respond_terminal(responder, Ok(output.await));
                    });
                }
                Err(error) => respond_terminal(responder, Err(error)),
            },
            "terminal/kill" => respond_terminal(responder, terminals.kill(&params)),
            "terminal/wait_for_exit" => {
                tokio::spawn(async move {
                    respond_terminal(responder, terminals.wait_for_exit(&params).await);
                });
            }
            _ => {
                tokio::spawn(async move {
                    respond_terminal(responder, terminals.release(&params).await);
                });
            }
        }
    }

    /// v1 `guardClientTerminalCreate` (adapter.ts:4916-4948): client terminals run with GOAT's
    /// privileges, so the thread's policy decides; under an asking policy an approved `execute`
    /// permission of this turn (or one accepted for the session) opens them.
    pub(super) fn allow_client_execute(
        &self,
    ) -> Result<(), crate::client_terminals::TerminalError> {
        let policy = self.policy.lock().expect("policy").clone();
        let disposition = crate::policy::operation_disposition(
            &policy,
            Some("execute"),
            &crate::policy::ChangedPaths::Known(Vec::new()),
        );
        let turn = self.state().turn.as_ref().map(|t| t.turn_id.clone());
        let granted = self
            .execute_grants
            .lock()
            .expect("grants")
            .allows(turn.as_deref());
        let message = match disposition {
            Disposition::Allow => return Ok(()),
            Disposition::Ask if granted => return Ok(()),
            Disposition::Ask => {
                "The active GOAT runtime policy requires approval for terminal/create. Request permission with session/request_permission before retrying."
            }
            Disposition::Deny => "The active GOAT runtime policy does not allow terminal/create.",
        };
        Err((-32603, message.to_owned()))
    }

    pub(super) fn provider_native_request(&self, params: &Value) -> bool {
        let request_session = text_field(params, "sessionId").unwrap_or_default();
        let root_session = self.session_id.get().cloned().unwrap_or_default();
        request_session != root_session
    }

    /// The turn that started the subagent still running in the child session `child`. None: no
    /// running subagent is known there.
    fn running_subagent_turn(&self, state: &State, child: &str) -> Option<String> {
        if !state.subagents.has_running() {
            return None;
        }
        (1..=state.turn_counter)
            .rev()
            .map(|turn| turn_id_of(&self.session_id(), &self.launch_nonce, turn))
            .find(|turn| {
                state
                    .subagents
                    .running_children(turn)
                    .iter()
                    .any(|running| running == child)
            })
    }

    /// The session's policy with the added folders that are still the ones resolved at its start: one
    /// whose path has since become a link (or lies behind one) leads elsewhere, and gives nothing.
    fn policy_now(&self) -> RuntimePolicy {
        let mut policy = self.policy.lock().expect("policy").clone();
        policy.extra_roots.retain(|root| {
            std::fs::canonicalize(root).is_ok_and(|now| now == std::path::Path::new(root))
        });
        policy
    }

    /// What to do with an agent's own computer use now: None while nothing stands against it.
    fn desktop_conflict(&self) -> Option<ComputerUseArbitration> {
        let arbitration = self.flavor.computer_use_arbitration();
        (arbitration != ComputerUseArbitration::Off
            && self.desktop_control.as_ref().is_some_and(|active| active()))
        .then_some(arbitration)
    }

    pub(super) fn on_permission(&self, params: Value, responder: ValueResponder) {
        let params = crate::normalize::normalize_permission_request(params);
        let options: Vec<Value> = self.flavor.answerable_permission_options(
            params
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        );
        let mut answerable_params = params.clone();
        if let Some(object) = answerable_params.as_object_mut() {
            object.insert("options".into(), Value::Array(options.clone()));
        }
        let provider_native = self.provider_native_request(&answerable_params);
        // v1 adapter.ts:5128-5147: a question asked through the permission method.
        match self.flavor.permission_request_action(&answerable_params) {
            None => {}
            Some(ExtRequest::AskUser {
                native_id,
                summary,
                questions,
                answer,
            }) => {
                self.on_ext_question(
                    native_id,
                    summary,
                    questions,
                    answer,
                    provider_native,
                    responder,
                );
                return;
            }
            Some(ExtRequest::Respond(value)) => {
                let _ = responder.respond(value);
                return;
            }
            Some(
                ExtRequest::Unhandled
                | ExtRequest::RespondWithEvents { .. }
                | ExtRequest::CapturePlan { .. }
                | ExtRequest::ReviewPlan { .. },
            ) => {
                let _ = responder.respond(cancelled());
                return;
            }
        }
        let policy = self.policy_now();
        let tool_call = params.get("toolCall").cloned().unwrap_or(Value::Null);
        // P2-B: which tool this approval is for, from the request, the driver's raw record of the
        // call's updates and the tracked (normalized) call. Resolved before any policy can allow
        // it, so a contradiction is refused in every mode (crate::approval_identity).
        let call_session = text_field(&params, "sessionId")
            .or_else(|| self.session_id.get().cloned())
            .unwrap_or_default();
        // The projector tracks the root session's calls only; a subagent's call ids may repeat the
        // root's (both number their calls), so its tracked call is never read for a child.
        let root_session = self
            .session_id
            .get()
            .is_some_and(|own| *own == call_session);
        // Which tool this approval is for, and the strict MCP sandbox's answer, decided under one
        // lock: a refusal is recorded in the critical section that decided it (STEER-01).
        let (step, recorded) = {
            let mut state = self.state();
            let extra_goat_tools = self.strict_mcp_only_tools.as_deref().unwrap_or(&[]);
            let call_id = text_field(&tool_call, "toolCallId");
            let permission = approval_identity::claim_of_payload_with_extra_goat_tools(
                &tool_call,
                extra_goat_tools,
                |tool| self.flavor.normalize_tool_call(tool),
            );
            let record = call_id
                .as_deref()
                .and_then(|id| state.call_records.view(&call_session, id));
            let tracked = match (&call_id, state.turn.as_ref()) {
                (Some(id), Some(turn)) if root_session => turn.projector.tool(id).map(|t| {
                    approval_identity::claim_of_with_extra_goat_tools(t, extra_goat_tools)
                }),
                _ => None,
            };
            let resolution = approval_identity::resolve_with_extra_goat_tools(
                call_id.as_deref(),
                &permission,
                record.as_ref(),
                tracked.as_ref(),
                extra_goat_tools,
            );
            let recorded = record.is_some();
            let step = match resolution {
                Resolution::Refused(reason) => {
                    IdentityStep::Refused(record_refusal_locked(&mut state, reason))
                }
                Resolution::Identified(identity) => {
                    self.strict_mcp_step(&mut state, Some(identity), &options)
                }
                Resolution::Ordinary => self.strict_mcp_step(&mut state, None, &options),
            };
            (step, recorded)
        };
        let identity = match step {
            IdentityStep::Refused(events) => {
                self.finish_refusal(events, &options, responder);
                return;
            }
            IdentityStep::Accept(option_id) => {
                let _ = responder.respond(selected(&option_id));
                return;
            }
            IdentityStep::Continue(identity) => identity,
        };
        // An identified call is a tool of an MCP server: only the agent's own `computer` is arbitrated.
        let computer = match identity {
            None => computer_use::computer_call(&approval_prompt::local_tool_state(
                &tool_call,
                self.flavor.as_ref(),
            ))
            .or_else(|| {
                let state = self.state();
                let turn = state.turn.as_ref().filter(|_| root_session)?;
                let tracked = turn
                    .projector
                    .tool(&text_field(&tool_call, "toolCallId")?)?;
                computer_use::computer_call(&self.flavor.normalize_tool_call(tracked.clone()))
            }),
            Some(_) => None,
        };
        let conflict = computer.as_ref().and_then(|_| self.desktop_conflict());
        if conflict == Some(ComputerUseArbitration::Deny) {
            let events =
                record_refusal_locked(&mut self.state(), computer_use::DESKTOP_BUSY_REASON);
            self.finish_refusal(events, &options, responder);
            return;
        }
        let auto_shell = self.flavor.driver() == "antigravity"
            && policy.runtime_mode == goat2_contracts::RuntimeMode::Auto
            && tool_call
                .get("rawInput")
                .is_some_and(goat2_contracts::is_pure_shell_command_input);
        let has_plan_bypass_option = options.iter().any(|opt| {
            opt.get("optionId")
                .and_then(Value::as_str)
                .is_some_and(mode_key_is_plan)
        });
        let is_unknown_mode = matches!(
            policy.runtime_mode,
            goat2_contracts::RuntimeMode::Unknown(_)
        );
        // v1 adapter.ts:5148-5175 with autoAcceptPolicyRequest (autoAcceptEdits.ts:148-160): policy
        // reads every path this call's updates named, not only the request's (final review
        // finding 2). Tracked calls are the root session's. The disposition is decided under the
        // lock that records a denial (STEER-01): no reply or prompt settle sees the request
        // handled before its decline is recorded.
        let disposition = {
            let mut state = self.state();
            let session = text_field(&params, "sessionId");
            let own = session
                .as_deref()
                .is_none_or(|s| self.session_id.get().is_some_and(|own| own == s));
            let id = text_field(&tool_call, "toolCallId");
            let (kind, paths) = match (&id, state.turn.as_ref()) {
                (Some(id), Some(turn)) if own => turn.projector.tracked_call(id),
                _ => (None, None),
            };
            let unread = id.as_deref().is_some_and(|id| {
                state
                    .unread_tool_calls
                    .has(session.as_deref().unwrap_or_default(), id)
            });
            let plan = state.in_plan_mode();
            let policy_request =
                auto_accept_policy_request(&params, kind.as_deref(), paths.as_ref(), unread);
            let in_plan_mode = plan
                || has_plan_bypass_option
                || matches!(
                    &policy.runtime_mode,
                    goat2_contracts::RuntimeMode::Unknown(mode) if mode_key_is_plan(mode)
                );
            // Always evaluate flavor/policy disposition first so explicit `Deny` rules are never
            // bypassed. In non-plan known runtime modes, verified `goat_run` (sandboxed Code Mode
            // outer runner — individual gated calls inside the script enforce policy on the host)
            // and `goat_describe` (strictly read-only catalog lookup) are auto-allowed when policy
            // does not deny them. In plan mode, only read-only `goat_describe` may be
            // auto-allowed; `goat_run` must not bypass plan-mode restrictions.
            let policy_disposition = self.flavor.permission_disposition(&policy, &policy_request);
            let disposition = if policy_disposition == Disposition::Deny {
                Disposition::Deny
            } else if auto_shell {
                let tracked = id
                    .as_deref()
                    .filter(|_| own)
                    .and_then(|id| state.turn.as_ref()?.projector.tool(id));
                if policy_disposition == Disposition::Allow
                    && !in_plan_mode
                    && identity.is_none()
                    && id.as_deref().is_some_and(|id| {
                        state.call_records.agrees_with_shell(
                            &call_session,
                            id,
                            &tool_call["rawInput"],
                            recorded,
                        )
                    })
                    && crate::agents::antigravity_protocol::shell_approval_matches(
                        &tool_call, &options, tracked,
                    )
                {
                    Disposition::Allow
                } else {
                    Disposition::Ask
                }
            } else if let Some(id) = identity.as_ref() {
                let allow_describe = id.is_describe() && !is_unknown_mode;
                let allow_code_run = id.is_code_run() && !in_plan_mode && !is_unknown_mode;
                if allow_describe || allow_code_run {
                    Disposition::Allow
                } else if id.is_code_run() && in_plan_mode {
                    Disposition::Ask
                } else {
                    policy_disposition
                }
            } else {
                policy_disposition
            };
            if disposition == Disposition::Deny
                && let Some(turn) = state.turn.as_mut()
            {
                turn.record_permission_decline(Some(
                    "policy denied the tool permission".to_owned(),
                ));
            }
            disposition
        };
        match disposition {
            Disposition::Allow => {
                // v1 `selectAutoApprovedPermissionOption`: allow-once first, then the flavor's
                // session choice (never a broader grant listed before it, final review finding 1).
                // Outside full-access, never fall back to `allow_always` for non-cacheable GOAT
                // screen/runner/dispatcher tools so an auto-allowed call cannot persist a session
                // grant covering future `screen.run` calls.
                let block_session_fallback = policy.runtime_mode
                    != goat2_contracts::RuntimeMode::FullAccess
                    && identity
                        .as_ref()
                        .is_some_and(approval_identity::ToolIdentity::is_non_cacheable_goat);
                if let Some(option_id) = self
                    .flavor
                    .permission_option_id(&options, PermissionChoice::Accept)
                    .or_else(|| {
                        (!block_session_fallback).then(|| {
                            self.flavor
                                .permission_option_id(&options, PermissionChoice::AcceptForSession)
                        })?
                    })
                {
                    // A conflict nobody can be told of goes to the person instead.
                    if conflict.is_none() || self.note_shared_desktop() {
                        let _ = responder.respond(selected(&option_id));
                        return;
                    }
                }
            }
            Disposition::Deny => {
                // The decline was recorded with the decision.
                let _ = responder.respond(self.decline_response(&options));
                return;
            }
            Disposition::Ask => {}
        }
        let mut out = Vec::new();
        {
            let mut state = self.state();
            let call_id = text_field(&tool_call, "toolCallId");
            let recorded_snapshot = call_id
                .as_deref()
                .and_then(|id| state.call_records.approval_snapshot(&call_session, id));
            let unread = call_id
                .as_deref()
                .is_some_and(|id| state.unread_tool_calls.has(&call_session, id));
            // Between turns only a subagent that outlived its turn may still ask: the person gets
            // the request on the thread, without a run. Any other request then is stale.
            let background = if state.turn.is_none() {
                let owner = (!root_session)
                    .then(|| self.running_subagent_turn(&state, &call_session))
                    .flatten();
                if owner.is_none() {
                    drop(state);
                    let _ = responder.respond(cancelled());
                    return;
                }
                owner
            } else {
                None
            };
            let fingerprint = held_requests::permission_fingerprint(&params, &options);
            if let Some(fingerprint) = &fingerprint {
                let mode = self.approval_mode(&state);
                state.drop_outdated_approval(fingerprint, &mode);
            }
            let Some(Filed {
                key,
                responder,
                held,
            }) = state.file_request(fingerprint.as_deref(), responder, |state| {
                state.request_counter += 1;
                format!("permission:{}", state.request_counter)
            })
            else {
                return;
            };
            let closes_held = held.as_ref().and_then(HeldRequest::closing);
            let mut turn = state.turn.as_mut();
            // Permission tool calls do not pass through session-update normalization. Classify
            // their original input before a flavor can bound it or drop a proxy's routing path,
            // while never treating ordinary shell command `title` prose as screen identity.
            let signal = approval_identity::has_screen_or_cell_signal(
                tool_call.get("kind").and_then(Value::as_str),
                tool_call.get("name").and_then(Value::as_str),
                tool_call.get("title").and_then(Value::as_str),
                tool_call.get("rawInput"),
            ) || text_field(&tool_call, "toolCallId")
                .filter(|_| root_session)
                .and_then(|id| turn.as_ref()?.projector.tool(&id))
                .is_some_and(|tracked| {
                    tracked.is_screen
                        || tracked.is_unresolved_goat_call
                        || tracked.is_code_run
                        || approval_identity::has_screen_or_cell_signal(
                            tracked.kind.as_deref(),
                            tracked.name.as_deref(),
                            tracked.title.as_deref(),
                            tracked
                                .raw_input
                                .as_ref()
                                .or_else(|| tool_call.get("rawInput")),
                        )
                });
            // Only an identified GOAT screen or Code Mode tool passes a screen-redaction signal.
            // resolve() already refuses a signal without that identity; this keeps both checks
            // aligned.
            let screen = identity.as_ref().is_some_and(|i| i.is_screen());
            let code_run = identity.as_ref().is_some_and(|i| i.is_code_run());
            if signal && !(screen || code_run) {
                // Recorded under the lock that decided the refusal (STEER-01).
                let mut events = turn
                    .map(|turn| {
                        record_refusal_on(turn, "a screen call without a complete tool identity")
                    })
                    .unwrap_or_default();
                events.extend(closes_held);
                drop(state);
                self.finish_refusal(events, &options, responder);
                return;
            }
            let mut projected_call = tool_call.clone();
            if screen && let Some(call) = projected_call.as_object_mut() {
                let safe_title = tool_call
                    .get("rawInput")
                    .and_then(goat2_contracts::extract_safe_cell_title)
                    .and_then(|t| self.tool_redaction.scrub_safe_cell_title(Some(&t)));
                let mut raw = serde_json::Map::new();
                raw.insert("path".into(), serde_json::json!("screen.run"));
                if let Some(safe_title) = safe_title {
                    raw.insert("title".into(), Value::String(safe_title));
                }
                call.insert("title".into(), Value::String("Screen tool".into()));
                // Keep the identity recognizable after flavor normalization as well, so later
                // tool updates cannot project this request's source as an ordinary tool call.
                call.insert("name".into(), Value::String("goat_screen_run".into()));
                call.insert("rawInput".into(), Value::Object(raw));
            } else if code_run && let Some(call) = projected_call.as_object_mut() {
                let mut sanitized = goat2_contracts::sanitize_code_run_input(
                    tool_call.get("rawInput").unwrap_or(&Value::Null),
                );
                self.tool_redaction.scrub_target(&mut sanitized);
                let safe_title = sanitized
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                call.insert(
                    "title".into(),
                    Value::String(safe_title.unwrap_or_else(|| "Code mode".into())),
                );
                call.insert("name".into(), Value::String("goat_run".into()));
                call.insert("rawInput".into(), sanitized);
            }
            // P1-1: only root-session calls touch `turn.projector`; subagent toolCallIds may
            // collide with root's, so `!root_session` never mutates or reads `turn.projector`.
            let (tool, tool_item) = if root_session && let Some(turn) = turn.as_deref_mut() {
                let observed = turn.projector.observe_tool_call(&projected_call);
                let item_id = observed
                    .as_ref()
                    .map(|t| turn.projector.tool_item_id(&t.tool_call_id));
                (observed, item_id)
            } else {
                (None, None)
            };
            let local_tool = if tool.is_none() {
                Some(approval_prompt::local_tool_state(
                    &projected_call,
                    self.flavor.as_ref(),
                ))
            } else {
                None
            };
            let active_tool = tool.as_ref().or(local_tool.as_ref());
            let kind = active_tool.and_then(|t| t.kind.clone());
            let cell_title = active_tool.and_then(|t| t.cell_title.as_deref());
            let suppress_session = signal
                || identity
                    .as_ref()
                    .is_some_and(approval_identity::ToolIdentity::is_non_cacheable_goat);
            let mut approval_options = self.flavor.approval_options(&answerable_params);
            if suppress_session {
                approval_options.retain(|opt| {
                    !matches!(
                        opt.decision,
                        goat2_contracts::ApprovalDecision::AcceptForSession
                    )
                });
            }
            let mut presentation =
                match approval_prompt::build_approval_presentation(approval_prompt::ApprovalInput {
                    screen,
                    code_run,
                    cell_title,
                    identity: identity.as_ref(),
                    kind: kind.as_deref(),
                    tool_call: &tool_call,
                    recorded: recorded_snapshot.as_ref(),
                    tracked_tool: tool.as_ref(),
                    unread,
                    options: approval_options,
                    redaction: &self.tool_redaction,
                }) {
                    approval_prompt::ApprovalBuild::Refused(reason) => {
                        let mut events = turn
                            .map(|turn| record_refusal_on(turn, reason))
                            .unwrap_or_default();
                        events.extend(closes_held);
                        drop(state);
                        self.finish_refusal(events, &options, responder);
                        return;
                    }
                    approval_prompt::ApprovalBuild::Ready(presentation) => presentation,
                };
            if let Some(call) = &computer {
                presentation.name_computer_call(call, conflict.is_some(), &self.tool_redaction);
            }
            // A request between turns names the turn that started its subagent.
            let turn_id = match turn {
                Some(turn) => {
                    turn.projector.close_segments(&mut out);
                    turn.turn_id.clone()
                }
                None => background.clone().unwrap_or_default(),
            };
            let suppress_session = suppress_session || presentation.suppress_session;
            let shown_command = if presentation.track_command_toctou {
                call_id.clone().map(|cid| PendingCommand {
                    session: call_session.clone(),
                    call_id: cid,
                    expected_digest: presentation.expected_command_digest,
                    recorded: recorded_snapshot.is_some(),
                    was_dropped_for_size: presentation.was_dropped_for_size,
                    opened_mutation_seq: presentation.opened_mutation_seq,
                })
            } else {
                // Names no call, so there is nothing to compare: it only keeps that a subagent asked
                // between turns ([Self::resolve_permission_answer]).
                background.is_some().then(|| PendingCommand {
                    session: call_session.clone(),
                    call_id: String::new(),
                    expected_digest: None,
                    recorded: false,
                    was_dropped_for_size: false,
                    opened_mutation_seq: 0,
                })
            };
            let item = self.request_item(
                &mut state,
                &turn_id,
                &key,
                TurnItemBody::ApprovalRequest {
                    request_id: RequestId::new(key.as_str()),
                    request_kind: presentation.request_kind,
                    prompt: Some(presentation.prompt),
                    reason: presentation.reason,
                    options: Some(presentation.options),
                    exact: false,
                },
            );
            state.pending.insert(
                key.clone(),
                Pending::Permission {
                    responder: responder.into(),
                    options,
                    identity: identity.map(|identity| PermissionIdentity {
                        session: call_session,
                        identity,
                        recorded,
                    }),
                    shown_command,
                    suppress_session,
                    // An approval between turns opens no client terminals for a turn.
                    execute_turn: (kind.as_deref() == Some("execute") && background.is_none())
                        .then(|| turn_id.clone()),
                    computer: computer.is_some().then_some(conflict.is_some()),
                },
            );
            let (kind, summary, item) = (
                RequestKind::Approval,
                presentation.summary,
                Some(Box::new(item)),
            );
            let now = HeldRequest {
                key: key.clone(),
                sequence: state.request_counter,
                fingerprint: String::new(),
                kind: kind.clone(),
                summary: summary.clone(),
                item: item.clone(),
                answer: None,
                answered_in: None,
            };
            let known = state.note_asked(fingerprint, held, now);
            let opened = if background.is_some() {
                EngineEvent::SessionRequestOpened {
                    key,
                    item_id: None,
                    kind,
                    summary,
                    item,
                }
            } else {
                EngineEvent::RequestOpened {
                    turn_id,
                    key,
                    item_id: tool_item,
                    kind,
                    summary,
                    item,
                }
            };
            // The person has it from before a restart.
            if !known {
                out.push(opened);
            }
        }
        for event in out {
            emit(self, event);
        }
    }

    /// Say once in a turn that the agent and GOAT act on the desktop at the same time. False between turns,
    /// where the thread takes no notice.
    fn note_shared_desktop(&self) -> bool {
        let mut out = Vec::new();
        {
            let mut guard = self.state();
            let state = &mut *guard;
            let Some(turn) = state.turn.as_mut() else {
                return false;
            };
            if state.desktop_notice_turn.as_deref() == Some(&turn.turn_id) {
                return true;
            }
            state.desktop_notice_turn = Some(turn.turn_id.clone());
            turn.projector.notice(
                computer_use::DESKTOP_SHARED_NOTICE.to_owned(),
                true,
                &mut out,
            );
        }
        for event in out {
            emit(self, event);
        }
        true
    }

    /// The strict MCP sandbox's answer to a permission for `identity`, decided under the state
    /// lock: accept a sandboxed memory MCP tool the agent offers allow-once for, and refuse every
    /// other tool, recording that refusal in the same critical section (STEER-01). Outside the
    /// sandbox the request goes on to the runtime policy.
    fn strict_mcp_step(
        &self,
        state: &mut State,
        identity: Option<approval_identity::ToolIdentity>,
        options: &[Value],
    ) -> IdentityStep {
        let Some(allowed_tools) = &self.strict_mcp_only_tools else {
            return IdentityStep::Continue(identity);
        };
        let is_allowed = identity.as_ref().is_some_and(|id| {
            id.server == crate::mcp::SERVER_NAME
                && allowed_tools
                    .iter()
                    .any(|tool| !tool.is_empty() && tool == &id.tool)
        });
        if is_allowed
            && let Some(option_id) = self
                .flavor
                .permission_option_id(options, PermissionChoice::Accept)
        {
            return IdentityStep::Accept(option_id);
        }
        IdentityStep::Refused(record_refusal_locked(
            state,
            "only sandboxed memory MCP tools are permitted",
        ))
    }

    /// After GOAT refused an approval whose tool it cannot establish or permit (P2-B), recorded
    /// with the decision ([record_refusal_locked], [record_refusal_on]) and with the lock dropped:
    /// show the notice, then give the agent its decline option (cancelled when it lists none),
    /// which may end the turn.
    fn finish_refusal(
        &self,
        events: Vec<EngineEvent>,
        options: &[Value],
        responder: ValueResponder,
    ) {
        for event in events {
            emit(self, event);
        }
        let _ = responder.respond(self.decline_response(options));
    }

    /// The agent's answer to a refused or declined permission: its decline option, else
    /// `cancelled`.
    pub(super) fn decline_response(&self, options: &[Value]) -> Value {
        self.flavor
            .permission_option_id(options, PermissionChoice::Decline)
            .map(|id| selected(&id))
            .unwrap_or_else(cancelled)
    }

    /// What the person's answer to an open permission does, decided and applied to the turn in
    /// `state`, the same critical section that took the request out of `pending`: a decline,
    /// cancel or refusal taints the turn's steers there (STEER-01), so no root update or prompt
    /// settle can see the request gone before the decline is recorded. An accept clears the
    /// turn's decline. A refusal (the tool changed after it was shown, or no allow-once option
    /// for a tool that cannot be allowed for the session) also shows its notice.
    pub(super) fn resolve_permission_answer(
        &self,
        state: &mut State,
        outcome: &RequestOutcome,
        pending: PendingPermissionRef<'_>,
        out: &mut Vec<EngineEvent>,
    ) -> PermissionAnswer {
        let PendingPermissionRef {
            options,
            identity,
            shown_command,
            suppress_session,
            computer,
        } = pending;
        let choice = match outcome {
            RequestOutcome::Accept => Some(PermissionChoice::Accept),
            RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways => {
                if suppress_session {
                    Some(PermissionChoice::Accept)
                } else {
                    Some(PermissionChoice::AcceptForSession)
                }
            }
            RequestOutcome::Decline => Some(PermissionChoice::Decline),
            _ => None,
        };
        // P2-B: updates that arrived while the approval waited may name another tool; the
        // person approved the tool shown, so an accept then becomes a refusal.
        // A record that existed when the approval was raised and is gone now cannot be
        // checked, so it counts as changed (review P3).
        let changed = identity.is_some_and(|shown| {
            match state
                .call_records
                .view(&shown.session, &shown.identity.call_id)
            {
                Some(record) => record.contradicts(&shown.identity),
                None => shown.recorded,
            }
        });
        let command_changed = shown_command.is_some_and(|shown| {
            state.call_records.command_contradicts(
                &shown.session,
                &shown.call_id,
                shown.expected_digest,
                shown.recorded,
                shown.was_dropped_for_size,
                shown.opened_mutation_seq,
            )
        });
        let option = choice.and_then(|c| self.flavor.permission_option_id(options, c));
        // GOAT may have taken the desktop while the approval waited.
        let conflict = computer
            .filter(|_| {
                matches!(
                    choice,
                    Some(PermissionChoice::Accept | PermissionChoice::AcceptForSession)
                )
            })
            .and_then(|warned| Some((self.desktop_conflict()?, warned)));
        let refusal = if changed
            && matches!(
                choice,
                Some(PermissionChoice::Accept | PermissionChoice::AcceptForSession)
            ) {
            Some("the tool call changed after the approval was shown")
        } else if command_changed
            && matches!(
                choice,
                Some(PermissionChoice::Accept | PermissionChoice::AcceptForSession)
            )
        {
            Some("the command changed after the approval was shown")
        } else if matches!(conflict, Some((ComputerUseArbitration::Deny, _))) {
            Some(computer_use::DESKTOP_BUSY_REASON)
        } else if suppress_session && choice == Some(PermissionChoice::Accept) && option.is_none() {
            Some(
                "this tool cannot be allowed for the session and the agent offered no allow-once option",
            )
        } else {
            None
        };
        // A subagent of an earlier turn asked: its answer says nothing about the turn running now.
        let of_earlier_turn = shown_command.is_some_and(|shown| shown.call_id.is_empty())
            || identity
                .map(|shown| shown.session.as_str())
                .or(shown_command.map(|shown| shown.session.as_str()))
                .and_then(|session| self.running_subagent_turn(state, session))
                .is_some_and(|owner| state.turn.as_ref().is_some_and(|t| t.turn_id != owner));
        if let Some(turn) = state.turn.as_mut() {
            if of_earlier_turn {
                if let Some(reason) = refusal {
                    push_identity_notice(turn, reason, out);
                }
            } else if let Some(reason) = refusal {
                out.extend(record_refusal_on(turn, reason));
            } else if matches!(outcome, RequestOutcome::Decline | RequestOutcome::Cancel) {
                turn.record_permission_decline(None);
            } else if matches!(
                outcome,
                RequestOutcome::Accept
                    | RequestOutcome::AcceptForSession
                    | RequestOutcome::AcceptAlways
            ) {
                if matches!(conflict, Some((ComputerUseArbitration::Warn, false))) {
                    let notice = computer_use::DESKTOP_SHARED_NOTICE.to_owned();
                    turn.projector.notice(notice, true, out);
                }
                turn.permission_decline = None;
            }
        }
        PermissionAnswer {
            choice,
            option,
            refusal,
        }
    }
}

/// Borrowed fields of `Pending::Permission` checked by [Shared::resolve_permission_answer].
pub(in crate::engine) struct PendingPermissionRef<'a> {
    pub(in crate::engine) options: &'a [Value],
    pub(in crate::engine) identity: Option<&'a PermissionIdentity>,
    pub(in crate::engine) shown_command: Option<&'a PendingCommand>,
    pub(in crate::engine) suppress_session: bool,
    pub(in crate::engine) computer: Option<bool>,
}

/// [Shared::resolve_permission_answer]: the choice the person made, the agent's option for it,
/// and the reason GOAT refused it instead (the agent then gets a decline).
#[derive(Default)]
pub(super) struct PermissionAnswer {
    pub(super) choice: Option<PermissionChoice>,
    pub(super) option: Option<String>,
    pub(super) refusal: Option<&'static str>,
}

/// [Shared::on_permission]'s first decision, made under the state lock with the tool's identity.
enum IdentityStep {
    /// GOAT refused the approval; the refusal is recorded and these events show it.
    Refused(Vec<EngineEvent>),
    /// The strict MCP sandbox permits the tool: answer with this option.
    Accept(String),
    /// Ask the runtime policy, with the tool's identity when one is established.
    Continue(Option<approval_identity::ToolIdentity>),
}

/// Records GOAT's refusal of a permission on the turn in `state`, inside the critical section
/// that decided it: the notice, and the decline that taints the turn's steers (STEER-01), so no
/// reply or prompt settle can see the request handled before the refusal is recorded. Returns
/// the events to emit once the lock drops.
fn record_refusal_locked(state: &mut State, reason: &str) -> Vec<EngineEvent> {
    state
        .turn
        .as_mut()
        .map(|turn| record_refusal_on(turn, reason))
        .unwrap_or_default()
}

/// [record_refusal_locked] for a turn already borrowed from the locked state.
fn record_refusal_on(turn: &mut ActiveTurn, reason: &str) -> Vec<EngineEvent> {
    let mut out = Vec::new();
    push_identity_notice(turn, reason, &mut out);
    turn.record_permission_decline(Some(reason.to_owned()));
    out
}

fn push_identity_notice(turn: &mut ActiveTurn, reason: &str, out: &mut Vec<EngineEvent>) {
    let message = if reason == computer_use::DESKTOP_BUSY_REASON {
        format!("GOAT refused the agent's own computer use: {reason}.")
    } else {
        format!(
            "GOAT refused a tool approval because it could not confirm which tool it was for: {reason}."
        )
    };
    turn.projector.notice(message, true, out);
}

/// Reply sent to agent-to-client interactive requests during tool-free `text_generation` turns.
pub(super) fn text_generation_request_reply(method: &str) -> Option<Value> {
    match method {
        "session/request_permission" => Some(json!({ "outcome": { "outcome": "cancelled" } })),
        "elicitation/create" => Some(json!({ "action": "decline" })),
        "session/elicitation" | "_session/elicitation" => {
            Some(json!({ "action": { "action": "decline" } }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{active_turn, test_responder, test_shared};
    use super::*;
    use crate::flavor::SubagentUpdate;

    /// The subagent `child-1` of turn 1 still works after that turn ended.
    fn with_background_child(shared: &Shared) {
        let turn_id = turn_id_of(&shared.session_id(), &shared.launch_nonce, 1);
        let mut guard = shared.state();
        let state = &mut *guard;
        state.turn_counter = 1;
        state.subagents.set_session("sess-1");
        let mut first = active_turn(1, "go");
        first.turn_id = turn_id;
        let launch = SubagentUpdate {
            native_task_id: "task-1".into(),
            child_session_id: Some("child-1".into()),
            prompt: "look around".into(),
            title: None,
            model: None,
            status: TurnItemStatus::Running,
            result: None,
        };
        let mut owner = Some(TurnRef {
            turn_id: &first.turn_id,
            projector: &mut first.projector,
        });
        let flavor = Arc::clone(&shared.flavor);
        state
            .subagents
            .apply(flavor.as_ref(), launch, &mut owner, &mut Vec::new());
    }

    /// Between turns no notice can reach the thread, so not even full access lets a subagent use the desktop
    /// beside GOAT without a word: the person gets the approval with its warning.
    #[tokio::test]
    async fn a_background_subagent_never_shares_the_desktop_unnoticed() {
        let (mut shared, mut events) = test_shared();
        let fields = Arc::get_mut(&mut shared).unwrap();
        fields.flavor = Arc::new(
            crate::registry::RegistryAgentFlavor::new(
                "devin",
                crate::LaunchCommand::new("devin", [] as [&str; 0]),
                false,
            )
            .with_computer_use_arbitration(ComputerUseArbitration::Warn),
        );
        fields.desktop_control = Some(Arc::new(|| true));
        fields.policy.get_mut().unwrap().runtime_mode = goat2_contracts::RuntimeMode::FullAccess;
        with_background_child(&shared);
        let params = json!({
            "sessionId": "child-1",
            "toolCall": {"toolCallId": "c-1", "title": "Tool", "kind": "other",
                "_meta": {"cognition.ai/inferenceToolName": "computer"},
                "rawInput": {"action": "left_click"}},
            "options": [
                {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                {"optionId": "no", "name": "Reject", "kind": "reject_once"}
            ]
        });
        let (responder, _lines) =
            test_responder("session/request_permission", params.clone()).await;
        shared.on_permission(params, responder);
        let card = std::iter::from_fn(|| events.try_recv().ok()).find_map(|event| match event {
            EngineEvent::SessionRequestOpened { item, .. } => serde_json::to_string(&item).ok(),
            _ => None,
        });
        let card = card.expect("the person is asked");
        assert!(
            card.contains(computer_use::DESKTOP_SHARED_WARNING),
            "{card}"
        );
    }

    /// The person answers a background subagent's request while a later turn runs: that turn did
    /// nothing they declined, whatever the request was for.
    #[tokio::test]
    async fn an_answer_to_a_background_request_leaves_a_later_turn_alone() {
        for (kind, input) in [
            ("edit", json!({"path": "/w/a.rs"})),
            ("execute", json!({"command": "make"})),
        ] {
            let (shared, mut events) = test_shared();
            shared.policy.lock().unwrap().runtime_mode =
                goat2_contracts::RuntimeMode::ApprovalRequired;
            let turn = |counter| turn_id_of(&shared.session_id(), &shared.launch_nonce, counter);
            with_background_child(&shared);
            let params = json!({
                "sessionId": "child-1",
                "toolCall": {"toolCallId": "c-1", "title": "Change it", "kind": kind,
                    "rawInput": input},
                "options": [
                    {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "no", "name": "Reject", "kind": "reject_once"}
                ]
            });
            let (responder, _lines) =
                test_responder("session/request_permission", params.clone()).await;
            shared.on_permission(params, responder);
            let key = loop {
                match events.try_recv().expect("the request is opened") {
                    EngineEvent::SessionRequestOpened { key, .. } => break key,
                    _ => continue,
                }
            };
            {
                let mut state = shared.state();
                state.turn_counter = 2;
                let mut later = active_turn(1, "next");
                later.turn_id = turn(2);
                state.turn = Some(later);
            }
            let session = AcpSession {
                shared: Arc::clone(&shared),
            };
            let decline = RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            };
            session.answer_request(&key, decline).await.unwrap();
            let state = shared.state();
            assert!(
                state.turn.as_ref().unwrap().permission_decline.is_none(),
                "{kind}"
            );
        }
    }
}
