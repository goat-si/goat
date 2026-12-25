//! Approvals and questions of the OpenCode 2 session (`apps/engine-helper/src/engines/opencode2/session.ts`
//! `openPermission`, `openForm`, `answerRequest`, `recoverRequests`).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{RequestKind, RuntimeMode};
use goat2_engine_api::{EngineError, RequestAnswer, TurnOutcome};
use serde_json::{Map, Value, json};

use super::Inner;
use super::api::ApiError;
use super::approval;
use super::settle::base;
use super::state::{
    MAX_BUFFERED_BYTES, MAX_BUFFERED_EVENTS, PendingKind, State, bytes, closed_request_key, kind,
};
use crate::common::items::item;
use crate::seam::LogLevel;
use crate::v2::forms::{self, Form};
use crate::v2::permissions::{PermissionRequest, permission_kind, permission_reply};

const SECOND: Duration = Duration::from_secs(1);

/// A form OpenCode asked for that GOAT cannot show.
pub(super) struct Unsupported {
    pub turn: Option<String>,
    pub form: Value,
    pub reason: String,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A waiting request item (`status: "waiting", completedAt: null`); `call` is the tool call that asks.
fn waiting_item(
    id: &str,
    call: Option<&str>,
    turn_id: &str,
    now: &str,
    kind: &str,
    body: Map<String, Value>,
    session: bool,
) -> Value {
    let mut item_base = base(id, call.unwrap_or(id), turn_id, now);
    item_base.status = Some("waiting");
    let mut value = item(&item_base, kind, body);
    value["completedAt"] = Value::Null;
    if session {
        value["providerTurnId"] = Value::Null;
    }
    value
}

impl Inner {
    /// `session.ts:671-686` `openPermission`: `in_turn` opens it in the active turn.
    pub(super) fn open_permission(&self, st: &mut State, in_turn: bool, request: &Value) {
        let id = text(request, "id").to_owned();
        if st.has_request(&id) {
            return;
        }
        let turn = if in_turn { st.active.as_ref() } else { None };
        let source = request
            .get("source")
            .and_then(|source| source.get("id"))
            .and_then(Value::as_str);
        let tool = turn
            .and_then(|turn| source.and_then(|source| turn.tool(source)))
            .map(|tool| (tool.name.clone(), tool.input.clone()));
        let call = source.filter(|_| tool.is_some());
        let turn_id = turn.map(|turn| turn.id.clone());
        let action = text(request, "action");
        let request_kind = permission_kind(action, tool.as_ref().map(|(name, _)| name.as_str()));
        let goat_server = self.names();
        let formatted = approval::format(
            request,
            tool.as_ref().map(|(name, input)| (name.as_str(), input)),
            goat_server.as_deref(),
        );
        st.insert_request(
            id.clone(),
            PendingKind::Permission {
                value: request.clone(),
                non_cacheable: formatted.non_cacheable,
            },
        );
        let mut body = Map::from_iter([
            ("requestId".to_owned(), json!(id)),
            ("requestKind".to_owned(), json!(request_kind)),
            ("prompt".to_owned(), json!(formatted.prompt)),
        ]);
        if let Some(reason) = &formatted.reason {
            body.insert("reason".into(), json!(reason));
        }
        let now = self.now();
        match turn_id {
            None => {
                st.session_requests.insert(id.clone());
                let value = waiting_item(&id, None, "", &now, "approval_request", body, true);
                self.sink.session_request_opened(
                    &id,
                    Some(&id),
                    RequestKind::Approval,
                    &formatted.summary,
                    Some(value),
                );
            }
            Some(turn_id) => {
                let value =
                    waiting_item(&id, call, &turn_id, &now, "approval_request", body, false);
                self.sink.request_opened(
                    &turn_id,
                    &id,
                    Some(&id),
                    RequestKind::Approval,
                    &formatted.summary,
                    Some(value),
                );
            }
        }
    }

    /// `session.ts:687-706` `openForm` up to its first `await`: opens a supported form, or names
    /// what an unsupported one asks for so the caller cancels it.
    pub(super) fn open_form_locked(
        &self,
        st: &mut State,
        in_turn: bool,
        form: &Value,
    ) -> Option<Unsupported> {
        let id = text(form, "id").to_owned();
        if st.has_request(&id) {
            return None;
        }
        let turn = if in_turn {
            st.active.as_ref().map(|turn| turn.id.clone())
        } else {
            None
        };
        let parsed = serde_json::from_value::<Form>(form.clone())
            .map_err(|_| "a form GOAT cannot read".to_owned());
        let questions = match parsed.and_then(|parsed| forms::questions(&parsed)) {
            Ok(questions) => questions,
            Err(reason) => {
                return Some(Unsupported {
                    turn,
                    form: form.clone(),
                    reason,
                });
            }
        };
        st.insert_request(
            id.clone(),
            PendingKind::Form {
                value: form.clone(),
            },
        );
        let body = Map::from_iter([
            ("requestId".to_owned(), json!(id)),
            ("questions".to_owned(), json!(questions)),
        ]);
        let now = self.now();
        match turn {
            None => {
                st.session_requests.insert(id.clone());
                let session_turn = format!("{}:session", self.engine_ref);
                let value = waiting_item(
                    &id,
                    None,
                    &session_turn,
                    &now,
                    "user_input_request",
                    body,
                    true,
                );
                self.sink.session_request_opened(
                    &id,
                    Some(&id),
                    RequestKind::Question,
                    "OpenCode question",
                    Some(value),
                );
            }
            Some(turn_id) => {
                let value =
                    waiting_item(&id, None, &turn_id, &now, "user_input_request", body, false);
                self.sink.request_opened(
                    &turn_id,
                    &id,
                    Some(&id),
                    RequestKind::Question,
                    "OpenCode question",
                    Some(value),
                );
            }
        }
        None
    }

    /// `openForm` whole.
    pub(super) async fn open_form(self: &Arc<Self>, in_turn: bool, form: Value) {
        let unsupported = {
            let mut st = self.st();
            self.open_form_locked(&mut st, in_turn, &form)
        };
        if let Some(unsupported) = unsupported {
            self.cancel_unsupported_form(unsupported).await;
        }
    }

    /// `session.ts:690-694`: cancel a form GOAT cannot show, then fail its turn (or the session).
    pub(super) async fn cancel_unsupported_form(self: &Arc<Self>, unsupported: Unsupported) {
        let form_id = text(&unsupported.form, "id").to_owned();
        let session_id = text(&unsupported.form, "sessionID").to_owned();
        if self
            .call(10 * SECOND, self.api.form_cancel(&session_id, &form_id))
            .await
            .is_err()
        {
            let mut st = self.st();
            self.broken(
                &mut st,
                "OpenCode 2 unsupported form could not be cancelled",
            );
            return;
        }
        if session_id == self.engine_ref {
            self.wait_for_cancelled_form("form", vec![form_id]);
        }
        let message = format!(
            "OpenCode asked for {}, which cannot be shown",
            unsupported.reason
        );
        let mut st = self.st();
        match unsupported.turn {
            Some(turn) => self.finish(&mut st, &turn, TurnOutcome::Failed { reason: message }),
            None => self.broken(&mut st, &message),
        }
    }

    /// Close a request the server settled (`permission.replied`, `form.replied`, `form.cancelled`).
    pub(super) fn close_request(&self, st: &mut State, event: &Value) {
        if let Some(key) = closed_request_key(event) {
            st.session_requests.remove(&key);
            if st.remove_request(&key) {
                self.sink.request_closed(&key);
            }
        }
    }

    /// `session.ts:347-367` `recoverRequests`: request events a rejected takeover held, replayed on
    /// a later task (dropped when a reconnect happened meanwhile).
    pub(super) fn recover_requests(self: &Arc<Self>, st: &mut State, events: Vec<Value>) {
        let added: usize = events.iter().map(bytes).sum();
        let held = st
            .recovered_request_events
            .as_ref()
            .map_or(0, VecDeque::len);
        if held + events.len() > MAX_BUFFERED_EVENTS
            || st.request_recovery_bytes + added > MAX_BUFFERED_BYTES
        {
            self.broken(st, "OpenCode 2 request recovery buffer exceeded its limit");
            return;
        }
        st.request_recovery_bytes += added;
        let generation = st.stream_generation;
        let entries = events.into_iter().map(|event| (event, generation));
        if let Some(queue) = st.recovered_request_events.as_mut() {
            queue.extend(entries);
            return;
        }
        st.recovered_request_events = Some(entries.collect());
        let done = crate::v2::timing::Signal::new();
        st.request_recovery_done = Some(done.clone());
        let inner = self.clone();
        tokio::spawn(async move {
            loop {
                let entry = {
                    let mut st = inner.st();
                    if st.closed {
                        break;
                    }
                    let Some((event, generation)) = st
                        .recovered_request_events
                        .as_mut()
                        .and_then(VecDeque::pop_front)
                    else {
                        break;
                    };
                    st.request_recovery_bytes =
                        st.request_recovery_bytes.saturating_sub(bytes(&event));
                    if generation != st.stream_generation {
                        inner.sink.log(LogLevel::Debug, &format!("OpenCode 2 session {}: dropping stale request recovery event after reconnect", inner.engine_ref));
                        continue;
                    }
                    match kind(&event) {
                        "permission.asked" => {
                            inner.open_permission(&mut st, false, super::state::data(&event));
                            continue;
                        }
                        "form.created" => event,
                        "permission.replied" | "form.replied" | "form.cancelled" => {
                            inner.close_request(&mut st, &event);
                            continue;
                        }
                        _ => continue,
                    }
                };
                let form = super::state::data(&entry)
                    .get("form")
                    .cloned()
                    .unwrap_or(Value::Null);
                inner.open_form(false, form).await;
            }
            let mut st = inner.st();
            st.recovered_request_events = None;
            st.request_recovery_bytes = 0;
            if st
                .request_recovery_done
                .as_ref()
                .is_some_and(|current| current.same(&done))
            {
                st.request_recovery_done = None;
            }
            done.abort();
        });
    }

    /// `session.ts:952-975` `answerRequest`.
    pub(super) async fn answer_request(
        &self,
        key: &str,
        answer: RequestAnswer,
    ) -> Result<(), EngineError> {
        let (pending, session_request, settings) = {
            let mut st = self.st();
            let session_request = st.session_requests.contains(key);
            let settings = st.settings.clone();
            let Some(request) = st.requests.iter_mut().find(|request| request.key == key) else {
                return Err(EngineError::Transport("No open OpenCode request".into()));
            };
            if request.answering {
                return Err(EngineError::Transport(
                    "OpenCode request is already being answered".into(),
                ));
            }
            request.answering = true;
            (request.clone(), session_request, settings)
        };
        let outcome = serde_json::to_value(&answer.outcome)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let result: Result<(), Answer> = match &pending.kind {
            PendingKind::Form { value } => {
                let form = serde_json::from_value::<Form>(value.clone()).map_err(|_| {
                    Answer::Helper("OpenCode form contains a form GOAT cannot read".into())
                });
                match form.and_then(|form| {
                    forms::reply(
                        &form,
                        &outcome,
                        answer.answers.as_ref(),
                        answer.text.as_deref(),
                    )
                    .map_err(Answer::Helper)
                    .map(|reply| (form, reply))
                }) {
                    Err(error) => Err(error),
                    Ok((form, reply)) => {
                        let answered =
                            if reply.get("type").and_then(Value::as_str) == Some("cancel") {
                                self.call(
                                    10 * SECOND,
                                    self.api.form_cancel(&form.session_id, &form.id),
                                )
                                .await
                            } else {
                                let value = reply.get("answer").cloned().unwrap_or(Value::Null);
                                self.call(
                                    10 * SECOND,
                                    self.api.form_reply(&form.session_id, &form.id, value),
                                )
                                .await
                            };
                        answered.map_err(Answer::Api)
                    }
                }
            }
            PendingKind::Permission {
                value,
                non_cacheable,
            } => {
                self.answer_permission(value, &answer, *non_cacheable, &settings)
                    .await
            }
        };
        let mut st = self.st();
        if let Some(request) = st
            .requests
            .iter_mut()
            .find(|request| request.serial == pending.serial)
        {
            request.answering = false;
        }
        match result {
            Ok(()) => {
                st.session_requests.remove(key);
                if st.remove_request(key) {
                    self.sink.request_closed(key);
                }
                Ok(())
            }
            // v1 adapter.ts:4015-4030 and adapterUtilities.ts:76-80 treat a missing form as settled.
            Err(Answer::Api(error))
                if session_request
                    && matches!(pending.kind, PendingKind::Form { .. })
                    && error.form_not_found(key) =>
            {
                st.session_requests.remove(key);
                if st
                    .requests
                    .iter()
                    .any(|request| request.serial == pending.serial)
                    && st.remove_request(key)
                {
                    self.sink.request_closed(key);
                }
                Ok(())
            }
            Err(Answer::Helper(message)) => Err(EngineError::Transport(message)),
            Err(Answer::Api(_)) => Err(EngineError::Transport(
                "OpenCode 2 request response failed".into(),
            )),
        }
    }

    /// The permission half of `answerRequest`: grants stay scoped to the asking session and are
    /// pushed to it before the server is answered once.
    async fn answer_permission(
        &self,
        value: &Value,
        answer: &RequestAnswer,
        non_cacheable: bool,
        settings: &crate::seam::Settings,
    ) -> Result<(), Answer> {
        let session_id = text(value, "sessionID").to_owned();
        let save: Vec<String> = value
            .get("save")
            .and_then(Value::as_array)
            .map(|save| {
                save.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let grants = self
            .st()
            .grants
            .get(&session_id)
            .cloned()
            .unwrap_or_default();
        let request = PermissionRequest {
            id: text(value, "id"),
            session_id: &session_id,
            action: text(value, "action"),
            save: &save,
        };
        let (reply, next) = permission_reply(&request, &answer.outcome, &grants, non_cacheable)
            .map_err(|message| Answer::Helper(message.to_owned()))?;
        if next.len() != grants.len() {
            let applied = if settings.runtime_mode == RuntimeMode::FullAccess {
                Vec::new()
            } else {
                next.clone()
            };
            let permissions = self.rules(settings, &applied);
            self.call(
                10 * SECOND,
                self.api.session_update(&session_id, permissions),
            )
            .await
            .map_err(Answer::Api)?;
            self.st().grants.insert(session_id.clone(), next);
        }
        self.call(10 * SECOND, self.api.permission_reply(&reply))
            .await
            .map_err(Answer::Api)
    }
}

/// Why an answer failed: a `HelperError` text or a server error.
enum Answer {
    Helper(String),
    Api(ApiError),
}
