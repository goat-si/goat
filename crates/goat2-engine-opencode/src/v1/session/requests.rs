//! OpenCode permission and question requests, and detached child results.
//!
//! Ports `formatOpenCodeApproval`, `findTrackedTool`, `openRequest`, `settleChild`,
//! `openSessionRequest`, `withdrawBackground` and `answerRequest` of
//! `apps/engine-helper/src/engines/opencode/session.ts:44-72,217-219,575-621,832-849`.

use std::sync::Arc;

use goat2_contracts::{RequestKind, RequestOutcome, TurnItemStatus};
use goat2_engine_api::{EngineError, RequestAnswer};
use serde_json::{Map, Value, json};

use super::{
    Inner,
    state::{Background, Pending, Shared, Turn, first_emit, text},
};
use crate::{
    common::{
        approval_text::{Ask, describe, options},
        items::item,
        screen_approval::{
            detect_goat_screen_call, format_goat_screen_approval, is_non_cacheable_goat_approval,
            sanitize_approval_part,
        },
    },
    v1::{permissions::question_id, project::project_tool},
};

/// An approval's copy (`FormattedApproval`, `screenApproval.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Approval {
    pub summary: String,
    pub prompt: String,
    pub reason: Option<String>,
    pub is_screen: bool,
    pub non_cacheable: bool,
    /// Prompt and reason are the whole command or target.
    pub exact: bool,
}

/// `session.ts:44-72` `formatOpenCodeApproval`: fixed screen-tool copy for GOAT's screen runners,
/// else the command, file or resource it is about ([describe]) with the tool and call id. A GOAT tool, and a request
/// that names nothing, keeps `OpenCode <permission> approval`.
pub(super) fn format_approval(request: &Value, tracked: Option<&Value>) -> Approval {
    let empty = Map::new();
    let metadata = request
        .get("metadata")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let meta_tool = metadata
        .get("toolName")
        .and_then(Value::as_str)
        .or_else(|| metadata.get("tool").and_then(Value::as_str));
    let call_id = request
        .get("tool")
        .and_then(|tool| text(tool, "callID"))
        .or_else(|| text(request, "id"))
        .unwrap_or("");
    let permission = text(request, "permission").unwrap_or("");
    let tracked_tool = tracked.and_then(|part| text(part, "tool"));
    let candidates: Vec<&str> = [Some(permission), tracked_tool, meta_tool]
        .into_iter()
        .flatten()
        .collect();
    let mut inputs = Vec::new();
    if let Some(input) = tracked
        .and_then(|part| part.get("state"))
        .and_then(|state| state.get("input"))
    {
        inputs.push(input.clone());
    }
    inputs.push(Value::Object(metadata.clone()));
    let patterns: Vec<&str> = request
        .get("patterns")
        .and_then(Value::as_array)
        .map(|patterns| patterns.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if let Some(screen) = detect_goat_screen_call(&candidates, &inputs, &patterns, None) {
        let copy = format_goat_screen_approval(screen, call_id);
        return Approval {
            summary: text(&copy, "summary").unwrap_or("Screen tool").to_owned(),
            prompt: text(&copy, "prompt").unwrap_or("Screen tool").to_owned(),
            reason: text(&copy, "reason").map(str::to_owned),
            is_screen: true,
            non_cacheable: true,
            exact: false,
        };
    }
    let non_cacheable = is_non_cacheable_goat_approval(&candidates, None);
    let described = (!non_cacheable)
        .then(|| {
            describe(&Ask {
                permission,
                tool: tracked_tool.or(meta_tool),
                inputs: &inputs,
                patterns: &patterns,
            })
        })
        .flatten();
    let clean_tool = tracked_tool
        .or(meta_tool)
        .map(sanitize_approval_part)
        .unwrap_or_default();
    let clean_call = sanitize_approval_part(call_id);
    let asker = (!clean_tool.is_empty()).then(|| {
        if clean_call.is_empty() {
            format!("Tool: {clean_tool}")
        } else {
            format!("Tool: {clean_tool}; call {clean_call}")
        }
    });
    let (prompt, detail, exact) = match described {
        Some(described) => (described.prompt, described.detail, described.exact),
        None => (
            format!(
                "OpenCode {} approval",
                sanitize_approval_part(&permission.to_lowercase())
            ),
            None,
            false,
        ),
    };
    let reason: Vec<String> = asker.into_iter().chain(detail).collect();
    Approval {
        summary: prompt.clone(),
        prompt,
        reason: (!reason.is_empty()).then(|| reason.join("; ")),
        is_screen: false,
        non_cacheable,
        exact,
    }
}

/// The approval kind a permission name maps to (`session.ts:592,616`).
fn request_kind(permission: &str) -> &'static str {
    match permission.to_lowercase().as_str() {
        "edit" | "write" | "patch" | "apply_patch" => "file-change",
        "read" | "glob" | "grep" | "lsp" | "external_directory" => "file-read",
        _ => "command",
    }
}

/// The questions of a `question.asked` request as `user_input_request` questions.
fn questions(request: &Value) -> Vec<Value> {
    let Some(list) = request.get("questions").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .enumerate()
        .map(|(index, question)| {
            let header = text(question, "header").unwrap_or("").trim();
            let asked = text(question, "question").unwrap_or("").trim();
            let fallback = format!("Question {}", index + 1);
            let mut fields = Map::new();
            fields.insert(
                "id".into(),
                json!(question_id(index, text(question, "header").unwrap_or(""))),
            );
            fields.insert(
                "header".into(),
                json!(if header.is_empty() {
                    fallback.as_str()
                } else {
                    header
                }),
            );
            let shown = if !asked.is_empty() {
                asked
            } else if !header.is_empty() {
                header
            } else {
                fallback.as_str()
            };
            fields.insert("question".into(), json!(shown));
            if let Some(options) = question.get("options") {
                fields.insert("options".into(), options.clone());
            }
            if let Some(multiple) = question.get("multiple") {
                fields.insert("multiSelect".into(), multiple.clone());
            }
            if let Some(custom) = question.get("custom") {
                fields.insert("allowCustomAnswer".into(), custom.clone());
            }
            Value::Object(fields)
        })
        .collect()
}

/// The approval item body (`requestId`, `requestKind`, `prompt`, `reason`, `options`, `exact`).
fn approval_body(key: &str, request: &Value, approval: &Approval) -> Map<String, Value> {
    let mut body = Map::new();
    body.insert("requestId".into(), json!(key));
    body.insert(
        "requestKind".into(),
        json!(request_kind(text(request, "permission").unwrap_or(""))),
    );
    body.insert("prompt".into(), json!(approval.prompt));
    if let Some(reason) = &approval.reason {
        body.insert("reason".into(), json!(reason));
    }
    body.insert("options".into(), json!(options(approval.non_cacheable)));
    if approval.exact {
        body.insert("exact".into(), json!(true));
    }
    body
}

impl Inner {
    /// `session.ts:575-582` `findTrackedTool`: the turn's tool part with the request's call id.
    fn tracked_tool<'a>(turn: &'a Turn, request: &Value) -> Option<&'a Value> {
        let call = request.get("tool").and_then(|tool| text(tool, "callID"))?;
        turn.parts
            .values()
            .find(|part| text(part, "type") == Some("tool") && text(part, "callID") == Some(call))
    }

    /// `session.ts:583-597` `openRequest`: a request of the active turn (or one of its children).
    pub(super) fn open_request(&self, turn: &Turn, s: &mut Shared, request: Pending) {
        let value = match &request {
            Pending::Permission { value, .. } | Pending::Question { value } => value.clone(),
        };
        let Some(key) = text(&value, "id").map(str::to_owned) else {
            return;
        };
        if s.requests.contains(&key) {
            return;
        }
        let now = self.sink.now();
        let mut base = self.base(&key, &turn.id, &now);
        base.status = Some("waiting");
        base.native_id = Self::tracked_tool(turn, &value)
            .and_then(|part| text(part, "callID"))
            .or(Some(&key));
        match request {
            Pending::Question { value } => {
                let body = Map::from_iter([
                    ("requestId".to_owned(), json!(key)),
                    ("questions".to_owned(), Value::Array(questions(&value))),
                ]);
                let request_item = item(&base, "user_input_request", body);
                s.requests.insert(key.clone(), Pending::Question { value });
                self.sink.request_opened(
                    &turn.id,
                    &key,
                    Some(&key),
                    RequestKind::Question,
                    "OpenCode question",
                    Some(request_item),
                );
            }
            Pending::Permission { value, .. } => {
                let approval = format_approval(&value, Self::tracked_tool(turn, &value));
                let request_item = item(
                    &base,
                    "approval_request",
                    approval_body(&key, &value, &approval),
                );
                s.requests.insert(
                    key.clone(),
                    Pending::Permission {
                        value,
                        is_screen: approval.is_screen,
                        non_cacheable: approval.non_cacheable,
                    },
                );
                self.sink.request_opened(
                    &turn.id,
                    &key,
                    Some(&key),
                    RequestKind::Approval,
                    &approval.summary,
                    Some(request_item),
                );
            }
        }
    }

    /// `session.ts:606-621` `openSessionRequest`: a request while no turn runs (no `providerTurnId`).
    pub(super) fn open_session_request(&self, s: &mut Shared, request: Pending) {
        let value = match &request {
            Pending::Permission { value, .. } | Pending::Question { value } => value.clone(),
        };
        let Some(key) = text(&value, "id").map(str::to_owned) else {
            return;
        };
        if s.requests.contains(&key) {
            return;
        }
        s.session_requests.insert(key.clone());
        let now = self.sink.now();
        let mut base = self.base(&key, "", &now);
        base.status = Some("waiting");
        let without_turn = |mut value: Value| {
            if let Some(fields) = value.as_object_mut() {
                fields.insert("providerTurnId".into(), Value::Null);
            }
            value
        };
        match request {
            Pending::Question { value } => {
                let body = Map::from_iter([
                    ("requestId".to_owned(), json!(key)),
                    ("questions".to_owned(), Value::Array(questions(&value))),
                ]);
                let request_item = without_turn(item(&base, "user_input_request", body));
                s.requests.insert(key.clone(), Pending::Question { value });
                self.sink.session_request_opened(
                    &key,
                    Some(&key),
                    RequestKind::Question,
                    "OpenCode question",
                    Some(request_item),
                );
            }
            Pending::Permission { value, .. } => {
                let approval = format_approval(&value, None);
                let request_item = without_turn(item(
                    &base,
                    "approval_request",
                    approval_body(&key, &value, &approval),
                ));
                s.requests.insert(
                    key.clone(),
                    Pending::Permission {
                        value,
                        is_screen: approval.is_screen,
                        non_cacheable: approval.non_cacheable,
                    },
                );
                self.sink.session_request_opened(
                    &key,
                    Some(&key),
                    RequestKind::Approval,
                    &approval.summary,
                    Some(request_item),
                );
            }
        }
    }

    /// `session.ts:598-605` `settleChild`: a detached child ended; its task completes on the turn
    /// that spawned it (even one that already finished).
    pub(super) fn settle_child(&self, s: &mut Shared, id: &str, status: TurnItemStatus) {
        let Some(child) = s.detached_children.remove(id) else {
            return;
        };
        let state = child.part.get("state").unwrap_or(&Value::Null);
        self.sink.subagent_update(
            Some(&child.turn_id),
            id,
            status.clone(),
            text(state, "title"),
            None,
        );
        let now = self.sink.now();
        let mut projected = project_tool(&child.part, &child.turn_id, &now, &child.instance_id);
        if status != TurnItemStatus::Completed
            && let Some(fields) = projected.as_object_mut()
        {
            fields.insert("status".into(), json!(status.as_str()));
        }
        let part_id = text(&child.part, "id").unwrap_or("");
        if first_emit(&child.emitted, part_id) {
            self.sink.item_completed(
                &child.turn_id,
                projected,
                Some((child.turn_id.clone(), part_id.to_owned())),
            );
        }
    }

    /// `session.ts:217-219` `withdrawBackground`: withdraw an offered continuation once.
    pub(super) fn withdraw_background(&self, background: &mut Background) {
        if background.offered && !background.withdrawn {
            background.withdrawn = true;
            self.sink.continuation_withdrawn(&background.key);
        }
    }

    /// `session.ts:832-849` `answerRequest`: reply to a permission (`once`, `always` unless a screen or
    /// non-cacheable GOAT tool, else `reject`) or answer or reject a question; then it is closed.
    pub(super) async fn answer_request(
        self: &Arc<Self>,
        key: &str,
        answer: RequestAnswer,
    ) -> Result<(), EngineError> {
        let request = self.lock().s.requests.get(key).cloned();
        let Some(request) = request else {
            return Err(EngineError::Transport("No open OpenCode request".into()));
        };
        let failed = |_| EngineError::Transport("OpenCode request response failed".into());
        match request {
            Pending::Permission {
                is_screen,
                non_cacheable,
                ..
            } => {
                let reply = match answer.outcome {
                    RequestOutcome::Accept => "once",
                    RequestOutcome::AcceptAlways | RequestOutcome::AcceptForSession => {
                        if is_screen || non_cacheable {
                            "once"
                        } else {
                            "always"
                        }
                    }
                    _ => "reject",
                };
                self.api
                    .permission_reply(key, reply)
                    .await
                    .map_err(failed)?;
            }
            Pending::Question { .. }
                if matches!(
                    answer.outcome,
                    RequestOutcome::Cancel | RequestOutcome::Decline
                ) =>
            {
                self.api.question_reject(key).await.map_err(failed)?;
            }
            Pending::Question { value } => {
                let text_answer = answer.text.as_deref().filter(|text| !text.is_empty());
                if answer.answers.is_none() && text_answer.is_none() {
                    return Err(EngineError::Transport(
                        "OpenCode question requires answers".into(),
                    ));
                }
                let values = answer.answers.unwrap_or_default();
                let present = |key: Option<&str>| {
                    key.and_then(|key| values.get(key))
                        .filter(|value| !value.is_null())
                        .cloned()
                };
                let answers: Vec<Vec<String>> = value
                    .get("questions")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .enumerate()
                            .map(|(index, question)| {
                                let header = text(question, "header");
                                let raw = present(Some(&question_id(index, header.unwrap_or(""))))
                                    .or_else(|| present(header))
                                    .or_else(|| present(text(question, "question")))
                                    .or_else(|| {
                                        (index == 0)
                                            .then(|| answer.text.clone().map(Value::String))
                                            .flatten()
                                    });
                                match raw {
                                    Some(Value::Array(items)) => items
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_owned)
                                        .collect(),
                                    Some(Value::String(raw)) if !raw.trim().is_empty() => vec![raw],
                                    _ => Vec::new(),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.api
                    .question_reply(key, answers)
                    .await
                    .map_err(failed)?;
            }
        }
        let mut st = self.lock();
        st.s.session_requests.remove(key);
        if st.s.requests.remove(key).is_some() {
            self.sink.request_closed(key);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod tests;
