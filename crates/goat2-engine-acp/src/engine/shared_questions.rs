//! Question items, extension questions, elicitation and pending-request cancels.

use std::sync::PoisonError;

use super::held_requests::{Filed, HeldRequest};
use super::*;

impl State {
    /// The key of a new question: `key`, or a numbered one when this turn asked under it before. An agent
    /// reuses an id for the next question of the same step (final review 7-1 finding 3), and the key names
    /// the question's item: a second one under it would replace the first in the thread.
    fn question_key(&mut self, key: String) -> String {
        let mut unused = key.clone();
        // A numbered key can itself be an id the agent used.
        while !self.question_keys.insert(unused.clone()) {
            self.request_counter += 1;
            unused = format!("{key}:{}", self.request_counter);
        }
        unused
    }

    /// Show a question that was just filed, unless the person has it from before a restart.
    #[allow(clippy::too_many_arguments)] // reason: how it was filed, beside what the event says
    fn open_question(
        &mut self,
        fingerprint: Option<String>,
        held: Option<HeldRequest>,
        turn_id: String,
        key: String,
        summary: String,
        item: TurnItem,
        out: &mut Vec<EngineEvent>,
    ) {
        let item = Some(Box::new(item));
        let now = HeldRequest {
            key: key.clone(),
            sequence: self.request_counter,
            fingerprint: String::new(),
            kind: RequestKind::Question,
            summary: summary.clone(),
            item: item.clone(),
            answer: None,
            answered_in: None,
        };
        if !self.note_asked(fingerprint, held, now) {
            out.push(EngineEvent::RequestOpened {
                turn_id,
                key,
                item_id: None,
                kind: RequestKind::Question,
                summary,
                item,
            });
        }
    }
}

impl Shared {
    pub(super) fn request_item(
        &self,
        state: &mut State,
        turn_id: &str,
        key: &str,
        body: TurnItemBody,
    ) -> TurnItem {
        let now = rfc3339_ms(now_ms());
        let ordinal = state
            .turn
            .as_ref()
            .map(|t| t.projector.next_ordinal())
            .unwrap_or(state.ordinal);
        TurnItem {
            id: ItemId::new(format!("{turn_id}:request:{key}")),
            thread_id: self.thread_id.clone(),
            run_id: None,
            provider_thread_id: Some(self.session_id()),
            provider_turn_id: Some(turn_id.to_owned()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: TurnItemStatus::Waiting,
            title: None,
            started_at: Some(now.clone()),
            completed_at: None,
            updated_at: now,
            body,
        }
    }

    /// v1 `requestUserInput` for a flavor's extension request: open a question on the turn and keep
    /// the agent's request until the person answers; outside a turn it is dismissed.
    pub(super) fn on_ext_question(
        &self,
        native_id: String,
        summary: String,
        questions: Vec<goat2_contracts::UserInputQuestion>,
        answer: ExtAnswer,
        provider_native: bool,
        responder: ValueResponder,
    ) {
        let mut out = Vec::new();
        {
            let mut state = self.state();
            let Some(turn_id) = state.turn.as_ref().map(|t| t.turn_id.clone()) else {
                drop(state);
                let _ = responder.respond(answer(None));
                return;
            };
            let fingerprint = held_requests::fingerprint(
                "question",
                Some(&native_id),
                &json!([summary, questions]),
            );
            let Some(Filed {
                key,
                responder,
                held,
            }) = state.file_request(fingerprint.as_deref(), responder, |state| {
                state.question_key(format!("question:{native_id}"))
            })
            else {
                return;
            };
            if let Some(turn) = state.turn.as_mut() {
                turn.projector.close_segments(&mut out);
            }
            let item = self.request_item(
                &mut state,
                &turn_id,
                &key,
                TurnItemBody::UserInputRequest {
                    restart_message_eligible: (!provider_native
                        && !questions.is_empty()
                        && questions.iter().all(|q| !q.question.trim().is_empty()))
                    .then_some(true),
                    request_id: RequestId::new(key.as_str()),
                    questions,
                },
            );
            state.pending.insert(
                key.clone(),
                Pending::ExtQuestion {
                    responder: responder.into(),
                    answer,
                },
            );
            state.open_question(fingerprint, held, turn_id, key, summary, item, &mut out);
        }
        for event in out {
            emit(self, event);
        }
    }

    pub(super) fn on_elicitation(&self, params: Value, responder: ValueResponder, nested: bool) {
        let provider_native = self.provider_native_request(&params);
        let respond = |responder: ValueResponder, response: Value| {
            let value = if nested {
                json!({ "action": response })
            } else {
                response
            };
            let _ = responder.respond(value);
        };
        let mode = params.get("mode").and_then(Value::as_str).unwrap_or("form");
        let message = text_field(&params, "message").unwrap_or_default();
        let policy = self.policy.lock().expect("policy").clone();
        let native_id = text_field(&params, "elicitationId");
        let disposition =
            mcp_tool_approval_elicitation_disposition(&policy, &params, native_id.as_deref());
        let mut out = Vec::new();
        {
            let mut state = self.state();
            let unique_id =
                str_field(&params, "elicitationId").filter(|id| state.url_completions.observe(id));
            if disposition == Some(Disposition::Allow) {
                drop(state);
                respond(responder, json!({"action": "accept", "content": {}}));
                return;
            }
            let Some(turn_id) = state.turn.as_ref().map(|t| t.turn_id.clone()) else {
                drop(state);
                if mode == "url" {
                    // A probe with a URL sign-in handler holds the request open until the person
                    // answers (v1 probe.ts:466-487).
                    if self.probe
                        && let Some(handler) = self.url_auth.clone()
                        && let Some(action) = probe_url_auth_action(&params, &message)
                    {
                        self.auth_required(Some(action.url.clone()), Some(message));
                        let wait = tokio::spawn(async move {
                            let accepted = handler(action).await;
                            let answer = json!(if accepted { "accept" } else { "decline" });
                            let _ = responder.respond(if nested {
                                json!({ "action": { "action": answer } })
                            } else {
                                json!({ "action": answer })
                            });
                        });
                        self.url_auth_waits
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(wait.abort_handle());
                        return;
                    }
                    // Outside a turn: the link goes to the host's session sign-in (kept in memory
                    // only) and the agent is told the person has it. A probe declines: nobody can
                    // consent there (v1 probe.ts:440-466 without a coordinator).
                    let url = text_field(&params, "url");
                    let action = if self.probe || url.is_none() {
                        "decline"
                    } else {
                        "accept"
                    };
                    self.auth_required(url, Some(message));
                    respond(responder, json!({ "action": action }));
                } else {
                    respond(responder, json!({"action": "cancel"}));
                }
                return;
            };
            if let Some(turn) = state.turn.as_mut() {
                turn.projector.close_segments(&mut out);
            }
            state.request_counter += 1;
            if mode == "url" {
                // The host remembers answered sign-in keys for this entire connection.
                // Reused wire ids must still get a fresh manual request.
                let key = format!("url-elicitation:{}", state.request_counter);
                // v1 registry onUrlElicitation (adapter.ts:5329-5362, coordinator
                // requestUrlAuthentication): the agent's request stays open until the person
                // accepts or declines. The link goes only through AuthRequired, which the host
                // keeps in memory (SigninLink: links carry one-time codes and never enter the
                // thread log); its key is this request, answered by answer_request(key,
                // Accept | Decline) (engine-api step 3a). It names the turn, so the host ties it to
                // the run and declines it when the run ends (lane C): the agent then hears decline
                // and no session-level sign-in is left waiting.
                let Some(url) = text_field(&params, "url") else {
                    drop(state);
                    for event in out {
                        emit(self, event);
                    }
                    respond(responder, json!({"action": "decline"}));
                    return;
                };
                state.pending.insert(
                    key.clone(),
                    Pending::Elicitation {
                        responder: responder.into(),
                        form: None,
                        url_attempt: unique_id
                            .filter(|_| self.matches_elicitation_session(&params))
                            .map(|id| UrlAttempt {
                                id: id.to_owned(),
                                turn_id: turn_id.clone(),
                            }),
                        nested,
                    },
                );
                drop(state);
                for event in out {
                    emit(self, event);
                }
                emit(
                    self,
                    EngineEvent::AuthRequired {
                        turn_id: Some(turn_id),
                        url: Some(url),
                        message: if message.is_empty() {
                            format!("Sign in to {} to continue.", self.flavor.driver())
                        } else {
                            message
                        },
                        key: Some(key),
                    },
                );
                return;
            }
            let schema = params
                .get("requestedSchema")
                .cloned()
                .unwrap_or(Value::Null);
            // v1 adapter.ts:5367-5388: the flavor's own form first, then the generic mapping
            // (Devin's `cognition.ai/allowOther` lets a single choice take free text).
            let allow_other = params
                .get("_meta")
                .and_then(|m| m.get("cognition.ai/allowOther"))
                == Some(&Value::Bool(true));
            let form = match self.flavor.extract_elicitation_form(&params) {
                Some(native) => Some(QuestionForm::Native(
                    with_optional_choices(native, &schema),
                    required_ids(&schema),
                )),
                None => {
                    parse_elicitation_form(&schema, &message, allow_other).map(QuestionForm::Parsed)
                }
            };
            let Some(form) = form else {
                drop(state);
                for event in out {
                    emit(self, event);
                }
                respond(responder, json!({"action": "decline"}));
                return;
            };
            let fingerprint = held_requests::fingerprint(
                "elicitation",
                native_id.as_deref(),
                &json!([params.get("sessionId"), message, schema]),
            );
            let Some(Filed {
                key,
                responder,
                held,
            }) = state.file_request(fingerprint.as_deref(), responder, |state| {
                let id = native_id.unwrap_or_else(|| state.request_counter.to_string());
                state.question_key(format!("elicitation:{id}"))
            })
            else {
                drop(state);
                for event in out {
                    emit(self, event);
                }
                return;
            };
            let questions = match &form {
                QuestionForm::Parsed(form) => form.questions.clone(),
                QuestionForm::Native(form, _) => form.questions.clone(),
            };
            let item = self.request_item(
                &mut state,
                &turn_id,
                &key,
                TurnItemBody::UserInputRequest {
                    restart_message_eligible: (!provider_native
                        && !questions.is_empty()
                        && questions.iter().all(|q| !q.question.trim().is_empty()))
                    .then_some(true),
                    request_id: RequestId::new(key.as_str()),
                    questions,
                },
            );
            state.pending.insert(
                key.clone(),
                Pending::Elicitation {
                    responder: responder.into(),
                    form: Some(form),
                    url_attempt: None,
                    nested,
                },
            );
            let summary = if message.is_empty() {
                "The agent has a question".into()
            } else {
                message
            };
            state.open_question(fingerprint, held, turn_id, key, summary, item, &mut out);
        }
        for event in out {
            emit(self, event);
        }
    }

    /// Answer every open request as cancelled (ACP: a cancelled prompt cancels its requests).
    /// `unresolved`: the turn failed under them, so the session's next process may ask them again
    /// ([held_requests]). Otherwise they are over.
    pub(super) fn cancel_pending(
        &self,
        state: &mut State,
        out: &mut Vec<EngineEvent>,
        unresolved: bool,
    ) {
        state.url_completions.cancel();
        state.question_keys = state.held.iter().map(|held| held.key.clone()).collect();
        state.withdrawing.clear();
        if !unresolved {
            state.drop_unresolved();
        }
        for (key, pending) in std::mem::take(&mut state.pending) {
            state.note_closed(&key, unresolved);
            match pending {
                Pending::Permission { responder, .. } => {
                    let _ = responder.respond(cancelled());
                }
                Pending::Elicitation {
                    responder, nested, ..
                } => {
                    let response = json!({"action": "cancel"});
                    let _ = responder.respond(if nested {
                        json!({ "action": response })
                    } else {
                        response
                    });
                }
                Pending::ExtQuestion { responder, answer } => {
                    let _ = responder.respond(answer(None));
                }
            }
            out.push(EngineEvent::RequestClosed { key });
        }
    }
}
