use super::super::held_requests::{Filed, HeldRequest};
use super::super::*;
use super::answer::{record_refusal_locked, record_refusal_on};
use crate::computer_use::{self, ComputerUseArbitration};
use crate::items::ToolState;
use crate::mcp_report::McpReport;

/// [Shared::on_permission]'s first decision, made under the state lock with the tool's identity.
enum IdentityStep {
    /// GOAT refused the approval; the refusal is recorded and these events show it.
    Refused(Vec<EngineEvent>),
    /// The strict MCP sandbox permits the tool: answer with this option.
    Accept(String),
    /// Ask the runtime policy, with the tool's identity when one is established.
    Continue(Option<approval_identity::ToolIdentity>),
}

impl Shared {
    pub(in crate::engine) fn on_permission(&self, params: Value, responder: ValueResponder) {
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
        let (step, recorded, proven) = {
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
            let mut request = ToolState {
                tool_call_id: call_id.clone().unwrap_or_default(),
                ..ToolState::default()
            };
            request.merge(&tool_call);
            let id = call_id.as_deref().unwrap_or_default();
            let updates = state.call_records.sent(&call_session, id);
            let sent: Vec<ToolState> = updates.into_iter().chain([request]).collect();
            let proven = matches!(&resolution, Resolution::Identified(identity)
                if !record.as_ref().is_some_and(|record| record.other_call)
                    && self.flavor.mcp_report().confirms(identity, &sent));
            let step = match resolution {
                Resolution::Refused(reason) => {
                    IdentityStep::Refused(record_refusal_locked(&mut state, reason))
                }
                Resolution::Identified(identity) => {
                    self.strict_mcp_step(&mut state, Some(identity), proven, &options)
                }
                Resolution::Ordinary => self.strict_mcp_step(&mut state, None, false, &options),
            };
            (step, recorded, proven)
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
        // A GOAT tool that is not confirmed is left to the policy, and gets no accept that lasts.
        let doubtful = !proven
            && identity
                .as_ref()
                .is_some_and(|identity| identity.server == crate::mcp::SERVER_NAME);
        let suppress_session = doubtful
            || identity
                .as_ref()
                .is_some_and(approval_identity::ToolIdentity::is_non_cacheable_goat);
        // A tool of an MCP server is not the agent's own `computer`, which is arbitrated.
        let computer = match identity.as_ref().filter(|_| !doubtful) {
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
        // Policy reads every path named across this call's updates (root session only).
        // Decide disposition and record any denial under the same lock (STEER-01) so no reply
        // or prompt settle observes the request handled before its decline is recorded.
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
            // The `path` of a confirmed GOAT call names no changed file. A screen call is tracked with its own.
            let route = tool_call["rawInput"]["path"].as_str().filter(|_| proven);
            let is_screen = proven && identity.as_ref().is_some_and(|id| id.is_screen());
            let is_route =
                |path: &String| Some(path.as_str()) == route || (is_screen && path == "screen.run");
            let paths = paths.filter(|paths| {
                !matches!(paths, crate::policy::ChangedPaths::Known(known)
                    if known.iter().all(is_route))
            });
            let policy_request =
                auto_accept_policy_request(&params, kind.as_deref(), paths.as_ref(), unread);
            let in_plan_mode = plan
                || has_plan_bypass_option
                || matches!(
                    &policy.runtime_mode,
                    goat2_contracts::RuntimeMode::Unknown(mode) if mode_key_is_plan(mode)
                );
            // Evaluate policy first so explicit `Deny` rules are never bypassed. In known non-plan
            // modes, a proven `goat_run` (inner gated calls enforce policy on the host) and
            // read-only `goat_describe` auto-allow unless denied; plan mode only auto-allows
            // `goat_describe` so `goat_run` cannot bypass plan-mode restrictions.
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
            } else if doubtful
                && self.flavor.mcp_report() == McpReport::Antigravity
                && policy.runtime_mode != goat2_contracts::RuntimeMode::FullAccess
            {
                // Not confirmed, so the person decides.
                Disposition::Ask
            } else if let Some(id) = identity.as_ref() {
                let may_allow = proven && !is_unknown_mode;
                let allow_describe = may_allow && id.is_describe();
                let allow_code_run = may_allow && id.is_code_run() && !in_plan_mode;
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
                // Prefer allow-once, then the flavor's session choice (never a broader grant).
                // Outside full-access, block session fallback for non-cacheable GOAT tools so an
                // auto-allowed call cannot persist a grant covering future `screen.run` calls.
                let block_session_fallback = policy.runtime_mode
                    != goat2_contracts::RuntimeMode::FullAccess
                    && suppress_session;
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
            let suppress_session = signal || suppress_session;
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
                    doubtful,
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
            let tool = identity
                .as_ref()
                .map(|i| i.target.as_ref().unwrap_or(&i.tool).as_str());
            if [
                tool_call.get("rawInput"),
                recorded_snapshot
                    .as_ref()
                    .and_then(|r| r.raw_input.as_ref()),
                active_tool.and_then(|t| t.raw_input.as_ref()),
                Some(&Value::Null),
            ]
            .into_iter()
            .flatten()
            .any(|args| goat2_contracts::is_vault_call(tool, args))
            {
                presentation.prompt = goat2_contracts::VAULT_STORE_REDACTED.into();
                presentation.summary.clone_from(&presentation.prompt);
                presentation.reason = None;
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
        proven: bool,
        options: &[Value],
    ) -> IdentityStep {
        let Some(allowed_tools) = &self.strict_mcp_only_tools else {
            return IdentityStep::Continue(identity);
        };
        let is_allowed = identity.as_ref().is_some_and(|id| {
            proven
                && id.server == crate::mcp::SERVER_NAME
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
    pub(in crate::engine) fn decline_response(&self, options: &[Value]) -> Value {
        self.flavor
            .permission_option_id(options, PermissionChoice::Decline)
            .map(|id| selected(&id))
            .unwrap_or_else(cancelled)
    }
}
