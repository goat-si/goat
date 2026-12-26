//! index.ts `notify`: one MSP notification against the session state, under the state lock.

use std::sync::Arc;

use serde_json::{Value, json};

use super::Inner;
use super::agents::{Outliving, is_agent};
use super::state::{EVENT_BUFFER_CAP, State, Turn, Wake};
use crate::muse::items::{project_item, todo_list_item, turn_failure};
use crate::muse::usage::parse_subscription_usage;

/// `typeof value === "string"`.
pub(super) fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `p.subagentOrigin !== undefined`: the member is present (even `null`).
fn has_subagent_origin(p: &Value) -> bool {
    p.get("subagentOrigin").is_some()
}

/// `p.turnId ?? p.item?.turnId` (`??` skips `null`).
fn native_turn_id(p: &Value) -> Option<&Value> {
    p.get("turnId").filter(|v| !v.is_null()).or_else(|| {
        p.get("item")
            .and_then(|item| item.get("turnId"))
            .filter(|v| !v.is_null())
    })
}

/// The native key of an approval or question notification (index.ts `requestKey`).
pub(super) fn native_request_key(method: &str, p: &Value) -> String {
    let approval = method.starts_with("approval");
    let id = if approval {
        p.get("approvalId")
    } else {
        p.get("userInputId")
    };
    let id = match id {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => "undefined".to_string(),
        Some(other) => other.to_string(),
    };
    format!("{}:{id}", if approval { "approval" } else { "question" })
}

/// /shell|bash|exec_command/i on a tool name.
pub(super) fn is_shell_tool(tool: &str) -> bool {
    let lower = tool.to_lowercase();
    ["shell", "bash", "exec_command"]
        .iter()
        .any(|p| lower.contains(p))
}

fn is_shell_item(native: &Value) -> bool {
    string(native, "kind") == Some("userShell")
        || is_shell_tool(string(native, "tool").unwrap_or(""))
}

/// `a.revision >= b.revision` in JS: false unless both are numbers.
pub(super) fn revision_not_newer(previous: &Value, next: &Value) -> bool {
    match (
        previous.get("revision").and_then(Value::as_f64),
        next.get("revision").and_then(Value::as_f64),
    ) {
        (Some(previous), Some(next)) => previous >= next,
        _ => false,
    }
}

impl Inner {
    /// index.ts `delta`: stream one native delta (or end a stream when `finalize`).
    pub(super) fn delta(
        &self,
        state_kinds: &mut std::collections::HashMap<String, &'static str>,
        turn_id: &str,
        item_id: &str,
        text: &str,
        finalize: bool,
        kind: &'static str,
    ) {
        let key = format!("{turn_id}:{item_id}");
        if finalize {
            self.flush_item(&key);
            state_kinds.remove(&key);
            return;
        }
        if state_kinds.get(&key).is_some_and(|known| *known != kind) {
            return;
        }
        state_kinds.insert(key.clone(), kind);
        if text.is_empty() {
            return;
        }
        if kind == "assistant_text" {
            self.emit(
                json!({ "type": "text_delta", "turnId": turn_id, "itemId": key, "text": text }),
            );
        } else {
            self.emit(json!({
                "type": "content_delta",
                "turnId": turn_id,
                "itemId": key,
                "streamKind": kind,
                "text": text,
            }));
        }
    }

    /// index.ts `emitItem`: one completed item, once per turn.
    pub(super) fn emit_item(&self, turn: &mut Turn, native: &Value) {
        let Some(item_id) = string(native, "itemId") else {
            return;
        };
        let id = format!("{}:{item_id}", turn.id);
        if !turn.completed.insert(id.clone()) {
            return;
        }
        if let Some(value) = project_item(
            native,
            &turn.id,
            &id,
            &Self::now(),
            &self.config.model_instance_id,
        ) {
            self.emit(json!({
                "type": "item_completed",
                "turnId": turn.id,
                "item": value,
                "locator": { "turnId": turn.id, "itemId": item_id },
            }));
        }
    }

    /// index.ts `notify`.
    pub(super) fn notify(self: &Arc<Self>, state: &mut State, method: &str, p: Value) {
        if state.closed {
            return;
        }
        // usage/changed is account-wide and carries no sessionId (v1 adapter.ts:1257-1264).
        if method == "usage/changed" {
            if let Some(usage) = parse_subscription_usage(&p, &self.config.usage_instance_id) {
                self.emit(json!({ "type": "provider_usage", "usage": usage }));
            }
            return;
        }
        if string(&p, "sessionId") != Some(self.engine_ref.as_str()) {
            return;
        }
        if method == "view/gap" {
            return self.fail_locked(state, "Muse delivery gap requires session recovery");
        }
        if method == "session/closed" {
            return self.fail_locked(state, "Muse session closed");
        }
        // Once per notification, before a turn's buffer (a replay comes through `replay`).
        state.background.observe(method, &p);
        self.replay(state, method, p);
    }

    /// The rest of `notify`, also for what a turn or a held wake buffered.
    pub(super) fn replay(self: &Arc<Self>, state: &mut State, method: &str, p: Value) {
        if state.closed {
            return;
        }
        if let Some(turn) = state.active.as_mut()
            && (!turn.admitted || turn.draining)
        {
            if turn.queue.len() >= EVENT_BUFFER_CAP {
                return self.fail_locked(state, "Muse event inbox exceeded capacity");
            }
            turn.queue.push((method.to_string(), p));
            return;
        }
        // Context usage is session-wide (no turn id): v1 adapter.ts:1268-1289. Bad values are ignored.
        if method == "session/contextUsage" {
            if let Some(usage) = state.usage.context_usage(&p) {
                let turn_id = state
                    .active
                    .as_ref()
                    .map(|turn| json!(turn.id))
                    .unwrap_or(Value::Null);
                self.emit(json!({ "type": "token_usage", "turnId": turn_id, "usage": usage }));
            }
            return;
        }
        let request_key = native_request_key(method, &p);
        let foreign_question = method.starts_with("userInput/")
            && match state.active.as_ref() {
                None => true,
                Some(turn) => string(&p, "turnId")
                    .is_some_and(|id| id != turn.native && !turn.joined.contains(id)),
            };
        if method == "approval/resolved" {
            state.child_accepts.remove(&request_key);
        }
        let child = has_subagent_origin(&p);
        // v1 adapter.ts:1183-1199: Muse does not pass allowAll to workflow children, so under full
        // access GOAT accepts their approvals itself and shows one only if accepting fails.
        if child
            && (method == "approval/requested" || method == "approval/updated")
            && self.config.full_access
        {
            if method == "approval/updated"
                && !state.child_accepts.contains_key(&request_key)
                && !state.shown_keys.contains_key(&request_key)
            {
                return;
            }
            state.next_token += 1;
            let token = state.next_token;
            state.child_accepts.insert(request_key.clone(), token);
            let inner = Arc::clone(self);
            tokio::spawn(async move { inner.accept_child_approval(request_key, token, p).await });
            return;
        }
        let settles = method == "approval/resolved" || method == "userInput/settled";
        let opens = matches!(
            method,
            "approval/requested" | "approval/updated" | "userInput/requested"
        );
        let shown = state
            .shown_keys
            .get(&request_key)
            .cloned()
            .unwrap_or_else(|| request_key.clone());
        let runless_settle =
            settles && state.pending(&shown).is_some_and(|pending| pending.runless);
        if (child && method.starts_with("approval/")) || foreign_question || runless_settle {
            if opens {
                self.open_request(state, None, method, &p);
            } else if settles {
                self.close_request(state, method, &p);
            }
            return;
        }
        if self.notify_outliving(state, method, &p) {
            return;
        }
        let native_id = native_turn_id(&p).cloned();
        if let Some(wake) = state.wake.as_mut()
            && native_id.as_ref().and_then(Value::as_str) == Some(wake.id.as_str())
        {
            if wake.events.len() >= EVENT_BUFFER_CAP {
                return self.fail_locked(state, "Muse wake event buffer exceeded capacity");
            }
            wake.events.push((method.to_string(), p));
            return;
        }
        if state.active.is_none() {
            if settles {
                self.close_request(state, method, &p);
            }
            if method == "turn/started" {
                self.offer_wake(state, &p);
            }
            return;
        }
        if state.active.as_ref().is_some_and(|turn| turn.compacting)
            && self.notify_compaction(state, method, &p)
        {
            return;
        }
        self.notify_turn(state, method, p, native_id);
    }

    /// A Muse turn that GOAT did not start: offered to the host, its events held until it is taken.
    pub(super) fn offer_wake(&self, state: &mut State, p: &Value) {
        let Some(id) = string(p, "turnId").filter(|_| state.wake.is_none()) else {
            return;
        };
        let offer = format!("continuation:{}", uuid::Uuid::new_v4());
        state.wake = Some(Wake {
            id: id.to_string(),
            offer: offer.clone(),
            events: Vec::new(),
        });
        self.emit(json!({
            "type": "continuation_requested",
            "key": offer,
            "text": "Background work completed",
        }));
    }

    /// The part of `notify` that runs with an admitted, draining-finished turn.
    fn notify_turn(self: &Arc<Self>, state: &mut State, method: &str, p: Value, id: Option<Value>) {
        let id = id.as_ref().and_then(Value::as_str).map(str::to_string);
        let Some(turn) = state.active.as_mut() else {
            return;
        };
        if method == "turn/started"
            && let Some(id) = &id
            && *id != turn.native
        {
            turn.joined.insert(id.clone());
        }
        if let Some(id) = &id
            && *id != turn.native
            && !turn.joined.contains(id)
            && !(method.starts_with("approval/") && has_subagent_origin(&p))
        {
            return;
        }
        match method {
            "item/started" | "item/updated" | "item/completed" => self.on_item(state, method, p),
            "item/delta" => self.on_delta(state, p),
            "turn/foregroundCompleted" if string(&p, "turnId") == Some(turn.native.as_str()) => {
                turn.foreground_completed = true;
            }
            "turn/completed" if string(&p, "turnId") == Some(turn.native.as_str()) => {
                self.on_turn_completed(state, &p)
            }
            "turn/retryScheduled" | "turn/modelRetryScheduled" => {
                if let Some(event) = retry_event(&turn.id, &p) {
                    self.emit(event);
                }
            }
            "approval/requested" | "approval/updated" | "userInput/requested" => {
                let turn_id = turn.id.clone();
                self.open_request(state, Some(turn_id), method, &p);
            }
            "approval/resolved" | "userInput/settled" => self.close_request(state, method, &p),
            // v1 adapter.ts:1461-1480: turn token counts join the snapshot only once context usage is known.
            "session/tokenUsage" => {
                let turn_id = turn.id.clone();
                if let Some(usage) = state.usage.token_usage(&p) {
                    self.emit(json!({ "type": "token_usage", "turnId": turn_id, "usage": usage }));
                }
            }
            "session/todoListChanged" if p.get("items").is_some_and(Value::is_array) => {
                if let Some(value) = todo_list_item(&turn.id, &p["items"], &Self::now()) {
                    self.emit(json!({
                        "type": "item_completed",
                        "turnId": turn.id,
                        "item": value,
                        "locator": { "turnId": turn.id, "itemId": "todo" },
                    }));
                }
            }
            _ => {}
        }
    }

    fn on_item(&self, state: &mut State, method: &str, p: Value) {
        let Some(turn) = state.active.as_mut() else {
            return;
        };
        let Some(native) = p
            .get("item")
            .filter(|item| string(item, "itemId").is_some())
        else {
            return;
        };
        let item_id = string(native, "itemId").unwrap_or_default().to_string();
        if turn
            .item(&item_id)
            .is_some_and(|previous| revision_not_newer(previous, native))
        {
            return;
        }
        turn.set_item(item_id.clone(), native.clone());
        turn.deltas.clear_item(&item_id);
        let in_progress = string(native, "status") == Some("inProgress");
        if !in_progress {
            self.delta(
                &mut state.delta_kinds,
                &turn.id,
                &item_id,
                "",
                true,
                "assistant_text",
            );
        }
        if is_agent(native) {
            let agent = turn.agents.entry(item_id).or_default();
            self.agent_progress(agent, &turn.id, native);
            self.item_changed.notify_waiters();
        } else if method == "item/started" && in_progress {
            self.emit_started(&turn.id, native, &format!("{}:{item_id}", turn.id));
        }
        if method == "item/completed" || (!in_progress && method == "item/updated") {
            state.finished.put(native);
            self.emit_item(turn, native);
        }
    }

    fn on_delta(&self, state: &mut State, p: Value) {
        let Some(turn) = state.active.as_mut() else {
            return;
        };
        let (Some(item_id), Some(delta)) = (string(&p, "itemId"), string(&p, "delta")) else {
            return;
        };
        let turn_id = turn.id.clone();
        let Some(native) = turn
            .items
            .iter_mut()
            .find(|(key, _)| key == item_id)
            .map(|(_, v)| v)
        else {
            return;
        };
        if string(native, "status") != Some("inProgress") {
            return;
        }
        let field = p
            .get("field")
            .filter(|f| !f.is_null())
            .and_then(Value::as_str)
            .unwrap_or("text");
        if !turn.deltas.apply(item_id, native, field, delta) {
            return;
        }
        let kind = string(native, "kind").unwrap_or("");
        let stream = if kind == "agentMessage" && field == "text" {
            Some("assistant_text")
        } else if kind == "reasoning" && (field == "text" || field.starts_with("summary.")) {
            Some("reasoning_text")
        } else if is_shell_item(native) && matches!(field, "output" | "visibleOutput" | "text") {
            Some("command_output")
        } else {
            None
        };
        let item_id = item_id.to_string();
        if let Some(stream) = stream {
            self.delta(
                &mut state.delta_kinds,
                &turn_id,
                &item_id,
                delta,
                false,
                stream,
            );
        }
    }

    fn on_turn_completed(&self, state: &mut State, p: &Value) {
        let Some(mut turn) = state.active.take() else {
            return;
        };
        turn.finish();
        let terminal_completed = string(p, "terminal") == Some("completed");
        let open: Vec<Value> = turn
            .items
            .iter()
            .filter(|(_, native)| string(native, "status") == Some("inProgress"))
            .map(|(_, native)| native.clone())
            .collect();
        for mut native in open {
            let item_id = string(&native, "itemId").unwrap_or_default().to_string();
            self.delta(
                &mut state.delta_kinds,
                &turn.id,
                &item_id,
                "",
                true,
                "assistant_text",
            );
            let background_tool = string(&native, "kind") == Some("toolCall")
                && (turn.foreground_completed
                    || native.get("background").and_then(Value::as_bool) == Some(true));
            if is_agent(&native) || (background_tool && terminal_completed) {
                let agent = turn.agents.remove(&item_id).unwrap_or_default();
                let mut left = Outliving {
                    turn_id: turn.id.clone(),
                    native,
                    agent,
                };
                if !terminal_completed {
                    left.native["status"] = json!("cancelled");
                    self.finish_outliving(state, left);
                } else {
                    // It runs on in the background and is filed under this turn when it ends.
                    state.outliving.insert(item_id, left);
                }
                continue;
            }
            native["status"] = json!(if terminal_completed {
                "completed"
            } else {
                "cancelled"
            });
            self.emit_item(&mut turn, &native);
        }
        let (outcome, failure, auth) = turn_failure(p, &turn.id, turn.interrupted, &Self::now());
        if let Some(auth) = auth {
            self.emit(auth);
        }
        if let Some(failure) = failure {
            self.emit(json!({ "type": "item_completed", "turnId": turn.id, "item": failure, "locator": null }));
        }
        let keys: Vec<String> = state
            .pending
            .iter()
            .filter(|(_, pending)| !pending.runless)
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            state.remove_pending(&key);
            state.forget_shown(&key);
            self.emit(json!({ "type": "request_closed", "key": key }));
        }
        self.emit(json!({ "type": "turn_finished", "turnId": turn.id, "outcome": outcome }));
    }
}

/// A JS number as JSON: integral values stay integers (`2`, never `2.0`).
fn js_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// A scheduled retry, live. The host files its row and shows the wait. Muse counts the first request as
/// attempt one, so `maxAttempts` retries are one less. The provider's own words are never passed on.
fn retry_event(turn_id: &str, p: &Value) -> Option<Value> {
    let number = |key: &str| p.get(key).and_then(Value::as_f64);
    let status = p.get("httpStatus").and_then(Value::as_u64);
    let message = match status {
        Some(status) => format!("Muse's model request failed (HTTP {status}) and is retried"),
        None => "Muse's model request failed and is retried".to_string(),
    };
    // A word of Muse's own vocabulary, never free text.
    let code = string(p, "errorKind").filter(|kind| {
        (1..=64).contains(&kind.len())
            && kind.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    Some(json!({
        "type": "provider_retry",
        "turnId": turn_id,
        "failure": {
            "class": "provider_error",
            "message": message,
            "code": code,
            "retryable": true,
        },
        "retry": {
            "attempt": js_number(number("attempt")?),
            "maxAttempts": number("maxAttempts").map(|max| js_number((max - 1.0).max(1.0))),
            "retryDelayMs": number("retryDelayMs").map(|ms| js_number(ms.trunc())),
        },
    }))
}
