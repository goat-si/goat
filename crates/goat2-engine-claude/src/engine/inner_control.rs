//! Control requests from the CLI (elicitation, `can_use_tool`), prompt content, settings and exit state.

use super::*;

impl Inner {
    pub(super) fn on_control_request(self: &Arc<Self>, request_id: &str, request: &Value) {
        if self.bot_api_confined {
            self.decline_confined_control(request_id, request);
            return;
        }
        let subtype = request.get("subtype").and_then(Value::as_str).unwrap_or("");
        match subtype {
            "can_use_tool" => self.on_can_use_tool(request_id, request),
            // GOAT declares no SDK hooks, SDK MCP servers or dialog kinds (R21-R23, R41).
            "hook_callback" => {
                let id = protocol::str_field(request, "callback_id").unwrap_or_default();
                self.write(&protocol::control_error(
                    request_id,
                    &format!("No hook callback found for ID: {id}"),
                ));
            }
            "mcp_message" => {
                let name = protocol::str_field(request, "server_name").unwrap_or_default();
                self.write(&protocol::control_error(
                    request_id,
                    &format!("SDK MCP server not found: {name}"),
                ));
            }
            // Bridge MCP elicitations into the standard interactive request flow (matching ACP).
            "elicitation" => self.on_elicitation(request_id, request),
            // Advisory CLI UI push notifications require an empty success acknowledgement.
            "ui_push" => {
                self.write(&protocol::control_success(request_id, json!({})));
            }
            // Fail-closed interactive bridge for CLI UI requests (eligible owner threads only).
            "ui_request" => self.on_ui_request(request_id, request),
            other => {
                self.write(&protocol::control_error(
                    request_id,
                    &format!("Unsupported control request subtype: {other}"),
                ));
            }
        }
    }

    /// A confined session never surfaces a provider request. Tool use (command, file
    /// change, permission, user input) is denied. Elicitation is declined.
    pub(super) fn decline_confined_control(&self, request_id: &str, request: &Value) {
        let subtype = request.get("subtype").and_then(Value::as_str).unwrap_or("");
        match subtype {
            "can_use_tool" => {
                let tool_use_id = protocol::str_field(request, "tool_use_id").unwrap_or_default();
                self.deny(
                    request_id,
                    &tool_use_id,
                    "Bot API confinement declines tool use.",
                    false,
                );
            }
            "elicitation" => {
                self.write(&protocol::control_success(
                    request_id,
                    json!({"action": "decline"}),
                ));
            }
            "ui_request" => {
                self.write(&protocol::control_success(
                    request_id,
                    typed_ui_request_decline("ui_request_confined", "confined"),
                ));
            }
            "ui_push" => {
                self.write(&protocol::control_success(request_id, json!({})));
            }
            "hook_callback" => {
                let id = protocol::str_field(request, "callback_id").unwrap_or_default();
                self.write(&protocol::control_error(
                    request_id,
                    &format!("No hook callback found for ID: {id}"),
                ));
            }
            "mcp_message" => {
                let name = protocol::str_field(request, "server_name").unwrap_or_default();
                self.write(&protocol::control_error(
                    request_id,
                    &format!("SDK MCP server not found: {name}"),
                ));
            }
            other => {
                self.write(&protocol::control_error(
                    request_id,
                    &format!("Unsupported control request subtype: {other}"),
                ));
            }
        }
    }

    pub(super) fn on_elicitation(&self, request_id: &str, request: &Value) {
        let mode = protocol::str_field(request, "mode").unwrap_or_else(|| "form".to_owned());
        let server_name = protocol::str_field(request, "mcp_server_name")
            .or_else(|| protocol::str_field(request, "server_name"))
            .or_else(|| protocol::str_field(request, "serverName"))
            .unwrap_or_else(|| "MCP server".to_owned());
        let message = protocol::str_field(request, "message")
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| format!("{server_name} requested confirmation."));
        let url = protocol::str_field(request, "url").filter(|u| !u.trim().is_empty());
        let schema = request
            .get("requested_schema")
            .or_else(|| request.get("requestedSchema"))
            .cloned()
            .unwrap_or_else(|| json!({}));

        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let state = &mut *guard;
        let Some(now_turn) = state.turn.as_ref().map(|t| t.id.clone()) else {
            drop(guard);
            self.write(&protocol::control_success(
                request_id,
                json!({"action": "cancel"}),
            ));
            return;
        };
        self.report_turn_started(state);
        let native_id = format!("mcp-elicitation:{request_id}");

        let form_questions = if mode == "form" {
            elicitation_form_questions(&schema, &message)
        } else {
            Vec::new()
        };
        if !form_questions.is_empty() {
            let summary = items::truncate(&message, 200);
            let item = self.item(
                state,
                &now_turn,
                &native_id,
                Some(&native_id),
                TurnItemStatus::Waiting,
                TurnItemBody::UserInputRequest {
                    restart_message_eligible: Some(false),
                    request_id: RequestId::from(request_id),
                    questions: form_questions,
                },
            );
            state
                .pending
                .insert(request_id.to_owned(), Pending::ElicitationForm { schema });
            self.emit(EngineEvent::RequestOpened {
                turn_id: now_turn,
                key: request_id.to_owned(),
                item_id: Some(ItemId::from(native_id.as_str())),
                kind: RequestKind::Question,
                summary,
                item: Some(Box::new(item)),
            });
            return;
        }

        let prompt = match url {
            Some(ref u) if mode == "url" => format!("{message}\n{u}"),
            _ => message.clone(),
        };
        let options = vec![
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Cancel,
                label: "Cancel".into(),
                warning: None,
            },
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Decline,
                label: "Decline".into(),
                warning: None,
            },
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Accept,
                label: "Approve".into(),
                warning: None,
            },
        ];
        let item = self.item(
            state,
            &now_turn,
            &native_id,
            Some(&native_id),
            TurnItemStatus::Waiting,
            TurnItemBody::ApprovalRequest {
                request_id: RequestId::from(request_id),
                request_kind: goat2_contracts::ProviderRequestKind::McpElicitation,
                prompt: Some(prompt.clone()),
                reason: Some(server_name),
                options: Some(options),
                exact: false,
            },
        );
        state
            .pending
            .insert(request_id.to_owned(), Pending::Elicitation { mode, schema });
        self.emit(EngineEvent::RequestOpened {
            turn_id: now_turn,
            key: request_id.to_owned(),
            item_id: Some(ItemId::from(native_id.as_str())),
            kind: RequestKind::Approval,
            summary: items::truncate(&prompt, 200),
            item: Some(Box::new(item)),
        });
    }

    pub(super) fn deny(&self, request_id: &str, tool_use_id: &str, message: &str, interrupt: bool) {
        let mut response = json!({
            "behavior": "deny",
            "message": message,
            "toolUseID": tool_use_id,
        });
        if interrupt {
            response["interrupt"] = json!(true);
        }
        self.write(&protocol::control_success(request_id, response));
    }

    pub(super) fn allow(&self, request_id: &str, tool_use_id: &str, input: Value) {
        self.write(&protocol::control_success(
            request_id,
            json!({"behavior": "allow", "updatedInput": input, "toolUseID": tool_use_id}),
        ));
    }

    pub(super) fn on_can_use_tool(&self, request_id: &str, request: &Value) {
        let tool_name = protocol::str_field(request, "tool_name").unwrap_or_default();
        let tool_use_id = protocol::str_field(request, "tool_use_id").unwrap_or_default();
        let input = request.get("input").cloned().unwrap_or(json!({}));
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        let state = &mut *guard;
        let Some(turn_id) = state.turn.as_ref().map(|t| t.id.clone()) else {
            drop(guard);
            self.deny(
                request_id,
                &tool_use_id,
                "Claude V2 adapter has no active turn for this tool request.",
                false,
            );
            return;
        };
        // The request belongs to the active turn (also one the driver answers itself below), so
        // the turn is announced first even if no frame of it was handled yet.
        self.report_turn_started(state);
        if let Some(allowed) = &self.strict_mcp_only_tools {
            let is_allowed = allowed.iter().any(|tool| {
                !tool.is_empty() && tool_name == format!("{}{tool}", items::GOAT_MCP_TOOL_PREFIX)
            });
            drop(guard);
            if is_allowed {
                self.allow(request_id, &tool_use_id, input);
            } else {
                self.deny(
                    request_id,
                    &tool_use_id,
                    "Only sandboxed memory MCP tools are permitted.",
                    false,
                );
            }
            return;
        }
        let goat_run_auto_allowed = matches!(
            state.permission_mode,
            PermissionMode::BypassPermissions | PermissionMode::AcceptEdits | PermissionMode::Auto
        );
        if tool_name.starts_with(items::GOAT_MCP_TOOL_PREFIX)
            && (state.permission_mode == PermissionMode::BypassPermissions
                || items::is_read_only_goat_mcp_call(&tool_name, &input)
                || (goat_run_auto_allowed && items::is_goat_run_mcp_call(&tool_name, &input)))
        {
            drop(guard);
            self.allow(request_id, &tool_use_id, input);
            return;
        }
        // GOAT 1's computer-use MCP server is `cua-driver` (provider-core mcpSession.ts:86), so its
        // tools are `mcp__cua-driver__*` (ClaudeAdapterV2.ts:747); no driver is attached to a GOAT 2
        // Claude session, so v1 denies (ClaudeAdapterV2.ts:8261-8272).
        if tool_name.starts_with(CUA_MCP_TOOL_PREFIX) {
            drop(guard);
            self.deny(
                request_id,
                &tool_use_id,
                "Computer use is not attached to this thread.",
                false,
            );
            return;
        }
        if let Some(turn) = state.turn.as_mut() {
            turn.tools
                .entry(tool_use_id.clone())
                .or_insert_with(|| ToolCall {
                    name: tool_name.clone(),
                    input: input.clone(),
                    started: None,
                });
        }
        let now_turn = turn_id.clone();
        match tool_name.as_str() {
            "AskUserQuestion" => {
                let questions = items::user_input_questions(&input);
                let summary = questions
                    .first()
                    .map(|q| q.question.clone())
                    .unwrap_or_else(|| "Claude has a question".into());
                let item = self.item(
                    state,
                    &now_turn,
                    &tool_use_id,
                    Some(&tool_use_id),
                    TurnItemStatus::Waiting,
                    TurnItemBody::UserInputRequest {
                        restart_message_eligible: (!questions.is_empty()
                            && questions.iter().all(|q| !q.question.trim().is_empty()))
                        .then_some(true),
                        request_id: RequestId::from(tool_use_id.as_str()),
                        questions,
                    },
                );
                state.pending.insert(
                    request_id.to_string(),
                    Pending::Question {
                        tool_use_id: tool_use_id.clone(),
                        input,
                    },
                );
                self.emit(EngineEvent::RequestOpened {
                    turn_id: now_turn,
                    key: request_id.to_string(),
                    item_id: Some(ItemId::from(tool_use_id.as_str())),
                    kind: RequestKind::Question,
                    summary: items::truncate(&summary, 200),
                    item: Some(Box::new(item)),
                });
            }
            "ExitPlanMode" => {
                if let Some(markdown) = items::proposed_plan(&input) {
                    let item = self.item(
                        state,
                        &now_turn,
                        &tool_use_id,
                        Some(&tool_use_id),
                        TurnItemStatus::Completed,
                        TurnItemBody::ProposedPlan {
                            plan_id: PlanId::from(tool_use_id.as_str()),
                            markdown,
                            streaming: false,
                        },
                    );
                    self.complete(state, &now_turn, item, Some(&tool_use_id));
                }
                drop(guard);
                self.deny(
                    request_id,
                    &tool_use_id,
                    "The client captured your proposed plan. Stop here and wait for the user's feedback or implementation request in a later turn.",
                    false,
                );
            }
            _ => {
                let decision_reason = protocol::str_field(request, "decision_reason");
                if let Some(message) = items::removal_denial(
                    &tool_name,
                    state.permission_mode == PermissionMode::BypassPermissions,
                    request.get("matched_ask_rule").is_some(),
                    decision_reason.as_deref(),
                ) {
                    drop(guard);
                    self.deny(request_id, &tool_use_id, &message, false);
                    return;
                }
                let request_kind = items::classify_tool(&tool_name).1;
                let command = input
                    .get("command")
                    .and_then(Value::as_str)
                    .filter(|c| !c.trim().is_empty())
                    .map(str::to_owned);
                let prompt = if goat2_contracts::is_screen_tool_call(Some(&tool_name), &input) {
                    "Screen tool".to_string()
                } else if goat2_contracts::is_code_run_tool_call(Some(&tool_name), &input) {
                    "Code mode".to_string()
                } else if items::is_goat_run_mcp_call(&tool_name, &input) {
                    protocol::str_field(request, "title")
                        .or_else(|| protocol::str_field(request, "description"))
                        .or_else(|| decision_reason.clone())
                        .unwrap_or_else(|| {
                            if tool_name == items::GOAT_CALL_TOOL {
                                items::summarize_tool_request(&tool_name, &input)
                            } else {
                                tool_name.clone()
                            }
                        })
                } else if tool_name == items::GOAT_CALL_TOOL {
                    protocol::str_field(request, "title")
                        .or_else(|| protocol::str_field(request, "description"))
                        .or_else(|| decision_reason.clone())
                        .unwrap_or_else(|| items::summarize_tool_request(&tool_name, &input))
                } else {
                    command
                        .or_else(|| protocol::str_field(request, "title"))
                        .or_else(|| protocol::str_field(request, "description"))
                        .or_else(|| decision_reason.clone())
                        .unwrap_or_else(|| items::summarize_tool_request(&tool_name, &input))
                };
                // Never offer session-wide "Accept for session" on `mcp__goat__goat_call` or
                // any `goat_run` spelling: one session rule for a GOAT dispatcher would
                // permanently bypass `can_use_tool` for all destructive/write GOAT MCP paths in
                // the session.
                let suppress_always_allow = tool_name == items::GOAT_CALL_TOOL
                    || items::is_goat_run_mcp_call(&tool_name, &input)
                    || request
                        .get("suppress_always_allow_rule")
                        .and_then(Value::as_bool)
                        == Some(true);
                let (reason, options) = items::approval_presentation(
                    &prompt,
                    decision_reason.as_deref(),
                    suppress_always_allow,
                );
                let item = self.item(
                    state,
                    &now_turn,
                    &tool_use_id,
                    Some(&tool_use_id),
                    TurnItemStatus::Waiting,
                    TurnItemBody::ApprovalRequest {
                        request_id: RequestId::from(tool_use_id.as_str()),
                        request_kind,
                        prompt: Some(prompt.clone()),
                        reason,
                        options,
                        exact: items::is_whole_command(&tool_name, request, &prompt),
                    },
                );
                state.pending.insert(
                    request_id.to_string(),
                    Pending::Approval {
                        tool_name,
                        tool_use_id: tool_use_id.clone(),
                        input,
                        suggestions: request.get("permission_suggestions").cloned(),
                    },
                );
                self.emit(EngineEvent::RequestOpened {
                    turn_id: now_turn,
                    key: request_id.to_string(),
                    item_id: Some(ItemId::from(tool_use_id.as_str())),
                    kind: RequestKind::Approval,
                    summary: items::truncate(&prompt, 200),
                    item: Some(Box::new(item)),
                });
            }
        }
    }

    /// The user frame content for these inputs: text with attachment paths, then images
    /// (v1 `providerMessageTextWithAttachmentPaths` and the Claude image blocks,
    /// `ClaudeAdapterV2.attachments`).
    pub(super) async fn content(&self, inputs: &[EngineInput]) -> Result<Value, String> {
        let snapshot = inputs.iter().find_map(|input| input.native_skills.clone());
        let skills = snapshot.as_ref().map(|s| s.0.as_slice()).unwrap_or(&[]);
        let dispatch = if snapshot.is_some() {
            crate::skill_dispatch::dispatch(inputs, skills)?
        } else {
            None
        };
        let mut text = inputs
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        // Claude runs `/goal` only when it opens the prompt, so a goal stays one block with
        // its mentions inline and no trailing skill command (v1 ClaudeUserMessage.ts:21-35).
        let dispatch = match dispatch {
            Some((leading, _)) if goat2_engine_api::codex_goal_command(&text).is_some() => {
                Some((Some(leading.unwrap_or_else(|| text.clone())), None))
            }
            Some((leading, command)) => Some((leading, Some(command))),
            None => None,
        };
        let prompt_effort = self.state.lock().ok().and_then(|s| s.prompt_effort.clone());
        if prompt_effort.is_some() {
            text = crate::catalog::apply_prompt_effort(&text, prompt_effort.as_deref());
        }
        let attachments: Vec<&ChatAttachment> =
            inputs.iter().flat_map(|i| i.attachments.iter()).collect();
        if attachments.is_empty() && dispatch.is_none() {
            return Ok(json!(text));
        }
        let resolve = |a: &ChatAttachment| {
            self.options
                .attachments
                .as_ref()
                .and_then(|resolver| resolver(&self.thread_id, a))
        };
        for attachment in &attachments {
            let kind = match attachment.kind {
                ChatAttachmentType::Image => "image",
                ChatAttachmentType::File => "file",
                ChatAttachmentType::Unknown(ref kind) => {
                    return Err(format!("Unsupported attachment type: {kind}"));
                }
            };
            let context = match resolve(attachment) {
                Some(path) => format!(
                    "[Attached {kind} \"{}\" is saved at: {}]",
                    attachment.name,
                    path.display()
                ),
                None => format!(
                    "[Attached {kind} \"{}\" is unavailable: could not resolve a saved path for attachment '{}'.]",
                    attachment.name, attachment.id
                ),
            };
            text = if text.is_empty() {
                context
            } else {
                format!("{text}\n\n{context}")
            };
        }
        let mut blocks = if let Some((leading, _)) = &dispatch {
            let mut leading = leading.clone().unwrap_or_default();
            if prompt_effort.as_deref() == Some("ultrathink") {
                leading = crate::catalog::apply_prompt_effort(&leading, prompt_effort.as_deref());
            }
            for attachment in &attachments {
                let kind = if attachment.kind == ChatAttachmentType::Image {
                    "image"
                } else {
                    "file"
                };
                let context = match resolve(attachment) {
                    Some(path) => format!(
                        "[Attached {kind} \"{}\" is saved at: {}]",
                        attachment.name,
                        path.display()
                    ),
                    None => format!(
                        "[Attached {kind} \"{}\" is unavailable: could not resolve a saved path for attachment '{}'.]",
                        attachment.name, attachment.id
                    ),
                };
                if !leading.is_empty() {
                    leading.push_str("\n\n");
                }
                leading.push_str(&context);
            }
            if leading.is_empty() {
                vec![]
            } else {
                vec![json!({"type": "text", "text": leading})]
            }
        } else {
            vec![json!({"type": "text", "text": text})]
        };
        for attachment in attachments {
            if attachment.kind != ChatAttachmentType::Image
                || !["image/gif", "image/jpeg", "image/png", "image/webp"]
                    .contains(&attachment.mime_type.as_str())
            {
                continue;
            }
            let Some(path) = resolve(attachment) else {
                return Err(format!(
                    "Image attachment '{}' could not be found.",
                    attachment.name
                ));
            };
            let bytes = util::read_no_follow(&path).map_err(|error| {
                format!(
                    "Image attachment '{}' could not be read: {error}",
                    attachment.name
                )
            })?;
            blocks.push(json!({"type": "image", "source": {
                "type": "base64",
                "media_type": attachment.mime_type,
                "data": util::base64(&bytes),
            }}));
        }
        if let Some((_, Some(command))) = dispatch {
            blocks.push(json!({"type":"text", "text":command}));
        }
        Ok(Value::Array(blocks))
    }

    /// Whether the running process was started with launch arguments that turn thinking off and only
    /// one of the two models allows that: `set_model` cannot change them ([crate::launch]).
    pub(super) fn thinking_limits_differ(
        &self,
        current: &CompiledModel,
        next: &CompiledModel,
    ) -> bool {
        current.mandatory_thinking != next.mandatory_thinking
            && !self.bot_api_confined
            && self.strict_mcp_only_tools.is_none()
            && self.state.lock().is_ok_and(|state| {
                crate::launch::launch_limits_thinking(
                    &self.launch.launch_args,
                    &state.launch_settings,
                )
            })
    }

    pub(super) async fn apply_settings(
        self: &Arc<Self>,
        settings: &TurnSettings,
    ) -> Result<(), String> {
        let mut model = CompiledModel::compile(&settings.model_selection);
        apply_instance_model_route(&self.model_routes, &self.provider_instance_id, &mut model);
        let (current_model, current_mode, pinned, session_id) = {
            let state = self.state.lock().map_err(|_| "state poisoned")?;
            (
                state.model.clone(),
                state.permission_mode,
                state.pinned_mode,
                state.session_id.clone(),
            )
        };
        let mode = if settings.interaction_mode == goat2_contracts::ProviderInteractionMode::Plan {
            PermissionMode::Plan
        } else if matches!(
            settings.runtime_mode,
            goat2_contracts::RuntimeMode::Unknown(_)
        ) {
            PermissionMode::Default
        } else {
            pinned.unwrap_or(PermissionMode::for_runtime_mode(
                settings.runtime_mode.clone(),
            ))
        };
        let relaunch = mode != current_mode
            || model.effort != current_model.effort
            || model.settings != current_model.settings
            || self.thinking_limits_differ(&current_model, &model);
        if relaunch {
            // P0-01.8: a reopen writes the session's instructions again (`initialize`). When
            // their memory was withdrawn the reopen is refused here, before the old CLI is
            // touched: no new CLI starts, the turn that needed it is Declined(SEND_REFUSED) and the
            // host restarts the session without memory. This is a check only (its permit is
            // dropped at once); the spawn and the initialize take their own (see [Self::spawn]).
            // Reopens happen only inside a turn start, so a turn always waits for this answer.
            let withdrawn = match &self.session_gate {
                Some(gate) => gate.acquire().await.is_err(),
                None => false,
            };
            if withdrawn {
                return Err(SEND_REFUSED_MEMORY_WITHDRAWN.to_string());
            }
            // v1 refuses to replace a process that runs background work
            // (ClaudeAdapterV2.ts:8918-8926; text from ClaudeQueryRunnerErrors.ts:61-67).
            // v1 reopens the query when its policy or model identity changes. The background check
            // and the generation change are one step under the frame gate, so a task_started frame
            // is either seen (and refuses the reopen) or belongs to the replaced process.
            if self.bump_generation_unless_background().is_none() {
                return Err(BACKGROUND_WORK_BLOCKS_REOPEN.to_string());
            }
            self.kill_process().await;
            let identity = SessionIdentity::Resume(session_id);
            if let Err(error) = self.spawn(&identity, &model, mode).await {
                // Also when the gate refused after the check above (the spawn's own check, or the
                // initialize): the old CLI is gone and the new one got no instructions, so the
                // session ends; the reason stays SEND_REFUSED so the turn is Declined with it.
                self.kill_process().await;
                self.mark_exited(&error);
                return Err(error);
            }
            return Ok(());
        }
        if model.api_model_id != current_model.api_model_id && !model.api_model_id.is_empty() {
            if let Err(error) = self
                .control(
                    json!({"subtype": "set_model", "model": model.api_model_id}),
                    self.options.control_timeout,
                )
                .await
            {
                self.abandon_if_unconfirmed(&error).await;
                return Err(error);
            }
            if let Ok(mut state) = self.state.lock() {
                state.model = model;
            }
        }
        Ok(())
    }

    /// Settle the session after its process is gone for a reason Claude did not report.
    pub(super) fn mark_exited(&self, reason: &str) {
        if let Some(reason) = self.settle_exit(None, reason) {
            self.emit(EngineEvent::Exited { reason });
        }
    }

    pub(super) fn turn_active(&self, turn_id: &str) -> bool {
        self.state
            .lock()
            .map(|state| state.turn.as_ref().is_some_and(|t| t.id == turn_id))
            .unwrap_or(false)
    }
}
