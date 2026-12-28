//! Routing one OpenCode 2 bus event (`apps/engine-helper/src/engines/opencode2/session.ts:469-669`
//! `route`). The whole route runs in one locked section; only cancelling an unsupported form
//! awaits, after it, as the TS `return this.openForm(...)` did.

use std::sync::Arc;

use goat2_contracts::TurnItemStatus;
use goat2_engine_api::TurnOutcome;
use serde_json::{Map, Value, json};

use super::Inner;
use super::requests::Unsupported;
use super::settle::{base, detach, set_detached};
use super::state::{
    ChildStatus, MAX_BUFFERED_BYTES, MAX_BUFFERED_EVENTS, State, SteerOutcome, Texts, Tool, Wake,
    bytes, data, event_id, event_session, field, is_request_event, is_terminal, kind,
};
use crate::common::billing_retry;
use crate::common::failures::{
    FailureCategory, FailureSignal, account_signal, extract_reset_at_from_text,
    extract_reset_at_from_value, failure_category, safe_failure,
};
use crate::common::items::{error_item, error_item_with_reset_at, item};
use crate::common::step_end::error_names_schema_failure;
use crate::v2::events::js_text;
use crate::v2::project::{
    Projected, SubagentIds, ToolContext, project_tool_completion, project_tool_start,
};

/// The most a child's streamed text part may hold (`session.ts:501,570`), in UTF-16 units.
const MAX_CHILD_TEXT: usize = 1024 * 1024;
const MAX_CHILD_TEXTS: usize = 4096;

/// A string's JavaScript length.
fn js_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// A terminal event's child status.
fn terminal_status(kind: &str) -> ChildStatus {
    match kind {
        "session.execution.succeeded" => ChildStatus::Completed,
        "session.execution.failed" => ChildStatus::Failed,
        _ => ChildStatus::Interrupted,
    }
}

/// The text key and new value of a child text event over its earlier value.
fn child_text(event: &Value, texts: Option<&Texts>) -> (String, String) {
    let key = format!(
        "{}:{}",
        js_text(data(event).get("assistantMessageID")),
        js_text(data(event).get("ordinal"))
    );
    let value = if kind(event) == "session.text.delta" {
        format!(
            "{}{}",
            texts.and_then(|texts| texts.get(&key)).unwrap_or_default(),
            js_text(data(event).get("delta"))
        )
    } else {
        field(event, "text").unwrap_or_default().to_owned()
    };
    (key, value)
}

pub(super) const TURN_INPUT_PREFIX: &str = "msg_goat2_turn_";
pub(super) const STEER_INPUT_PREFIX: &str = "msg_goat2_steer_";
/// Earlier GOAT 2 builds left these in OpenCode's durable inbox.
const LEGACY_TURN_INPUT_PREFIX: &str = "msg_t3_turn_";
const LEGACY_STEER_INPUT_PREFIX: &str = "msg_t3_steer_";

pub(super) fn is_own_steer(inbox_id: &str) -> bool {
    inbox_id.starts_with(STEER_INPUT_PREFIX) || inbox_id.starts_with(LEGACY_STEER_INPUT_PREFIX)
}

pub(super) fn is_own_user_input(inbox_id: &str) -> bool {
    inbox_id.starts_with(TURN_INPUT_PREFIX)
        || inbox_id.starts_with(LEGACY_TURN_INPUT_PREFIX)
        || is_own_steer(inbox_id)
}

impl Inner {
    /// Route one event.
    pub(super) async fn route(self: &Arc<Self>, event: Value, replay: bool) {
        let unsupported = {
            let mut st = self.st();
            self.route_locked(&mut st, &event, replay)
        };
        if let Some(unsupported) = unsupported {
            self.cancel_unsupported_form(unsupported).await;
        }
    }

    pub(super) fn route_locked(
        self: &Arc<Self>,
        st: &mut State,
        event: &Value,
        replay: bool,
    ) -> Option<Unsupported> {
        let kind = kind(event);
        let session = event_session(event);
        let own = session.as_deref() == Some(self.engine_ref.as_str());
        if kind == "session.deleted" && own {
            self.broken(st, "OpenCode 2 native session was deleted");
            return None;
        }
        if st.active.is_some()
            && session.is_none()
            && (kind == "session.execution.started" || is_terminal(kind))
        {
            self.broken(st, "OpenCode 2 execution event could not be routed");
            return None;
        }
        if kind == "session.created"
            && let Some(parent) = field(event, "parentID")
            && (parent == self.engine_ref || st.has_child(parent))
            && let Some(child) = field(event, "sessionID")
        {
            st.add_child(child);
        }
        if st.active.is_none()
            && own
            && (kind == "session.tool.progress" || kind == "session.tool.success")
            && let Some(child) = data(event)
                .get("metadata")
                .and_then(|m| m.get("sessionID"))
                .and_then(Value::as_str)
        {
            let tool_id = field(event, "id");
            let named = st.wakes.last().is_some_and(|wake| {
                wake.events.iter().any(|prior| {
                    super::state::kind(prior) == "session.tool.input.started"
                        && field(prior, "id") == tool_id
                        && field(prior, "name") == Some("subagent")
                })
            });
            if named {
                st.add_child(child);
            }
        }
        // The goal is the session's, whether or not a turn runs.
        if own && kind == super::goal::CHANGED {
            self.on_goal_changed(st, event);
            return None;
        }
        let owned = own || session.as_deref().is_some_and(|id| st.has_child(id));
        st.track_shell(event, owned);
        if !owned {
            return None;
        }
        if is_request_event(kind) && st.recovered_request_events.is_some() {
            let size = bytes(event);
            let held = st
                .recovered_request_events
                .as_ref()
                .map_or(0, |queue| queue.len());
            if held >= MAX_BUFFERED_EVENTS || st.request_recovery_bytes + size > MAX_BUFFERED_BYTES
            {
                self.broken(st, "OpenCode 2 request recovery buffer exceeded its limit");
                return None;
            }
            st.request_recovery_bytes += size;
            let generation = st.stream_generation;
            if let Some(queue) = st.recovered_request_events.as_mut() {
                queue.push_back((event.clone(), generation));
            }
            return None;
        }
        if st.discarding_wake && own {
            if is_terminal(kind) {
                st.discarding_wake = false;
                return None;
            }
            if !is_request_event(kind) {
                return None;
            }
        }
        if let Some(child) = session.as_deref().filter(|_| !own)
            && self.route_detached_child(st, event, child)
        {
            return None;
        }
        if own && kind == "session.inbox.enqueued" {
            self.on_subagent_report(st, event);
        }
        if own && st.awaiting_cancelled_form {
            if kind == "form.cancelled" {
                if let Some(id) = field(event, "id") {
                    st.cancelled_request_ids.remove(id);
                }
            } else if kind == "permission.replied"
                && field(event, "reply") == Some("reject")
                && let Some(id) = field(event, "requestID")
            {
                st.cancelled_request_ids.remove(id);
            }
            if is_terminal(kind) {
                if st.cancelled_request_ids.is_empty() {
                    st.awaiting_cancelled_form = false;
                    if let Some(timer) = st.cancelled_form_timer.take() {
                        timer.abort();
                    }
                }
                return None;
            }
        }
        if st.active.is_none() {
            return self.route_without_turn(st, event, own);
        }
        self.route_turn(st, event, own, session.as_deref(), replay)
    }

    /// `session.ts:490-517`: events of a child that has detached subagents. True when consumed.
    fn route_detached_child(self: &Arc<Self>, st: &mut State, event: &Value, child: &str) -> bool {
        let kind = kind(event);
        if kind == "session.execution.started" {
            st.add_running_child(child);
            // It works again, so its earlier end is not this run's.
            let sessions = &st.subagent_sessions;
            st.early_ends
                .retain(|id, _| sessions.get(id).map(String::as_str) != Some(child));
        } else if is_terminal(kind) {
            st.remove_running_child(child);
        }
        let children: Vec<String> = st
            .detached
            .iter()
            .filter(|(_, c)| c.child_id == child)
            .map(|(id, _)| id.clone())
            .collect();
        let active_children: Vec<String> = st
            .active
            .as_ref()
            .map(|turn| {
                turn.tools
                    .iter()
                    .filter(|(_, tool)| {
                        tool.name == "subagent" && tool.child_id.as_deref() == Some(child)
                    })
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if children.len() + active_children.len() > 1 {
            for (id, detached) in st.detached.iter_mut() {
                if children.contains(id) {
                    detached.ambiguous = true;
                }
            }
            if let Some(turn) = st.active.as_mut() {
                for (id, tool) in turn.tools.iter_mut() {
                    if active_children.contains(id) {
                        tool.ambiguous = true;
                    }
                }
            }
        }
        let text_event = kind == "session.text.delta" || kind == "session.text.ended";
        if children.is_empty() || !(text_event || is_terminal(kind)) {
            return false;
        }
        for id in &children {
            let Some(detached) = st
                .detached
                .iter_mut()
                .find(|(key, _)| key == id)
                .map(|(_, c)| c)
            else {
                continue;
            };
            let ambiguous = detached.ambiguous;
            if !ambiguous && text_event {
                let (key, value) = child_text(event, Some(&detached.texts));
                if js_len(&value) > MAX_CHILD_TEXT || detached.texts.len() > MAX_CHILD_TEXTS {
                    self.broken(st, "OpenCode 2 detached child output exceeded its limit");
                    return true;
                }
                detached.texts.set(key, value);
            }
            if is_terminal(kind) {
                let status = terminal_status(kind);
                if status == ChildStatus::Failed && !ambiguous {
                    self.finish_detached(st, id, status, None);
                } else {
                    let waiting = if status == ChildStatus::Failed {
                        ChildStatus::Interrupted
                    } else {
                        status
                    };
                    self.wait_for_report(st, id, waiting);
                }
            }
        }
        if is_terminal(kind)
            && let Some(turn_id) = st.active.as_ref().map(|turn| turn.id.clone())
        {
            for id in &active_children {
                let Some(tool) = st
                    .active
                    .as_ref()
                    .and_then(|turn| turn.tool(id))
                    .filter(|tool| tool.background)
                    .cloned()
                else {
                    continue;
                };
                set_detached(st, id.clone(), detach(child, &turn_id, id, tool, true));
                let status = if kind == "session.execution.succeeded" {
                    ChildStatus::Completed
                } else {
                    ChildStatus::Interrupted
                };
                self.wait_for_report(st, id, status);
                if let Some(turn) = st.active.as_mut() {
                    turn.remove_tool(id);
                    turn.completed_tools.insert(id.clone());
                }
            }
        }
        true
    }

    /// `session.ts:528-551`: an event while no turn runs (out-of-turn requests and wakes).
    fn route_without_turn(
        self: &Arc<Self>,
        st: &mut State,
        event: &Value,
        own: bool,
    ) -> Option<Unsupported> {
        let kind = kind(event);
        let inbox_id = field(event, "inboxID").unwrap_or_default().to_owned();
        if own
            && kind == "session.inbox.enqueued"
            && data(event)["item"]["type"] == "user"
            && !is_own_user_input(&inbox_id)
        {
            if st.external_prompts.len() >= MAX_BUFFERED_EVENTS
                && !st.external_prompts.contains_key(&inbox_id)
            {
                self.broken(st, "OpenCode 2 external prompt limit exceeded");
                return None;
            }
            let text = data(event)["item"]["payload"]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            st.external_prompts.insert(inbox_id.clone(), text);
        }
        match kind {
            "permission.asked" => {
                self.open_permission(st, false, data(event));
                return None;
            }
            "form.created" => {
                let form = data(event).get("form").cloned().unwrap_or(Value::Null);
                return self.open_form_locked(st, false, &form);
            }
            "permission.replied" | "form.replied" | "form.cancelled" => {
                self.close_request(st, event);
                return None;
            }
            _ => {}
        }
        let wake_running = st.wakes.last().is_some_and(|wake| wake.running);
        if kind == "session.inbox.cancelled" || (kind == "session.inbox.delivered" && !wake_running)
        {
            st.external_prompts.remove(&inbox_id);
        }
        if own && kind == "session.execution.started" && !wake_running {
            let wake = Wake::new();
            let key = wake.key.clone();
            st.wakes.push(wake);
            self.offer_wake(st, &key, false);
        }
        if st.wakes.last().is_some_and(|wake| wake.running) {
            let size = bytes(event);
            let wake = st.wakes.last_mut()?;
            if wake.events.len() >= MAX_BUFFERED_EVENTS || wake.bytes + size > MAX_BUFFERED_BYTES {
                self.broken(
                    st,
                    "OpenCode 2 continuation event buffer exceeded its limit",
                );
                return None;
            }
            wake.events.push(event.clone());
            wake.bytes += size;
            if own && is_terminal(kind) {
                wake.running = false;
            }
        }
        None
    }

    /// `session.ts:552-669`: an event while a turn runs.
    fn route_turn(
        self: &Arc<Self>,
        st: &mut State,
        event: &Value,
        own: bool,
        session: Option<&str>,
        replay: bool,
    ) -> Option<Unsupported> {
        let kind = kind(event);
        let turn = st.active.as_mut()?;
        let turn_id = turn.id.clone();
        if (!turn.admitted || turn.draining) && !replay {
            let size = bytes(event);
            if turn.queue.len() >= MAX_BUFFERED_EVENTS
                || turn.queue_bytes + size > MAX_BUFFERED_BYTES
            {
                self.broken(st, "OpenCode 2 admission event buffer exceeded its limit");
                return None;
            }
            turn.queue_bytes += size;
            turn.queue.push_back(event.clone());
            return None;
        }
        match kind {
            "permission.asked" => {
                self.open_permission(st, true, data(event));
                return None;
            }
            "form.created" => {
                let form = data(event).get("form").cloned().unwrap_or(Value::Null);
                return self.open_form_locked(st, true, &form);
            }
            "permission.replied" | "form.replied" | "form.cancelled" => {
                self.close_request(st, event);
                return None;
            }
            _ => {}
        }
        if !own {
            if let Some(child) = session {
                self.route_turn_child(st, event, child);
            }
            return None;
        }
        let inbox_id = field(event, "inboxID").unwrap_or_default().to_owned();
        if kind == "session.inbox.enqueued"
            && turn.goal_start
            && turn.goal_input.is_none()
            && data(event)["item"]["payload"]["metadata"]["source"] == "goal"
        {
            turn.goal_input = Some(inbox_id.clone());
        }
        if kind == "session.inbox.enqueued"
            && data(event)["item"]["type"] == "user"
            && inbox_id != turn.prompt_id
            && turn.steer(&inbox_id).is_none()
            && !turn.settled.contains(&inbox_id)
        {
            self.broken(st, "OpenCode 2 started unowned work outside a GOAT turn");
            return None;
        }
        if kind == "session.inbox.delivered" || kind == "session.inbox.cancelled" {
            self.route_inbox(st, event, &turn_id, &inbox_id);
            return None;
        }
        if kind == "session.execution.started" {
            let id = event_id(event);
            if turn.taking_wake && !turn.prior_wake_events.contains(&id) {
                if turn.wake_started {
                    turn.taking_wake = false;
                } else {
                    turn.wake_started = true;
                }
            }
            if st.recovering && matches!(turn.held, Some(TurnOutcome::Failed { .. })) {
                self.broken(st, "OpenCode 2 execution failed during stream recovery");
                return None;
            }
            turn.running = true;
            turn.awaiting_start = false;
            turn.held = None;
            turn.projection.begin_run();
            if let Some(settlement) = turn.settlement.take() {
                settlement.abort();
            }
            return None;
        }
        if is_terminal(kind) {
            self.route_terminal(st, event, &turn_id);
            return None;
        }
        if matches!(
            kind,
            "session.step.failed" | "session.retry" | "session.execution.retrying"
        ) || (kind == "session.status"
            && (data(event)
                .get("status")
                .and_then(|s| s.get("type"))
                .and_then(Value::as_str)
                == Some("retry")
                || field(event, "type") == Some("retry")))
        {
            self.record_v2_usage_limit_retry(turn, event, &turn_id);
        }
        if kind.starts_with("session.tool.") && self.route_tool(st, event, &turn_id) {
            return None;
        }
        let conflicted = st
            .active
            .as_mut()
            .is_some_and(|turn| turn.projection.handle(event).is_err());
        if conflicted {
            self.broken(
                st,
                "OpenCode 2 event content conflicted with recovered history",
            );
        }
        None
    }

    /// `session.ts:563-587`: a child event of the running turn.
    fn route_turn_child(self: &Arc<Self>, st: &mut State, event: &Value, child: &str) {
        let kind = kind(event);
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        let turn_id = turn.id.clone();
        if kind == "session.text.delta" || kind == "session.text.ended" {
            let matches: Vec<String> = turn
                .tools
                .iter()
                .filter(|(_, tool)| {
                    tool.name == "subagent" && tool.child_id.as_deref() == Some(child)
                })
                .map(|(id, _)| id.clone())
                .collect();
            if let [only] = matches.as_slice()
                && let Some(tool) = turn.tool_mut(only)
            {
                let texts = tool.texts.get_or_insert_with(Texts::default);
                let (key, value) = child_text(event, Some(texts));
                if js_len(&value) > MAX_CHILD_TEXT
                    || (texts.len() >= MAX_CHILD_TEXTS && !texts.has(&key))
                {
                    self.broken(st, "OpenCode 2 child output exceeded its limit");
                    return;
                }
                texts.set(key, value);
            }
        }
        // A terminal event without a session names no child, so it never completes a subagent still
        // waiting for its id.
        if is_terminal(kind) {
            let status = terminal_status(kind);
            let entries: Vec<(String, Tool)> = st
                .active
                .as_ref()
                .map(|turn| {
                    turn.tools
                        .iter()
                        .filter(|(_, tool)| {
                            tool.name == "subagent" && tool.child_id.as_deref() == Some(child)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            for (id, tool) in entries {
                if tool.background {
                    self.end_background_call(st, &turn_id, &id, child, tool, status);
                    continue;
                }
                st.early_ends.insert(id.clone(), status);
                if !tool.ambiguous {
                    self.sink.subagent_update(
                        Some(&turn_id),
                        &id,
                        status.item_status(),
                        tool.description().as_deref(),
                        None,
                    );
                }
            }
        }
    }

    /// The child of background call `id` ended in the turn that made the call.
    fn end_background_call(
        self: &Arc<Self>,
        st: &mut State,
        turn_id: &str,
        id: &str,
        child: &str,
        tool: Tool,
        status: ChildStatus,
    ) {
        let ambiguous = tool.ambiguous;
        set_detached(
            st,
            id.to_owned(),
            detach(child, turn_id, id, tool, ambiguous),
        );
        if status == ChildStatus::Failed && !ambiguous {
            self.finish_detached(st, id, status, None);
        } else {
            let waiting = if status == ChildStatus::Failed {
                ChildStatus::Interrupted
            } else {
                status
            };
            self.wait_for_report(st, id, waiting);
        }
        if let Some(turn) = st.active.as_mut() {
            turn.remove_tool(id);
            turn.completed_tools.insert(id.to_owned());
        }
    }

    /// `session.ts:591-609`: an inbox delivery or cancellation in the running turn.
    fn route_inbox(self: &Arc<Self>, st: &mut State, event: &Value, turn_id: &str, inbox_id: &str) {
        let delivered = kind(event) == "session.inbox.delivered";
        if let Some(turn) = st.active.as_mut()
            && delivered
            && (inbox_id == turn.prompt_id || turn.goal_input.as_deref() == Some(inbox_id))
        {
            turn.taking_wake = false;
        }
        if let Some(external) = st.external_prompts.remove(inbox_id)
            && delivered
        {
            let now = self.now();
            let body = Map::from_iter([
                ("createdBy".to_owned(), json!("user")),
                ("creationSource".to_owned(), json!("provider")),
                ("messageId".to_owned(), json!(inbox_id)),
                ("inputIntent".to_owned(), json!("turn_start")),
                ("text".to_owned(), json!(external)),
                ("attachments".to_owned(), json!([])),
            ]);
            let message = item(
                &base(inbox_id, inbox_id, turn_id, &now),
                "user_message",
                body,
            );
            self.sink.item_completed(
                turn_id,
                message,
                Some((turn_id.to_owned(), inbox_id.to_owned())),
            );
        }
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        let held_idle = turn.held.is_some() && !turn.running;
        let Some(steer) = turn.steer_mut(inbox_id) else {
            return;
        };
        if steer.outcome.is_some() {
            return;
        }
        steer.outcome = Some(if delivered {
            SteerOutcome::Completed
        } else {
            SteerOutcome::Cancelled
        });
        if delivered && held_idle {
            turn.awaiting_start = true;
        }
        self.emit_steer(turn, inbox_id);
        if !delivered {
            self.settle_if_ready(st, turn_id);
        }
    }

    /// An error item for a failed background execution a turn took over.
    fn prior_wake_failure(&self, turn_id: &str, event: &Value) {
        let native = event_id(event);
        let id = format!("{turn_id}:prior-wake:{native}");
        let now = self.now();
        let failure = error_item(
            &base(&id, &native, turn_id, &now),
            "OpenCode background execution failed",
            "provider_error",
        );
        self.sink
            .item_completed(turn_id, failure, Some((turn_id.to_owned(), id.clone())));
    }

    /// Classify an OpenCode 2 error/retry object without exposing raw provider text.
    fn classify_v2_error(error: &Value) -> (Option<FailureCategory>, String) {
        let nested_data = error.get("data").unwrap_or(&Value::Null);
        let text = [
            error.get("message"),
            error.get("response").and_then(|r| r.get("body")),
            nested_data.get("message"),
            nested_data.get("responseBody"),
        ]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n");
        let status = error
            .get("status")
            .or_else(|| error.get("statusCode"))
            .or_else(|| nested_data.get("statusCode"))
            .or_else(|| nested_data.get("status"))
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok());
        let name = error
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| nested_data.get("name").and_then(Value::as_str));
        let kind = error
            .get("type")
            .or_else(|| error.get("code"))
            .or_else(|| error.get("errorType"))
            .or_else(|| nested_data.get("type"))
            .or_else(|| nested_data.get("code"))
            .and_then(Value::as_str)
            .filter(|value| *value != "retry");
        let signal = FailureSignal {
            status,
            name,
            kind,
            text: (!text.is_empty()).then_some(text.as_str()),
        };
        let schema =
            error_names_schema_failure(error).then_some(FailureCategory::SchemaEnforcement);
        (schema.or_else(|| failure_category(&signal)), text)
    }

    /// Track usage-limit retries on an active OpenCode 2 turn and carry any explicit reset time.
    fn record_v2_usage_limit_retry(
        &self,
        turn: &mut super::state::Turn,
        event: &Value,
        turn_id: &str,
    ) {
        let payload = data(event)
            .get("error")
            .filter(|v| v.is_object())
            .or_else(|| data(event).get("status").filter(|v| v.is_object()))
            .unwrap_or_else(|| data(event));
        // OpenCode decides after a failed step whether it retries at all.
        if kind(event) != "session.step.failed" {
            billing_retry::report(self.sink.as_ref(), turn_id, payload, data(event));
        }
        let (category, text) = Self::classify_v2_error(payload);
        if category == Some(FailureCategory::UsageLimit) {
            let parsed_reset =
                extract_reset_at_from_value(payload).or_else(|| extract_reset_at_from_text(&text));
            if let Some(reset_at) = parsed_reset {
                turn.usage_limit_reset_at = Some(reset_at);
            }
            let (message, _, _) = safe_failure("OpenCode", FailureCategory::UsageLimit);
            self.sink.usage_limited(
                Some(turn_id),
                &message,
                turn.usage_limit_reset_at.as_deref(),
            );
            if let Some(signal) =
                account_signal(category, payload, turn.usage_limit_reset_at.as_deref())
            {
                self.sink.account_signal(signal);
            }
        }
    }

    /// `session.ts:616-643`: the root execution ended.
    fn route_terminal(self: &Arc<Self>, st: &mut State, event: &Value, turn_id: &str) {
        let kind = kind(event);
        let failed = kind == "session.execution.failed";
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        if turn.prior_wake_terminals.remove(&event_id(event)) {
            if failed {
                self.prior_wake_failure(turn_id, event);
            }
            return;
        }
        if turn.taking_wake {
            turn.taking_wake = false;
            turn.running = false;
            if failed {
                self.prior_wake_failure(turn_id, event);
            }
            return;
        }
        turn.running = false;
        let mut outcome = if failed {
            TurnOutcome::Failed {
                reason: "OpenCode 2 turn failed".into(),
            }
        } else if kind == "session.execution.interrupted" || turn.interrupted {
            TurnOutcome::Interrupted
        } else {
            TurnOutcome::Done
        };
        if failed {
            // OpenCode's error text is classified only, never shown (failures.ts; v1 v2/adapter.ts:1814-1824).
            let error = data(event).get("error").cloned().unwrap_or(Value::Null);
            let (category, text) = Self::classify_v2_error(&error);
            let schema = turn.projection.step_named_schema_failure();
            if let Some(category) =
                category.or(schema.then_some(FailureCategory::SchemaEnforcement))
            {
                let (mut message, class, auth) = safe_failure("OpenCode", category);
                if category == FailureCategory::SchemaEnforcement {
                    message = (turn.projection).schema_message(!turn.completed_tools.is_empty());
                }
                if auth {
                    self.sink.auth_required(Some(turn_id), None, &message, None);
                }
                let reset_at = if category == FailureCategory::UsageLimit {
                    extract_reset_at_from_value(&error)
                        .or_else(|| extract_reset_at_from_text(&text))
                        .or_else(|| turn.usage_limit_reset_at.clone())
                } else {
                    None
                };
                if let Some(signal) = account_signal(Some(category), &error, reset_at.as_deref()) {
                    self.sink.account_signal(signal);
                }
                let native = event_id(event);
                let id = format!("{turn_id}:failure:{native}");
                let now = self.now();
                let failure = error_item_with_reset_at(
                    &base(&id, &native, turn_id, &now),
                    &message,
                    class,
                    reset_at.as_deref(),
                );
                self.sink
                    .item_completed(turn_id, failure, Some((turn_id.to_owned(), id.clone())));
                outcome = TurnOutcome::Failed { reason: message };
            }
        }
        if matches!(outcome, TurnOutcome::Failed { .. }) {
            self.finish(st, turn_id, outcome);
            return;
        }
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        if !turn.steers.is_empty() || turn.awaiting_start {
            turn.held = Some(outcome);
            self.schedule_settlement(st, turn_id);
            return;
        }
        self.finish(st, turn_id, outcome);
    }

    /// `session.ts:644-667`: tool lifecycle events. False when the event is not a tool event this
    /// route handles (the projection then sees it).
    fn route_tool(self: &Arc<Self>, st: &mut State, event: &Value, turn_id: &str) -> bool {
        let kind = kind(event);
        let tool_id = field(event, "id").unwrap_or_default().to_owned();
        let now = self.now();
        let Some(turn) = st.active.as_mut() else {
            return true;
        };
        match kind {
            "session.tool.input.started" => {
                if turn.completed_tools.contains(&tool_id) {
                    return true;
                }
                let name = field(event, "name").unwrap_or_default().to_owned();
                if name == "question" {
                    // Question tools surface via `form.created`; mark the tool id handled so
                    // later `session.tool.called`/`success`/`failed` frames are ignored cleanly
                    // instead of tripping the missing-start session error.
                    turn.completed_tools.insert(tool_id);
                } else {
                    let message_id = js_text(data(event).get("assistantMessageID"));
                    let subagent = name == "subagent";
                    turn.set_tool(
                        tool_id.clone(),
                        Tool {
                            name,
                            message_id,
                            input: json!({}),
                            child_id: None,
                            background: false,
                            ambiguous: false,
                            started_at: now,
                            texts: None,
                            early_report: None,
                        },
                    );
                    if subagent {
                        self.sink.subagent_update(
                            Some(turn_id),
                            &tool_id,
                            TurnItemStatus::Running,
                            None,
                            None,
                        );
                    }
                }
                true
            }
            "session.tool.called" => {
                if !turn.completed_tools.contains(&tool_id)
                    && let Some(tool) = turn.tool_mut(&tool_id)
                {
                    tool.input = data(event).get("input").cloned().unwrap_or(Value::Null);
                    let context = self.tool_context(turn_id, &tool_id, tool, now);
                    self.show_running(&context, None);
                }
                true
            }
            "session.tool.progress" => {
                if turn.completed_tools.contains(&tool_id) {
                    return true;
                }
                let metadata = data(event).get("metadata");
                let child = metadata
                    .and_then(|m| m.get("sessionID"))
                    .and_then(Value::as_str);
                let Some(tool) = turn.tool_mut(&tool_id) else {
                    return true;
                };
                let subagent = tool.name == "subagent";
                if let Some(child) = child {
                    tool.child_id = Some(child.to_owned());
                }
                if subagent {
                    let context = self.tool_context(turn_id, &tool_id, tool, now);
                    self.show_running(&context, metadata);
                }
                if let Some(child) = child {
                    st.add_child(child);
                    if subagent {
                        st.subagent_sessions.insert(tool_id, child.to_owned());
                    }
                }
                true
            }
            "session.tool.success" | "session.tool.failed" => {
                self.complete_tool(st, event, turn_id, &tool_id, now);
                true
            }
            _ => false,
        }
    }

    fn tool_context(&self, turn_id: &str, tool_id: &str, tool: &Tool, now: String) -> ToolContext {
        ToolContext {
            turn_id: turn_id.to_owned(),
            session_id: self.engine_ref.clone(),
            assistant_message_id: tool.message_id.clone(),
            tool_id: tool_id.to_owned(),
            name: tool.name.clone(),
            input: tool.input.clone(),
            now,
            started_at: Some(tool.started_at.clone()),
            title: None,
            todo_plan_id: Some(format!("{}:todo", self.engine_ref)),
            subagent: (tool.name == "subagent").then(|| SubagentIds {
                id: tool_id.to_owned(),
                instance_id: self.cfg.instance_id.as_str().to_owned(),
                child_thread_id: None,
            }),
        }
    }

    /// Show a called tool as a live row until its result comes.
    fn show_running(&self, context: &ToolContext, progress: Option<&Value>) {
        if let Some(row) = project_tool_start(context, progress) {
            self.sink.item_started(&context.turn_id, row);
        }
    }

    fn complete_tool(
        self: &Arc<Self>,
        st: &mut State,
        event: &Value,
        turn_id: &str,
        tool_id: &str,
        now: String,
    ) {
        let success = kind(event) == "session.tool.success";
        let metadata = data(event).get("metadata");
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        if turn.completed_tools.contains(tool_id) {
            return;
        }
        let Some(tool) = turn.tool_mut(tool_id) else {
            self.broken(st, "OpenCode 2 tool event has no matching start");
            return;
        };
        let child = metadata
            .and_then(|m| m.get("sessionID"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| tool.child_id.clone());
        if let Some(child) = &child {
            tool.child_id = Some(child.clone());
        }
        if tool.name == "subagent"
            && success
            && metadata
                .and_then(|m| m.get("status"))
                .and_then(Value::as_str)
                == Some("running")
        {
            tool.background = true;
        }
        let tool = tool.clone();
        if let Some(child) = &child {
            st.add_child(child);
            if tool.name == "subagent" {
                st.subagent_sessions
                    .insert(tool_id.to_owned(), child.clone());
            }
        }
        let context = self.tool_context(turn_id, tool_id, &tool, now);
        let Some(projected) = project_tool_completion(event, &context) else {
            self.broken(st, "OpenCode 2 tool result could not be projected");
            return;
        };
        for value in projected {
            match value {
                Projected::Item(value) => self.sink.item_completed(turn_id, value, None),
                Projected::SubagentRunning { subagent_id, title } => {
                    self.sink.subagent_update(
                        Some(turn_id),
                        &subagent_id,
                        TurnItemStatus::Running,
                        title.as_deref(),
                        None,
                    );
                }
            }
        }
        let early_end = st.early_ends.remove(tool_id);
        if tool.background {
            if let (Some(status), Some(child)) = (early_end, &child) {
                self.end_background_call(st, turn_id, tool_id, child, tool, status);
            }
            return;
        }
        if tool.name == "subagent" {
            let status = if success {
                TurnItemStatus::Completed
            } else if data(event)
                .get("error")
                .and_then(|e| e.get("type"))
                .and_then(Value::as_str)
                == Some("aborted")
            {
                TurnItemStatus::Interrupted
            } else {
                TurnItemStatus::Failed
            };
            self.sink.subagent_update(
                Some(turn_id),
                tool_id,
                status,
                tool.description().as_deref(),
                None,
            );
        }
        if let Some(turn) = st.active.as_mut() {
            turn.completed_tools.insert(tool_id.to_owned());
            turn.remove_tool(tool_id);
        }
    }
}
