//! Agent-to-client requests: terminals, client execution and permission prompts.

mod answer;
mod permission;

use super::*;
use crate::computer_use::ComputerUseArbitration;

pub(in crate::engine) use answer::{PendingPermissionRef, PermissionAnswer};

impl State {
    pub(super) fn in_plan_mode(&self) -> bool {
        is_plan_session_mode(self.modes.as_ref(), &self.config_options)
            || self.interaction_mode == Some(goat2_contracts::ProviderInteractionMode::Plan)
    }
}

fn respond_disabled_request(method: &str, responder: ValueResponder, message: &str) {
    match text_generation_request_reply(method) {
        Some(reply) => {
            let _ = responder.respond(reply);
        }
        None => {
            let _ =
                responder.respond_with_error(agent_client_protocol::Error::new(-32601, message));
        }
    }
}

impl Shared {
    fn emit_proposed_plan(&self, markdown: Option<String>, fallback: String) {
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
    }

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
        if quota::is_payload_free_auth_probe(method, &params) {
            let _ = responder.respond(json!({}));
            return;
        }
        if self.text_generation {
            respond_disabled_request(
                method,
                responder,
                "Tools and user input are disabled for text generation.",
            );
            return;
        }
        if self.strict_mcp_only_tools.is_some() && method != "session/request_permission" {
            respond_disabled_request(method, responder, "Disabled in strict MCP sandbox.");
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
                    self.emit_proposed_plan(markdown, fallback);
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
                    self.emit_proposed_plan(markdown, fallback);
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
            respond_disabled_request(method, responder, "Disabled in strict MCP sandbox.");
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
    pub(self) fn running_subagent_turn(&self, state: &State, child: &str) -> Option<String> {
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
    pub(self) fn policy_now(&self) -> RuntimePolicy {
        let mut policy = self.policy.lock().expect("policy").clone();
        policy.extra_roots.retain(|root| {
            std::fs::canonicalize(root).is_ok_and(|now| now == std::path::Path::new(root))
        });
        policy
    }

    /// What to do with an agent's own computer use now: None while nothing stands against it.
    pub(self) fn desktop_conflict(&self) -> Option<ComputerUseArbitration> {
        let arbitration = self.flavor.computer_use_arbitration();
        (arbitration != ComputerUseArbitration::Off
            && self.desktop_control.as_ref().is_some_and(|active| active()))
        .then_some(arbitration)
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

#[cfg(test)]
mod tests {
    use super::super::test_support::{active_turn, test_responder, test_shared};
    use super::*;
    use crate::computer_use::{self, ComputerUseArbitration};
    use crate::flavor::SubagentUpdate;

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
