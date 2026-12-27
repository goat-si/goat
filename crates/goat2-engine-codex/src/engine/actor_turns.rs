//! Turn settlement: quiet periods, holds, adopted foreign turns and server requests.

mod review_events;

pub(super) use review_events::{
    MAX_DETAIL_CHARS, MAX_NAME_CHARS, SessionNotices, TurnReviews, notice_text,
};

use super::*;

impl Actor {
    /// Called when a turn ends or the thread goes idle: a start waiting for a stopped turn may go.
    pub(super) async fn after_quiet(&mut self) {
        let waiting = matches!(
            &self.dispatch,
            Some(Dispatch {
                phase: DispatchPhase::Guarding {
                    quiet_wait: Some(_),
                    ..
                } | DispatchPhase::Guarding {
                    refused_steer: Some(_),
                    ..
                },
                ..
            })
        );
        if waiting {
            if let Some(Dispatch {
                phase: DispatchPhase::Guarding { quiet_wait, .. },
                ..
            }) = self.dispatch.as_mut()
                && let Some((turn, _)) = quiet_wait.as_ref()
                && self.native_running.as_deref() != Some(turn.as_str())
            {
                *quiet_wait = None;
            }
            self.advance_dispatch().await;
        }
    }

    pub(super) fn remember_settled(&mut self, turn: String) {
        self.settled.push_back(turn);
        while self.settled.len() > SETTLED_RING {
            self.settled.pop_front();
        }
    }

    /// A fixed line for the host's local diagnostics log (never shown, never synced).
    pub(super) fn note(&self, what: &'static str, text: &str) {
        if let Some(sink) = &self.options.diagnostics {
            let _ = sink(CodexDiagnostic {
                id: diagnostic_id(),
                thread_id: self.spec_thread.to_string(),
                what,
                text: text.to_string(),
            });
        }
    }

    /// The run's turn id for a Codex turn that continued its goal.
    pub(super) fn host_turn_of(&self, turn: &str) -> Option<String> {
        self.turn_aliases
            .iter()
            .rev()
            .find(|(codex, _)| codex == turn)
            .map(|(_, host)| host.clone())
    }

    /// Steers still waiting for the run's next Codex turn: the run ended, so they are declined
    /// (the host queues them again as a followup).
    pub(super) fn decline_waiting_steers(&mut self, host_turn: &str) {
        let stale: Vec<u64> = self
            .steers
            .iter()
            .filter(|(_, s)| s.turn_id == host_turn && s.start_deadline.is_some())
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            if let Some(mut s) = self.steers.remove(&id)
                && let Some(reply) = s.reply.take()
            {
                let _ = reply.send(SteerResult::Declined {
                    reason: "the turn ended before the steer was sent".into(),
                });
            }
        }
    }

    /// Ends a run held for its goal's next turn, with `outcome` or the outcome its last turn
    /// ended with (v1 settleGoalHold, CodexAdapterV2.ts:5632-5645).
    /// Cancel any accepted steers that never received a `userMessage` completion echo before
    /// the turn ended, matching Claude and Pi so unconfirmed steers are never silently dropped.
    pub(super) fn cancel_unread_steers(
        &mut self,
        host_turn: &str,
        accepted: HashMap<String, Vec<InputId>>,
    ) {
        if accepted.is_empty() {
            return;
        }
        let mut remaining: Vec<(String, Vec<InputId>)> = accepted.into_iter().collect();
        remaining.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, input_ids) in remaining {
            self.emit(EngineEvent::SteerUpdated {
                turn_id: host_turn.to_string(),
                input_ids,
                status: SteerStatus::Cancelled {
                    reason: "The turn ended before Codex read the message.".into(),
                },
            });
        }
    }

    pub(super) fn settle_hold(&mut self, outcome: Option<TurnOutcome>) {
        let Some(owned) = self.owned.take_if(|o| o.hold.is_some()) else {
            return;
        };
        let Some((held, _)) = owned.hold else {
            return;
        };
        self.cancel_unread_steers(&owned.host_turn, owned.accepted_steers);
        self.decline_waiting_steers(&owned.host_turn);
        if owned.announced.get() {
            self.last_finished_host_turn = Some(owned.host_turn.clone());
        }
        self.emit(EngineEvent::TurnFinished {
            turn_id: owned.host_turn,
            outcome: outcome.unwrap_or(held),
        });
    }

    /// The goal stopped being active while the run waited for its next turn: the run ends as its
    /// last turn did (v1 releaseGoalHold, CodexAdapterV2.ts:5647-5656).
    pub(super) fn release_hold(&mut self) {
        self.settle_hold(None);
    }

    /// v1 CodexTurnStartGuard.ts:163-213: the start's input goes into the running turn GOAT did
    /// not start as a steer; the run adopts that turn once Codex takes it. turn/steer has no
    /// settings or context fields, so the adopted turn keeps its own model, effort, permissions
    /// and instructions (v1: "the adopted turn keeps its own").
    pub(super) fn send_adopting_steer(&mut self, turn: String) {
        self.clear_start_hold();
        let Some(dispatch) = self.dispatch.as_mut() else {
            return;
        };
        let attempt = dispatch.attempt;
        let client_id = dispatch.inputs.first().map(|i| i.input_id.to_string());
        let params = turn_steer_params(
            &self.codex_thread,
            &turn,
            dispatch.input.clone(),
            client_id.as_deref(),
        );
        dispatch.phase = DispatchPhase::Adopting { turn };
        // P0-01.8: the start's input (with any turn memory) goes out here: gated like turn/start.
        let gate = dispatch.gate.clone();
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let rejected = Arc::clone(&self.rejected);
        tokio::spawn(async move {
            let ticket = rejected.ticket();
            let result = conn
                .request_value_gated(methods::TURN_STEER, &params, gate)
                .await;
            let _ = internal.send(Internal::AdoptAnswered {
                attempt,
                ticket,
                result,
            });
        });
    }

    pub(super) async fn on_adopt_answer(
        &mut self,
        attempt: u64,
        ticket: u64,
        result: Result<Value, CallError>,
    ) {
        let turn = match &self.dispatch {
            Some(Dispatch {
                attempt: current,
                phase: DispatchPhase::Adopting { turn },
                ..
            }) if *current == attempt => turn.clone(),
            _ => return,
        };
        // Frames of the turn held while the steer was out (a turn/completed among them) apply
        // after the answer, to the run that owns the turn by then.
        let early = std::mem::take(&mut self.early);
        match result {
            Ok(value) => match value.get("turnId").and_then(Value::as_str) {
                Some(taken) => {
                    let taken = taken.to_string();
                    if self.native_running.as_deref() == Some(taken.as_str()) {
                        self.native_running = None;
                    }
                    let run_id = self
                        .dispatch
                        .as_ref()
                        .and_then(|d| d.settings.run_id.clone());
                    let interrupt = std::mem::take(&mut self.interrupt_pending);
                    let active_settings = self
                        .dispatch
                        .as_ref()
                        .map(|d| ActiveTurnSettings::from_selection(&d.settings.model_selection));
                    if let Some(active) = active_settings.clone() {
                        self.last_turn_settings = Some(active.clone());
                        self.thread_settings = Some(active);
                    }
                    self.owned = Some(Owned {
                        model: None,
                        active_settings,
                        settings_unknown: false,
                        turn_id: taken.clone(),
                        host_turn: taken.clone(),
                        hold: None,
                        retry_attempt: None,
                        started: true,
                        interrupting: interrupt,
                        persistent: false,
                        pause_requested: false,
                        ordinal: 0,
                        ticket,
                        run_id,
                        announced: std::cell::Cell::new(false),
                        positions: HashMap::new(),
                        outputs: HashMap::new(),
                        mcp_progress: Default::default(),
                        completed: HashSet::new(),
                        accepted_steers: HashMap::new(),
                        consumed_client_ids: HashSet::new(),
                        pending_finish: None,
                        answered_turn: None,
                        streamed_text: HashSet::new(),
                        saw_user_message: false,
                        hook_block_reason: None,
                        reported_hooks: HashSet::new(),
                        reviews: Default::default(),
                    });
                    self.announce();
                    self.finish_dispatch(TurnStartResult::Accepted {
                        turn_id: taken.clone(),
                    });
                    for inbound in early {
                        Box::pin(self.handle_inbound(inbound)).await;
                    }
                    if interrupt && self.owned.as_ref().is_some_and(|o| o.turn_id == taken) {
                        let _ = self.interrupt(&taken);
                    }
                }
                None => {
                    self.finish_dispatch(TurnStartResult::Unknown {
                        reason: "Codex answered the steer with a body GOAT cannot read".into(),
                    });
                    for inbound in early {
                        Box::pin(self.handle_inbound(inbound)).await;
                    }
                    self.decode_failure("turn/steer answered without a turnId")
                        .await;
                }
            },
            // P0-01.8: the gate refused the steer's write; nothing reached Codex. The host decides
            // what to send again; a stop that came meanwhile stops the turn Codex runs, as below.
            Err(CallError::SendRefused) => {
                let stopped = self.interrupt_pending;
                self.finish_dispatch(TurnStartResult::Declined {
                    reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
                });
                for inbound in early {
                    Box::pin(self.handle_inbound(inbound)).await;
                }
                if stopped {
                    self.stop_running_foreign(self.native_running.clone());
                }
            }
            // Codex did not take the input (the turn ended, or it cannot be steered): owner
            // 2026-12-04, the start waits for that turn to end and then starts its own (v1 failed
            // here, CodexTurnStartGuard.ts:196-205). Nothing reached Codex.
            Err(CallError::Rpc(error)) => {
                if std::mem::take(&mut self.interrupt_pending) {
                    // Stopped while the steer was out: start nothing, and stop the turn Codex
                    // runs, judged after the frames held meanwhile and the refusal's own naming of
                    // it (review r2 P1), with the goal paused first when it is active.
                    self.stop_deadline = None;
                    self.finish_dispatch(TurnStartResult::Declined {
                        reason: "GOAT stopped this before it was sent to Codex".into(),
                    });
                    for inbound in early {
                        Box::pin(self.handle_inbound(inbound)).await;
                    }
                    let target = active_turn_in_mismatch(&error.message)
                        .filter(|t| *t != turn)
                        .or_else(|| self.native_running.clone());
                    self.stop_running_foreign(target);
                    return;
                }
                // Codex names the turn it runs when the one GOAT steered into is not it (a turn
                // listed as running that ended, e.g. killed): steer into that one instead.
                let active = active_turn_in_mismatch(&error.message).filter(|t| *t != turn);
                let refused_steer = match active {
                    Some(active) => {
                        self.native_running = Some(active);
                        None
                    }
                    None => Some(turn),
                };
                if let Some(dispatch) = self.dispatch.as_mut() {
                    dispatch.phase = DispatchPhase::Guarding {
                        listed: false,
                        quiet_wait: None,
                        refused_steer,
                        recheck: None,
                        failed_reads: 0,
                    };
                }
                for inbound in early {
                    Box::pin(self.handle_inbound(inbound)).await;
                }
                self.advance_dispatch().await;
            }
            // Codex may have taken it: never sent again.
            Err(error) => {
                self.finish_dispatch(TurnStartResult::Unknown {
                    reason: error.to_string(),
                });
                for inbound in early {
                    Box::pin(self.handle_inbound(inbound)).await;
                }
            }
        }
    }

    /// A start stopped while it was going into a turn GOAT did not start: stop that turn (once
    /// it is known, not settled, and no turn of GOAT's runs), pausing the goal first when it is
    /// active.
    pub(super) fn stop_running_foreign(&mut self, target: Option<String>) {
        if let Some(target) = target
            && self.owned.is_none()
            && !self.settled.contains(&target)
        {
            self.native_running = Some(target.clone());
            self.stopped_turns.insert(target.clone());
            let targets = vec![(self.codex_thread.clone(), target)];
            if self.goal_active {
                self.spawn_goal_pause(targets);
            } else {
                self.spawn_interrupts(targets);
            }
        }
    }

    /// The session allowance a request's answers record into: this thread's, or a native
    /// subagent thread's own.
    pub(super) fn allowance_for(&mut self, subagent_thread: Option<&str>) -> &mut SessionAllowance {
        match subagent_thread {
            Some(thread) => self
                .subagent_allowances
                .entry(thread.to_string())
                .or_default(),
            None => &mut self.allowance,
        }
    }

    pub(super) fn on_request(&mut self, id: RpcId, request: ServerRequest) {
        if self.bot_api_confined {
            let _ = self
                .conn
                .respond(&id, approvals::bot_api_confined_response(&request));
            return;
        }
        let turn = request.turn_id().map(str::to_string);
        let owned_turn = self.owned.as_ref().map(|o| o.turn_id.clone());
        // v1 approvalOwnerCodexTurn (CodexAdapterV2.ts:485-498, 3590): a native subagent's request
        // belongs to the GOAT turn its work runs under, which v1 reparents to the parent thread's
        // active turn (CodexSubagents.reparent). With no GOAT turn running it is a session-level
        // request (EngineEvent::SessionRequestOpened), so the host still shows it.
        let subagent_thread = (request.thread_id() != self.codex_thread
            && self.subagents.is_known(request.thread_id()))
        .then(|| request.thread_id().to_string());
        // v1: requests are handled in the context of the active turn they name (elicitations
        // without a turn use the thread's active turn).
        let context = match (&turn, &owned_turn) {
            _ if subagent_thread.is_some() => Some(owned_turn.clone()),
            (Some(t), Some(o)) if t == o => Some(Some(o.clone())),
            (None, Some(o)) if matches!(request, ServerRequest::Elicitation(_)) => {
                Some(Some(o.clone()))
            }
            _ => None,
        };
        let Some(in_turn) = context else {
            match request {
                ServerRequest::Elicitation(_) => {
                    let _ = self.conn.respond(&id, json!({ "action": "cancel" }));
                }
                other => {
                    let _ = self.conn.respond_error(
                        &id,
                        &RpcError {
                            code: INTERNAL_ERROR,
                            message: format!(
                                "No active Codex turn context for {} turn {}.",
                                other.method(),
                                turn.as_deref().unwrap_or("?")
                            ),
                            data: None,
                        },
                    );
                }
            }
            return;
        };
        // A request for the turn GOAT started proves it runs: its TurnStarted comes first, also
        // when the request is answered here without reaching the host (full-access approval).
        if in_turn.is_some() {
            self.announce();
        }
        // The waiting item names the GOAT turn it shows in; a session-level one names the
        // subagent's own turn.
        let turn_id = in_turn.clone().or_else(|| turn.clone()).unwrap_or_default();
        let mode = self.runtime_mode.clone();
        let key = format!("codex:{}:{id}", self.process_generation);
        let request_id = RequestId::new(key.clone());
        let ordinal = self
            .owned
            .as_ref()
            .filter(|_| in_turn.is_some())
            .map(|o| o.ordinal)
            .unwrap_or(0);
        let now = now_ms();
        if let Some(allowed_tools) = &self.strict_mcp_only_tools {
            match request {
                ServerRequest::CommandApproval(_) | ServerRequest::FileChangeApproval(_) => {
                    let _ = self.conn.respond(&id, json!({ "decision": "decline" }));
                }
                ServerRequest::PermissionsApproval(_) => {
                    let _ = self.conn.respond(&id, json!({ "permissions": {} }));
                }
                ServerRequest::UserInput(p) => {
                    if let Some(answer) =
                        approvals::strict_mcp_tool_approval_answer(&p.questions, allowed_tools)
                    {
                        let _ = self.conn.respond(&id, answer);
                    } else {
                        let ids: Vec<(String, String)> = p
                            .questions
                            .iter()
                            .map(|q| (q.id.clone(), q.id.clone()))
                            .collect();
                        let _ = self
                            .conn
                            .respond(&id, approvals::user_input_answers(&Map::new(), &ids));
                    }
                }
                ServerRequest::Elicitation(p) => {
                    let msg = p.message.as_deref().unwrap_or("");
                    let tool_ok = p.server_name == crate::protocol::client::GOAT_MCP_SERVER
                        && p.mode.as_deref() != Some("url")
                        && allowed_tools.iter().any(|tool| {
                            !tool.is_empty()
                                && (msg.contains(&format!("\"{tool}\""))
                                    || msg.contains(&format!("`{tool}`"))
                                    || msg.contains(&format!("mcp__goat__{tool}"))
                                    || msg.contains(tool))
                        });
                    if tool_ok {
                        let auto = approvals::elicitation::auto_approve(&p.raw);
                        if auto["action"] == "accept" {
                            let _ = self.conn.respond(&id, auto);
                            return;
                        }
                    }
                    let _ = self.conn.respond(&id, json!({ "action": "decline" }));
                }
            }
            return;
        }
        let (item, kind, pending_kind) = match request {
            ServerRequest::CommandApproval(p) => {
                if approvals::full_access_accepts_command(mode.clone(), &p) {
                    let _ = self.conn.respond(&id, json!({ "decision": "accept" }));
                    return;
                }
                let allow_session = approvals::command_allows_session_allowance(&p);
                if allow_session
                    && self
                        .allowance_for(subagent_thread.as_deref())
                        .kinds_for(mode)
                        .contains(&ProviderRequestKind::Command)
                {
                    let _ = self
                        .conn
                        .respond(&id, json!({ "decision": "acceptForSession" }));
                    return;
                }
                let native = p.approval_id.clone().unwrap_or_else(|| p.item_id.clone());
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &native,
                    &request_id,
                    ordinal,
                    now,
                );
                let mut item = approvals::approval_item(
                    &ctx,
                    ProviderRequestKind::Command,
                    approvals::command_prompt(&p),
                    p.reason.as_deref(),
                    None,
                    approvals::command_options(&p),
                );
                if let TurnItemBody::ApprovalRequest { exact, .. } = &mut item.body {
                    *exact = approvals::command_is_exact(&p);
                }
                (
                    item,
                    RequestKind::Approval,
                    PendingKind::Command {
                        allow_session,
                        available_decisions: p.available_decisions,
                    },
                )
            }
            ServerRequest::FileChangeApproval(p) => {
                if self
                    .allowance_for(subagent_thread.as_deref())
                    .kinds_for(mode)
                    .contains(&ProviderRequestKind::FileChange)
                {
                    let _ = self
                        .conn
                        .respond(&id, json!({ "decision": "acceptForSession" }));
                    return;
                }
                let changes = self
                    .file_change_kinds
                    .get(&file_change_key(&p.thread_id, &p.item_id))
                    .cloned()
                    .unwrap_or_default();
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &p.item_id,
                    &request_id,
                    ordinal,
                    now,
                );
                let item = approvals::approval_item(
                    &ctx,
                    ProviderRequestKind::FileChange,
                    approvals::file_change_prompt(&changes, p.grant_root.as_deref()),
                    p.reason.as_deref(),
                    None,
                    None,
                );
                (item, RequestKind::Approval, PendingKind::FileChange)
            }
            ServerRequest::PermissionsApproval(p) => {
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &p.item_id,
                    &request_id,
                    ordinal,
                    now,
                );
                let item = approvals::approval_item(
                    &ctx,
                    approvals::request_kind_from_permissions(&p.permissions),
                    approvals::permissions_prompt(&p.permissions),
                    p.reason.as_deref(),
                    None,
                    None,
                );
                (
                    item,
                    RequestKind::Approval,
                    PendingKind::Permissions {
                        requested: p.permissions.clone(),
                    },
                )
            }
            ServerRequest::UserInput(p) => {
                if let Some(answer) =
                    approvals::full_access_mcp_tool_approval_answer(mode.clone(), &p.questions)
                {
                    let _ = self.conn.respond(&id, answer);
                    return;
                }
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &p.item_id,
                    &request_id,
                    ordinal,
                    now,
                );
                let (item, ids) =
                    approvals::user_input_item(&ctx, &p.questions, subagent_thread.is_some());
                let secret = ids
                    .iter()
                    .zip(&p.questions)
                    .filter(|(_, q)| q.is_secret)
                    .map(|((id, _), _)| id.clone())
                    .collect();
                (
                    item,
                    RequestKind::Question,
                    PendingKind::UserInput { ids, secret },
                )
            }
            ServerRequest::Elicitation(p) => {
                if mode == RuntimeMode::FullAccess {
                    let auto = approvals::elicitation::auto_approve(&p.raw);
                    if auto["action"] == "accept" {
                        let _ = self.conn.respond(&id, auto);
                        return;
                    }
                }
                let native = if p.mode.as_deref() == Some("url") {
                    p.elicitation_id
                        .clone()
                        .unwrap_or_else(|| format!("mcp-elicitation:{}", p.server_name))
                } else {
                    format!("mcp-elicitation:{}", p.server_name)
                };
                let ctx = waiting_ctx(
                    &self.spec_thread,
                    &turn_id,
                    &native,
                    &request_id,
                    ordinal,
                    now,
                );
                let accept = approvals::elicitation::response(&p.raw, RequestOutcome::Accept);
                if p.mode.as_deref() == Some("url") {
                    let (app_name, options) = approvals::elicitation::describe(&p.raw);
                    let url = p
                        .raw
                        .get("url")
                        .and_then(Value::as_str)
                        .filter(|u| !u.trim().is_empty());
                    let prompt = match (p.message.as_deref(), url) {
                        (Some(msg), Some(u)) if !msg.trim().is_empty() => {
                            Some(format!("{msg}\n{u}"))
                        }
                        (Some(msg), _) if !msg.trim().is_empty() => Some(msg.to_owned()),
                        (_, Some(u)) => Some(u.to_owned()),
                        _ => Some(format!("{} requested confirmation.", p.server_name)),
                    };
                    let item = approvals::approval_item(
                        &ctx,
                        ProviderRequestKind::McpElicitation,
                        prompt,
                        None,
                        Some(app_name),
                        Some(options),
                    );
                    (item, RequestKind::Approval, PendingKind::ElicitationUrl)
                } else if !matches!(&accept, Ok(v) if v["action"] == "accept") {
                    let fallback = p
                        .message
                        .as_deref()
                        .unwrap_or("MCP server requested input.");
                    let questions = approvals::elicitation::form_questions(&p.raw, fallback);
                    if !questions.is_empty() {
                        let item = approvals::elicitation_form_item(&ctx, questions);
                        (
                            item,
                            RequestKind::Question,
                            PendingKind::ElicitationForm { raw: p.raw.clone() },
                        )
                    } else {
                        let (app_name, options) = approvals::elicitation::describe(&p.raw);
                        let item = approvals::approval_item(
                            &ctx,
                            ProviderRequestKind::McpElicitation,
                            p.message.clone(),
                            None,
                            Some(app_name),
                            Some(options),
                        );
                        (item, RequestKind::Approval, PendingKind::ElicitationUrl)
                    }
                } else {
                    let (app_name, options) = approvals::elicitation::describe(&p.raw);
                    let item = approvals::approval_item(
                        &ctx,
                        ProviderRequestKind::McpElicitation,
                        p.message.clone(),
                        None,
                        Some(app_name),
                        Some(options),
                    );
                    (
                        item,
                        RequestKind::Approval,
                        PendingKind::Elicitation { raw: p.raw.clone() },
                    )
                }
            }
        };
        if in_turn.is_some()
            && let Some(owned) = self.owned.as_mut()
        {
            owned.ordinal += 1;
        }
        self.idle_deadline = None;
        self.pending.insert(
            key.clone(),
            Pending {
                rpc_id: id,
                kind: pending_kind,
                allowance_epoch: self.allowance_epoch,
                subagent_thread,
            },
        );
        // Cut without a mark, so the answers go first.
        let item = self.answered_secrets.hide_in_item(item);
        let summary = approvals::summary(&item);
        self.emit(match in_turn {
            Some(turn_id) => EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id: Some(item.id.clone()),
                kind,
                summary,
                item: Some(Box::new(item)),
            },
            None => EngineEvent::SessionRequestOpened {
                key,
                item_id: Some(item.id.clone()),
                kind,
                summary,
                item: Some(Box::new(item)),
            },
        });
    }
}
