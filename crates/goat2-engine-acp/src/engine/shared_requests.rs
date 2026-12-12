//! Agent-to-client requests: terminals, client execution and permission prompts.

use super::*;

impl Shared {
    pub(super) fn on_request(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        responder: ValueResponder,
    ) {
        // Any inbound agent-to-client request (MCP, fs/read, terminal, permission, elicitation,
        // extension) proves the agent is actively working or waiting on the client.
        if (self.idle_turn_settlement.is_some() || self.transcript_settlement.is_some())
            && let Some(turn) = self.state.lock().expect("state").turn.as_mut()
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
                let (cwd, extra_roots) = {
                    let policy = self.policy.lock().expect("policy");
                    (
                        policy.cwd.clone(),
                        policy
                            .extra_roots
                            .iter()
                            .filter(|r| !r.trim().is_empty())
                            .map(PathBuf::from)
                            .collect::<Vec<_>>(),
                    )
                };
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
                    if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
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
                    if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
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
            "terminal/output" => respond_terminal(responder, terminals.output(&params)),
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
        let turn = self
            .state
            .lock()
            .expect("state")
            .turn
            .as_ref()
            .map(|t| t.turn_id.clone());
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

    pub(super) fn on_permission(&self, params: Value, responder: ValueResponder) {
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
        let policy = self.policy.lock().expect("policy").clone();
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
        let resolution = {
            let state = self.state.lock().expect("state");
            let call_id = text_field(&tool_call, "toolCallId");
            let permission = approval_identity::claim_of_payload(&tool_call, |tool| {
                self.flavor.normalize_tool_call(tool)
            });
            let record = call_id
                .as_deref()
                .and_then(|id| state.call_records.view(&call_session, id));
            let tracked = match (&call_id, state.turn.as_ref()) {
                (Some(id), Some(turn)) if root_session => {
                    turn.projector.tool(id).map(approval_identity::claim_of)
                }
                _ => None,
            };
            let resolution = approval_identity::resolve(
                call_id.as_deref(),
                &permission,
                record.as_ref(),
                tracked.as_ref(),
            );
            (resolution, record.is_some())
        };
        let (resolution, recorded) = resolution;
        let identity = match resolution {
            Resolution::Refused(reason) => {
                self.refuse_permission(reason, &options, responder);
                return;
            }
            Resolution::Identified(identity) => Some(identity),
            Resolution::Ordinary => None,
        };
        if let Some(allowed_tools) = &self.strict_mcp_only_tools {
            let is_allowed = identity.as_ref().is_some_and(|id| {
                id.server == crate::mcp::SERVER_NAME
                    && allowed_tools
                        .iter()
                        .any(|tool| !tool.is_empty() && tool == &id.tool)
            });
            if is_allowed
                && let Some(option_id) = self
                    .flavor
                    .permission_option_id(&options, PermissionChoice::Accept)
            {
                let _ = responder.respond(selected(&option_id));
                return;
            }
            self.refuse_permission(
                "only sandboxed memory MCP tools are permitted",
                &options,
                responder,
            );
            return;
        }
        // v1 adapter.ts:5148-5175 with autoAcceptPolicyRequest (autoAcceptEdits.ts:148-160): policy
        // reads every path this call's updates named, not only the request's (final review
        // finding 2). Tracked calls are the root session's.
        let (policy_request, session_in_plan_mode) = {
            let state = self.state.lock().expect("state");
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
            let plan = is_plan_session_mode(state.modes.as_ref(), &state.config_options)
                || state.interaction_mode == Some(goat2_contracts::ProviderInteractionMode::Plan);
            (
                auto_accept_policy_request(&params, kind.as_deref(), paths.as_ref(), unread),
                plan,
            )
        };
        let has_plan_bypass_option = options.iter().any(|opt| {
            opt.get("optionId")
                .and_then(Value::as_str)
                .is_some_and(mode_key_is_plan)
        });
        let is_unknown_mode = matches!(
            policy.runtime_mode,
            goat2_contracts::RuntimeMode::Unknown(_)
        );
        let in_plan_mode = session_in_plan_mode
            || has_plan_bypass_option
            || matches!(
                &policy.runtime_mode,
                goat2_contracts::RuntimeMode::Unknown(mode) if mode_key_is_plan(mode)
            );
        // Always evaluate flavor/policy disposition first so explicit `Deny` rules are never
        // bypassed. In non-plan known runtime modes, verified `goat_run` (sandboxed Code Mode
        // outer runner — individual gated calls inside the script enforce policy on the host) and
        // `goat_describe` (strictly read-only catalog lookup) are auto-allowed when policy does
        // not deny them. In plan mode, only read-only `goat_describe` may be auto-allowed;
        // `goat_run` must not bypass plan-mode restrictions.
        let policy_disposition = self.flavor.permission_disposition(&policy, &policy_request);
        let disposition = if policy_disposition == Disposition::Deny {
            Disposition::Deny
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
                    let _ = responder.respond(selected(&option_id));
                    return;
                }
            }
            Disposition::Deny => {
                if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
                    turn.record_permission_decline(Some(
                        "policy denied the tool permission".to_owned(),
                    ));
                }
                let _ = responder.respond(
                    self.flavor
                        .permission_option_id(&options, PermissionChoice::Decline)
                        .map(|id| selected(&id))
                        .unwrap_or_else(cancelled),
                );
                return;
            }
            Disposition::Ask => {}
        }
        let mut out = Vec::new();
        {
            let mut state = self.state.lock().expect("state");
            let Some(turn) = state.turn.as_mut() else {
                drop(state);
                let _ = responder.respond(cancelled());
                return;
            };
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
                .and_then(|id| turn.projector.tool(&id))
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
                drop(state);
                self.refuse_permission(
                    "a screen call without a complete tool identity",
                    &options,
                    responder,
                );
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
            let tool = turn.projector.observe_tool_call(&projected_call);
            turn.projector.close_segments(&mut out);
            let turn_id = turn.turn_id.clone();
            let tool_item = tool
                .as_ref()
                .map(|t| turn.projector.tool_item_id(&t.tool_call_id));
            state.request_counter += 1;
            let key = format!("permission:{}", state.request_counter);
            let kind = tool.as_ref().and_then(|t| t.kind.clone());
            let request_kind = match kind.as_deref() {
                Some("execute") => ProviderRequestKind::Command,
                Some("edit" | "delete" | "move") => ProviderRequestKind::FileChange,
                Some("read") => ProviderRequestKind::FileRead,
                _ => ProviderRequestKind::Permission,
            };
            let title = if screen {
                "Screen tool".to_owned()
            } else if code_run {
                tool.as_ref()
                    .and_then(|t| {
                        self.tool_redaction
                            .scrub_safe_cell_title(t.cell_title.as_deref())
                    })
                    .unwrap_or_else(|| "Code mode".to_owned())
            } else if request_kind == ProviderRequestKind::Command && identity.is_some() {
                tool.as_ref()
                    .and_then(|t| {
                        crate::items::tool_command(t).or_else(|| {
                            t.raw_input
                                .as_ref()
                                .and_then(|i| i.get("CommandLine"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                        })
                    })
                    .or_else(|| tool.as_ref().and_then(|t| t.title.clone()))
                    .unwrap_or_else(|| "Permission requested".to_owned())
            } else {
                tool.as_ref()
                    .and_then(|t| t.title.clone())
                    .unwrap_or_else(|| "Permission requested".to_owned())
            };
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
            let item = self.request_item(
                &mut state,
                &turn_id,
                &key,
                TurnItemBody::ApprovalRequest {
                    request_id: RequestId::new(key.as_str()),
                    request_kind,
                    prompt: Some(title.clone()),
                    // The identity the approval is for (P2-B); an ordinary approval shows none.
                    reason: identity
                        .as_ref()
                        .map(approval_identity::ToolIdentity::label),
                    options: Some(approval_options),
                },
            );
            state.pending.insert(
                key.clone(),
                Pending::Permission {
                    responder,
                    options,
                    identity: identity.map(|identity| PermissionIdentity {
                        session: call_session,
                        identity,
                        recorded,
                    }),
                    suppress_session,
                    execute_turn: (kind.as_deref() == Some("execute")).then(|| turn_id.clone()),
                },
            );
            out.push(EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id: tool_item,
                kind: RequestKind::Approval,
                summary: title,
                item: Some(Box::new(item)),
            });
        }
        for event in out {
            emit(self, event);
        }
    }

    /// Refuse an approval whose tool cannot be established (P2-B): the agent gets its decline
    /// option (cancelled when it lists none) and the turn shows why.
    pub(super) fn refuse_permission(
        &self,
        reason: &str,
        options: &[Value],
        responder: ValueResponder,
    ) {
        // Shown and recorded before the agent hears the refusal, which may end the turn.
        self.identity_notice(reason);
        if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
            turn.record_permission_decline(Some(reason.to_owned()));
        }
        let response = self
            .flavor
            .permission_option_id(options, PermissionChoice::Decline)
            .map(|id| selected(&id))
            .unwrap_or_else(cancelled);
        let _ = responder.respond(response);
    }

    pub(super) fn identity_notice(&self, reason: &str) {
        let mut out = Vec::new();
        if let Some(turn) = self.state.lock().expect("state").turn.as_mut() {
            turn.projector.notice(
                format!(
                    "GOAT refused a tool approval because it could not confirm which tool it was for: {reason}."
                ),
                true,
                &mut out,
            );
        }
        for event in out {
            emit(self, event);
        }
    }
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
