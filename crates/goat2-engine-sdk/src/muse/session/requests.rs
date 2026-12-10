//! Approvals and questions: open, close and answer (index.ts `openRequest`, `closeRequest`,
//! `answerRequest`, `acceptChildApproval`).

use std::sync::Arc;

use goat2_engine_api::{EngineError, RequestAnswer};
use serde_json::{Map, Value, json};

use super::Inner;
use super::notify::native_request_key;
use super::state::{Pending, State};
use crate::muse::approvals::{
    approval_request_item, child_accept_choice, choose_approval_choice, format_approval,
    question_answers, question_request_item, request_kind_for,
};

/// `params.key` copied into a decide/answer only when present (`undefined` members vanish in JSON).
fn copy(from: &Value, key: &str, to: &mut Map<String, Value>, as_key: &str) {
    if let Some(value) = from.get(key) {
        to.insert(as_key.into(), value.clone());
    }
}

impl Inner {
    /// index.ts `closeRequest`.
    pub(super) fn close_request(&self, state: &mut State, method: &str, p: &Value) {
        let native_key = native_request_key(method, p);
        let key = state.shown_keys.remove(&native_key).unwrap_or(native_key);
        if state.remove_pending(&key).is_some() {
            self.emit(json!({ "type": "request_closed", "key": key }));
        }
    }

    /// index.ts `openRequest`: show (or re-show) a request under a fresh GOAT handle.
    pub(super) fn open_request(
        &self,
        state: &mut State,
        turn_id: Option<String>,
        method: &str,
        p: &Value,
    ) {
        let approval = method.starts_with("approval");
        let Some(id) = p
            .get(if approval {
                "approvalId"
            } else {
                "userInputId"
            })
            .and_then(Value::as_str)
        else {
            return;
        };
        let native_key = format!("{}:{id}", if approval { "approval" } else { "question" });
        let shown = state.shown_keys.get(&native_key).cloned();
        if method == "approval/updated" && shown.is_none() {
            return;
        }
        let key = format!(
            "{}:{}",
            if approval { "approval" } else { "question" },
            uuid::Uuid::new_v4()
        );
        // A new revision of a request already shown: close the old handle, open the new one.
        if let Some(shown) = shown
            && state.remove_pending(&shown).is_some()
        {
            self.emit(json!({ "type": "request_closed", "key": shown }));
        }
        state.shown_keys.insert(native_key, key.clone());
        let runless = turn_id.is_none();
        let base_turn = turn_id.clone().unwrap_or_else(|| "session".to_string());
        let now = Self::now();
        let (item, summary, kind, pending) = if approval {
            let formatted = format_approval(p, id);
            let request_kind = request_kind_for(p.get("subject").unwrap_or(&Value::Null));
            let item = approval_request_item(
                &base_turn,
                &key,
                id,
                &now,
                &formatted,
                request_kind,
                runless,
            );
            let pending = Pending {
                params: p.clone(),
                runless,
                shown: Vec::new(),
                is_screen: formatted.is_screen,
                non_cacheable: formatted.non_cacheable,
            };
            (item, formatted.summary, "approval", pending)
        } else {
            let mut mint = || uuid::Uuid::new_v4().to_string();
            let (item, shown) = question_request_item(
                &base_turn,
                &key,
                id,
                &now,
                p.get("questions").unwrap_or(&Value::Null),
                runless,
                &mut mint,
            );
            let pending = Pending {
                params: p.clone(),
                runless,
                shown,
                is_screen: false,
                non_cacheable: false,
            };
            (
                item,
                "Muse asks a question".to_string(),
                "question",
                pending,
            )
        };
        state.set_pending(key.clone(), pending);
        let mut event = json!({
            "key": key,
            "itemId": format!("request:{key}"),
            "kind": kind,
            "summary": summary,
            "item": item,
        });
        match turn_id {
            Some(turn_id) => {
                event["type"] = json!("request_opened");
                event["turnId"] = json!(turn_id);
            }
            None => event["type"] = json!("session_request_opened"),
        }
        self.emit(event);
    }

    /// index.ts `acceptChildApproval`: accept a workflow child's approval under full access with the
    /// lowest-scope "approved" choice; show it only if that fails and Muse has not settled it meanwhile.
    pub(super) async fn accept_child_approval(self: Arc<Self>, key: String, token: u64, p: Value) {
        let choice = child_accept_choice(p.get("availableChoices").unwrap_or(&Value::Null));
        let accepted = match (choice, p.get("approvalId").and_then(Value::as_str)) {
            (Some(choice), Some(approval_id)) => {
                let mut params = Map::new();
                params.insert("approvalId".into(), json!(approval_id));
                copy(&p, "currentRequirementId", &mut params, "requirementId");
                params.insert("choiceId".into(), json!(choice));
                self.command("approval/decide", params, None, None)
                    .await
                    .is_ok()
            }
            _ => false,
        };
        if accepted {
            return;
        }
        let mut state = self.lock();
        if state.closed || state.child_accepts.get(&key) != Some(&token) {
            return;
        }
        // A queued resolution or a queued newer revision both supersede this accept.
        let queued = state.active.as_ref().is_some_and(|turn| {
            turn.queue.iter().any(|(method, params)| {
                (method == "approval/resolved" || method == "approval/updated")
                    && params.get("approvalId") == p.get("approvalId")
            })
        });
        if queued {
            return;
        }
        self.open_request(&mut state, None, "approval/requested", &p);
    }
}

/// index.ts `answerRequest`.
pub(super) async fn answer_request(
    inner: &Arc<Inner>,
    key: &str,
    answer: RequestAnswer,
) -> Result<(), EngineError> {
    let decision = {
        let state = inner.lock();
        let Some(request) = state.pending(key) else {
            drop(state);
            // An old revision's or unknown handle never decides the requirement shown now.
            inner.emit(json!({ "type": "request_closed", "key": key }));
            return Ok(());
        };
        let p = &request.params;
        if key.starts_with("approval:") {
            let outcome = serde_json::to_value(answer.outcome).unwrap_or(Value::Null);
            let outcome = outcome.as_str().unwrap_or("");
            let choice = choose_approval_choice(
                p.get("availableChoices").unwrap_or(&Value::Null),
                outcome,
                request.is_screen || request.non_cacheable,
            )
            .ok_or_else(|| {
                EngineError::Transport("Muse did not offer this approval decision".into())
            })?;
            let mut params = Map::new();
            copy(p, "approvalId", &mut params, "approvalId");
            copy(p, "currentRequirementId", &mut params, "requirementId");
            params.insert("choiceId".into(), json!(choice));
            ("approval/decide", params)
        } else {
            let answers = question_answers(&request.shown, &answer)
                .map_err(|_| EngineError::Transport("Muse question answer is invalid".into()))?;
            let mut params = Map::new();
            copy(p, "userInputId", &mut params, "userInputId");
            params.insert("answers".into(), answers);
            ("userInput/answer", params)
        }
    };
    inner
        .command(decision.0, decision.1, None, None)
        .await
        .map(|_| ())
        .map_err(|_| EngineError::Transport("Muse could not answer the request".into()))
}
