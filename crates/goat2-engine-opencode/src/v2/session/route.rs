//! Routing one OpenCode 2 bus event (`apps/engine-helper/src/engines/opencode2/session.ts:469-669`
//! `route`). The whole route runs in one locked section; only cancelling an unsupported form
//! awaits, after it, as the TS `return this.openForm(...)` did.

mod children;
mod terminal;
mod tools;

use std::sync::Arc;

use goat2_engine_api::TurnOutcome;
use serde_json::{Map, Value, json};

use super::Inner;
use super::requests::Unsupported;
use super::settle::base;
use super::state::{
    MAX_BUFFERED_BYTES, MAX_BUFFERED_EVENTS, State, SteerOutcome, Wake, bytes, data, event_id,
    event_session, field, is_request_event, is_terminal, kind,
};
use crate::common::items::item;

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

enum RequestRoute {
    NotRequest,
    Handled(Option<Unsupported>),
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

    fn route_request_event(
        self: &Arc<Self>,
        st: &mut State,
        event: &Value,
        in_turn: bool,
    ) -> RequestRoute {
        match kind(event) {
            "permission.asked" => {
                self.open_permission(st, in_turn, data(event));
                RequestRoute::Handled(None)
            }
            "form.created" => {
                let form = data(event).get("form").cloned().unwrap_or(Value::Null);
                RequestRoute::Handled(self.open_form_locked(st, in_turn, &form))
            }
            "permission.replied" | "form.replied" | "form.cancelled" => {
                self.close_request(st, event);
                RequestRoute::Handled(None)
            }
            _ => RequestRoute::NotRequest,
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
        if let RequestRoute::Handled(unsupported) = self.route_request_event(st, event, false) {
            return unsupported;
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
        if let RequestRoute::Handled(unsupported) = self.route_request_event(st, event, true) {
            return unsupported;
        }
        if !own {
            if let Some(child) = session {
                self.route_turn_child(st, event, child);
            }
            return None;
        }
        let turn = st.active.as_mut()?;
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
}
