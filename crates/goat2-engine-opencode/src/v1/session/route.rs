//! Routing OpenCode 1.x bus events.
//!
//! Port of `route` (`apps/engine-helper/src/engines/opencode/session.ts:395-574`). The child policy
//! write is awaited before the event is routed further, as the TS did; everything else runs under
//! the session lock, and what the TS started with `void` (an admission status read, a role or
//! usage lookup) is spawned after its synchronous part ran here.

use std::sync::Arc;

use goat2_contracts::TurnItemStatus;
use goat2_engine_api::TurnOutcome;
use serde_json::{Value, json};

use super::{
    Inner,
    state::{
        Background, Detached, EarlyDelta, OrderedUsage, Pending, Shared, State, is_task_tool,
        json_bytes, kind, props, task_child, text, truthy,
    },
    turns::Signal,
};
use crate::{
    common::{
        billing_retry,
        failures::{
            FailureCategory, FailureSignal, account_signal, extract_reset_at_from_text,
            extract_reset_at_from_value, failure_category, safe_failure,
        },
        items::error_item_with_reset_at,
        step_end::error_names_schema_failure,
    },
    v1::{
        permissions::{child_permission_rules, parse_rules, permission_rules, rules_json},
        turn_usage::context_usage,
    },
};

const MAX_QUEUED_EVENTS: usize = 2048;
const MAX_HELD_EVENTS: usize = 512;
const MAX_EARLY_DELTAS: usize = 2048;
const MAX_BUFFER_BYTES: usize = 4 * 1024 * 1024;
pub(super) const CONTEXT_LIMIT: &str = "OpenCode context limit reached";

fn is_reply(kind: &str) -> bool {
    matches!(
        kind,
        "permission.replied" | "question.replied" | "question.rejected"
    )
}

fn status_type(properties: &Value) -> Option<&str> {
    properties
        .get("status")
        .and_then(|status| text(status, "type"))
}

/// The terminal outcome of a native idle (`session.ts:533,544`).
pub(super) fn idle_outcome(overflow: bool) -> TurnOutcome {
    if overflow {
        TurnOutcome::Failed {
            reason: CONTEXT_LIMIT.into(),
        }
    } else {
        TurnOutcome::Done
    }
}

impl Inner {
    /// `session.ts:395` `route`: one bus event; `replay` for queued events of an admitted turn.
    pub(super) async fn route(self: &Arc<Self>, event: Value, replay: bool) {
        let event_kind = kind(&event).to_owned();
        let properties = props(&event);
        let info = properties.get("info").unwrap_or(&Value::Null);
        if event_kind == "session.deleted" && text(info, "id") == Some(self.engine_ref.as_str()) {
            self.broken("OpenCode native session was deleted");
            return;
        }
        if matches!(event_kind.as_str(), "session.created" | "session.updated")
            && let Some(parent) = text(info, "parentID").filter(|parent| !parent.is_empty())
            && let Some(id) = text(info, "id")
        {
            let policy = {
                let mut st = self.lock();
                if parent == self.engine_ref || st.s.child_sessions.contains(parent) {
                    st.s.child_sessions.insert(id.to_owned());
                    st.s.child_policies
                        .insert(id.to_owned())
                        .then(|| st.s.config.runtime_mode.clone())
                } else {
                    None
                }
            };
            if let Some(mode) = policy {
                let metadata = info.get("metadata").and_then(Value::as_object);
                let applied = match parse_rules(info.get("permission")) {
                    Ok(native) => {
                        let permission = child_permission_rules(
                            &mode,
                            &native,
                            &[],
                            self.subagents_denied,
                            metadata,
                        );
                        let mut recorded = metadata.cloned().unwrap_or_default();
                        recorded.insert(
                            "goatPermissionBase".into(),
                            rules_json(&permission_rules(&mode)),
                        );
                        recorded.insert("goatSubagentDeny".into(), json!(self.subagents_denied));
                        self.api
                            .update(id, rules_json(&permission), Value::Object(recorded))
                            .await
                            .is_ok()
                    }
                    Err(()) => false,
                };
                if !applied {
                    self.broken("OpenCode could not apply the child session policy");
                    return;
                }
            }
        }
        let mut guard = self.lock();
        let st = &mut *guard;
        if st.active.is_none() {
            self.route_without_turn(st, &event_kind, event);
        } else {
            self.route_turn(st, &event_kind, event, replay);
        }
    }

    /// `session.ts:407-437`: no active turn. A prompt GOAT did not send starts held background
    /// work, offered once the root goes busy; requests open as session requests; a detached child's
    /// end settles it on the turn that spawned it.
    fn route_without_turn(self: &Arc<Self>, st: &mut State, event_kind: &str, event: Value) {
        let engine_ref = self.engine_ref.as_str();
        let properties = props(&event);
        let info = properties.get("info").unwrap_or(&Value::Null);
        if event_kind == "message.updated"
            && text(properties, "sessionID") == Some(engine_ref)
            && text(info, "role") == Some("user")
            && let Some(id) = text(info, "id")
            && !st.s.owned_messages.contains(id)
        {
            if st.s.background.is_none() {
                st.s.owned_messages.insert(id.to_owned());
                let serial = st.s.next();
                st.s.background = Some(Background {
                    serial,
                    key: format!("{engine_ref}:background:{id}"),
                    prompt_id: id.to_owned(),
                    prompt_ids: Default::default(),
                    offered: false,
                    withdrawn: false,
                    events: Vec::new(),
                    bytes: 0,
                    settled: false,
                });
            }
            if let Some(background) = st.s.background.as_mut() {
                background.prompt_ids.insert(id.to_owned());
                background.settled = false;
            }
        }
        let session_id: Option<String> = match event_kind {
            "message.part.updated" => properties
                .get("part")
                .and_then(|part| text(part, "sessionID"))
                .map(str::to_owned),
            "session.deleted" => text(info, "id").map(str::to_owned),
            _ => text(properties, "sessionID").map(str::to_owned),
        };
        let sid = session_id.as_deref();
        let held_child = sid.is_some()
            && st.s.background.as_ref().is_some_and(|background| {
                background.events.iter().any(|(entry, _)| {
                    kind(entry) == "message.part.updated"
                        && props(entry)
                            .get("part")
                            .is_some_and(|part| is_task_tool(part) && task_child(part) == sid)
                })
            });
        if matches!(event_kind, "permission.asked" | "question.asked")
            && (sid == Some(engine_ref)
                || sid.is_some_and(|sid| st.s.child_sessions.contains(sid) || held_child))
        {
            let request = if event_kind == "permission.asked" {
                Pending::Permission {
                    value: properties.clone(),
                    is_screen: false,
                    non_cacheable: false,
                }
            } else {
                Pending::Question {
                    value: properties.clone(),
                }
            };
            self.open_session_request(&mut st.s, request);
            return;
        }
        if is_reply(event_kind)
            && let Some(key) = text(properties, "requestID")
            && st.s.requests.remove(key).is_some()
        {
            st.s.session_requests.remove(key);
            self.sink.request_closed(key);
            return;
        }
        let takes_event = st.s.background.as_ref().is_some_and(|background| {
            sid == Some(engine_ref)
                || held_child
                || (background.offered && sid.is_some_and(|sid| st.s.child_sessions.contains(sid)))
        });
        if takes_event {
            let root = sid == Some(engine_ref);
            let status_owned = status_type(properties).map(str::to_owned);
            let status = status_owned.as_deref();
            let ended = root
                && (event_kind == "session.idle"
                    || (event_kind == "session.error"
                        && properties
                            .get("error")
                            .and_then(|error| text(error, "name"))
                            != Some("ContextOverflowError"))
                    || (event_kind == "session.status" && status == Some("idle")));
            let Some(background) = st.s.background.as_mut() else {
                return;
            };
            if root
                && event_kind == "session.status"
                && status != Some("idle")
                && background.settled
            {
                background.settled = false;
            }
            if ended {
                background.settled = true;
            }
            if ended && !background.offered {
                st.s.background = None;
                return;
            }
            let bytes = json_bytes(&event);
            if background.events.len() >= MAX_HELD_EVENTS
                || background.bytes + bytes > MAX_BUFFER_BYTES
            {
                self.broken_locked(
                    st,
                    "OpenCode buffered background output exceeded the session limit",
                );
                return;
            }
            background.events.push((event, bytes));
            background.bytes += bytes;
            if !background.offered
                && root
                && event_kind == "session.status"
                && status != Some("idle")
            {
                background.offered = true;
                self.sink
                    .continuation_requested(&background.key, "OpenCode background work");
            }
            return;
        }
        if event_kind == "session.deleted" {
            if let Some(id) = text(info, "id") {
                self.settle_session(&mut st.s, id, &TurnItemStatus::Interrupted);
            }
        } else if let Some(sid) = sid
            && (event_kind == "session.idle"
                || (event_kind == "session.status" && status_type(properties) == Some("idle"))
                || event_kind == "session.error")
        {
            let status = if event_kind == "session.error" {
                TurnItemStatus::Failed
            } else {
                TurnItemStatus::Completed
            };
            self.settle_session(&mut st.s, sid, &status);
        }
    }

    /// Session `child` ended: every background task it ran for settles, and a call that still runs
    /// remembers it ([super::state::Task::child_end]).
    fn settle_session(&self, s: &mut Shared, child: &str, status: &TurnItemStatus) {
        for part in s.detached_parts(child) {
            self.settle_child(s, &part, status.clone());
            s.tasks.entry(part).or_default().ended = true;
        }
        for task in s.running_tasks(child) {
            task.child_end.get_or_insert_with(|| status.clone());
        }
    }

    /// `session.ts:439-574`: an event while a turn is active.
    fn route_turn(self: &Arc<Self>, st: &mut State, event_kind: &str, event: Value, replay: bool) {
        let engine_ref = self.engine_ref.as_str();
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        let serial = turn.serial;
        if !replay && (!turn.admitted || turn.draining) {
            let bytes = json_bytes(&event);
            let queue = st.s.queues.entry(serial).or_default();
            if queue.events.len() >= MAX_QUEUED_EVENTS || queue.bytes + bytes > MAX_BUFFER_BYTES {
                self.broken_locked(st, "OpenCode event inbox exceeded capacity");
                return;
            }
            queue.bytes += bytes;
            queue.events.push_back((event, bytes));
            return;
        }
        let properties = props(&event);
        let info = properties.get("info").unwrap_or(&Value::Null);
        if event_kind == "session.deleted" {
            if let Some(id) = text(info, "id") {
                self.settle_session(&mut st.s, id, &TurnItemStatus::Interrupted);
            }
            return;
        }
        if !turn.interrupted
            && matches!(event_kind, "session.idle" | "session.status")
            && text(properties, "sessionID") == Some(engine_ref)
            && let Some(deferred) = turn.deferred.as_mut()
        {
            if event_kind == "session.idle" || status_type(properties) == Some("idle") {
                deferred.settled = true;
            } else if deferred.settled {
                deferred.settled = false;
            }
            return;
        }
        if event_kind == "session.created"
            && let Some(parent) = text(info, "parentID").filter(|parent| !parent.is_empty())
            && (parent == engine_ref || st.s.child_sessions.contains(parent))
        {
            if let Some(id) = text(info, "id") {
                st.s.child_sessions.insert(id.to_owned());
            }
            return;
        }
        if let Some(sid) = text(properties, "sessionID")
            && sid != engine_ref
        {
            if !st.s.child_sessions.contains(sid) {
                return;
            }
            if event_kind == "session.idle"
                || (event_kind == "session.status" && status_type(properties) == Some("idle"))
                || event_kind == "session.error"
            {
                let status = if event_kind == "session.error" {
                    TurnItemStatus::Failed
                } else {
                    TurnItemStatus::Completed
                };
                self.settle_session(&mut st.s, sid, &status);
                return;
            }
            if event_kind == "session.status" {
                // It works again.
                for task in st.s.running_tasks(sid) {
                    task.child_end = None;
                }
                return;
            }
            match event_kind {
                "permission.asked" => self.open_request(
                    turn,
                    &mut st.s,
                    Pending::Permission {
                        value: properties.clone(),
                        is_screen: false,
                        non_cacheable: false,
                    },
                ),
                "question.asked" => self.open_request(
                    turn,
                    &mut st.s,
                    Pending::Question {
                        value: properties.clone(),
                    },
                ),
                kind if is_reply(kind) => self.close_request(&mut st.s, properties),
                _ => {}
            }
            return;
        }
        match event_kind {
            "message.updated" => self.message_updated(st, serial, info),
            "message.part.updated" => {
                if let Some(part) = properties.get("part") {
                    self.part_updated(st, serial, part.clone());
                }
            }
            "message.part.delta" => self.part_delta(st, serial, properties),
            "session.status" if status_type(properties) != Some("idle") => {
                if status_type(properties) == Some("retry") {
                    self.record_status_retry(turn, properties);
                }
                turn.admission.idle = false;
                if turn.usage_lookup.is_some() && !turn.interrupted {
                    turn.usage_lookup = None;
                    turn.usage_lookup_done = false;
                    turn.max_tokens = None;
                    if turn.held_outcome == Some(TurnOutcome::Done) {
                        turn.held_outcome = None;
                    }
                }
                self.admission(st, serial, Signal::Observed);
            }
            "session.status" | "session.idle" => {
                if turn.interrupted {
                    turn.stop_idle = true;
                    if !turn.stop_pending {
                        let last = super::finish::stop_outcome(turn);
                        self.finish(st, serial, last);
                    }
                } else if turn.admission.pending {
                    self.admission(st, serial, Signal::Idle);
                } else {
                    let outcome = idle_outcome(turn.overflow);
                    self.finish(st, serial, outcome);
                }
            }
            "session.compacted" => {
                turn.overflow = false;
                self.emit_compaction(turn);
            }
            "session.error" => self.session_error(st, serial, properties),
            "permission.asked" => self.open_request(
                turn,
                &mut st.s,
                Pending::Permission {
                    value: properties.clone(),
                    is_screen: false,
                    non_cacheable: false,
                },
            ),
            "question.asked" => self.open_request(
                turn,
                &mut st.s,
                Pending::Question {
                    value: properties.clone(),
                },
            ),
            kind if is_reply(kind) => self.close_request(&mut st.s, properties),
            "todo.updated" => {
                turn.todos = properties.get("todos").and_then(Value::as_array).cloned();
            }
            _ => {}
        }
    }

    /// `permission.replied` / `question.replied` / `question.rejected`: the request is answered.
    fn close_request(&self, s: &mut super::state::Shared, properties: &Value) {
        let Some(key) = text(properties, "requestID") else {
            return;
        };
        s.session_requests.remove(key);
        if s.requests.remove(key).is_some() {
            self.sink.request_closed(key);
        }
    }

    /// `session.ts:469-485`: roles, usage ownership, steer reads, streaming and admission.
    fn message_updated(self: &Arc<Self>, st: &mut State, serial: u64, info: &Value) {
        let State { active, s } = st;
        let Some(turn) = active.as_mut() else { return };
        let Some(id) = text(info, "id") else { return };
        let role = text(info, "role").unwrap_or("");
        turn.roles.insert(id.to_owned(), role.to_owned());
        if role == "assistant"
            && let Some(parent) = text(info, "parentID").filter(|parent| !parent.is_empty())
        {
            let owned = turn.prompt_ids.contains(parent);
            turn.usage_owners.insert(id.to_owned(), owned);
            if let Some(pending) = turn.usage_pending.remove(id)
                && owned
            {
                for (part_id, entry) in pending {
                    if turn.usage_part_ids.insert(part_id)
                        && turn
                            .last_usage
                            .as_ref()
                            .is_none_or(|last| entry.order > last.order)
                    {
                        turn.last_usage = Some(entry);
                    }
                }
            }
        }
        if role == "user" {
            s.owned_messages.insert(id.to_owned());
            if let Some(receipt) = turn.steers.get_mut(id) {
                receipt.observed = true;
                if receipt.ready {
                    self.settle_steer(turn, id, true);
                }
            }
        }
        if role == "assistant" {
            let parts: Vec<Value> = turn
                .parts
                .values()
                .filter(|part| {
                    text(part, "messageID") == Some(id)
                        && matches!(text(part, "type"), Some("text" | "reasoning"))
                })
                .cloned()
                .collect();
            for part in &parts {
                self.emit_text(turn, part);
            }
        }
        let observed = role == "user" && id == turn.admission.id;
        let completed = turn.deferred.is_none()
            && role == "assistant"
            && info
                .get("time")
                .and_then(|time| time.get("completed"))
                .is_some();
        if observed {
            self.admission(st, serial, Signal::Observed);
        }
        if completed {
            self.admission(st, serial, Signal::Completed);
            let State { active, s } = st;
            let Some(turn) = active.as_mut().filter(|turn| turn.serial == serial) else {
                return;
            };
            for part in turn.parts.values() {
                if text(part, "messageID") == Some(id) {
                    self.finish_part(turn, &s.detached_children, part);
                }
            }
        }
    }

    /// `session.ts:486-514`: usage steps, text and reasoning parts, task children and tools.
    fn part_updated(self: &Arc<Self>, st: &mut State, serial: u64, part: Value) {
        let State { active, s } = st;
        let Some(turn) = active.as_mut() else { return };
        let id = text(&part, "id").unwrap_or("").to_owned();
        let message = text(&part, "messageID").unwrap_or("").to_owned();
        let part_kind = text(&part, "type").unwrap_or("").to_owned();
        if matches!(part_kind.as_str(), "step-start" | "step-finish") {
            turn.record_step(&id, &message, &part);
        }
        if part_kind == "step-finish" {
            if let Some(usage) = context_usage(&part)
                && !turn.usage_part_ids.contains(&id)
            {
                match turn.usage_owners.get(&message) {
                    Some(true) => {
                        turn.usage_part_ids.insert(id);
                        turn.usage_order += 1;
                        turn.last_usage = Some(OrderedUsage {
                            usage,
                            order: turn.usage_order,
                        });
                    }
                    None => {
                        let pending = turn.usage_pending.entry(message).or_default();
                        let order = match pending.get(&id) {
                            Some(entry) => entry.order,
                            None => {
                                turn.usage_order += 1;
                                turn.usage_order
                            }
                        };
                        pending.insert(id, OrderedUsage { usage, order });
                    }
                    Some(false) => {}
                }
            }
            return;
        }
        if let Some(early) = turn.early_deltas.get(&id)
            && (early.message_id != message || !matches!(part_kind.as_str(), "text" | "reasoning"))
        {
            self.broken_locked(
                st,
                "OpenCode event stream contained an inconsistent message part",
            );
            return;
        }
        if is_task_tool(&part) {
            let time = part.get("state").and_then(|state| state.get("time"));
            let compacted = truthy(time.and_then(|time| time.get("compacted")));
            if compacted || s.tasks.get(&id).is_some_and(|task| task.ended) {
                return;
            }
        }
        turn.parts.insert(id.clone(), part.clone());
        if matches!(part_kind.as_str(), "text" | "reasoning") {
            self.emit_text(turn, &part);
        }
        let mut early_end = None;
        if is_task_tool(&part) {
            let state = part.get("state").unwrap_or(&Value::Null);
            let task = s.tasks.entry(id.clone()).or_default();
            if let Some(child) = task_child(&part).filter(|child| !child.is_empty()) {
                task.child = Some(child.to_owned());
                s.child_sessions.insert(child.to_owned());
            }
            let status = text(state, "status").unwrap_or("");
            let detached = task.child.is_some()
                && status == "completed"
                && state
                    .get("metadata")
                    .and_then(|metadata| metadata.get("background"))
                    == Some(&Value::Bool(true));
            let child_end = task.child_end.take().filter(|_| detached);
            early_end = task.child.clone().zip(child_end);
            if detached {
                s.detached_children.insert(
                    id.clone(),
                    Detached {
                        part: part.clone(),
                        turn_id: turn.id.clone(),
                        instance_id: turn.settings.model_selection.instance_id.to_string(),
                        emitted: turn.emitted.clone(),
                    },
                );
            } else {
                task.ended = matches!(status, "completed" | "error");
            }
            let update = if detached {
                TurnItemStatus::Running
            } else {
                match status {
                    "completed" => TurnItemStatus::Completed,
                    "error" => TurnItemStatus::Failed,
                    _ => TurnItemStatus::Running,
                }
            };
            self.sink
                .subagent_update(Some(&turn.id), &id, update, text(state, "title"), None);
        }
        if part_kind == "tool"
            && text(&part, "tool").is_some_and(|tool| tool.to_lowercase() != "question")
        {
            self.finish_part(turn, &s.detached_children, &part);
            self.start_part(turn, &s.detached_children, &part);
        }
        if let Some((child, status)) = early_end {
            self.settle_session(s, &child, &status);
        }
        let _ = serial;
    }

    /// `session.ts:515-531`: a text delta; before its part arrives it is held as an early delta.
    fn part_delta(self: &Arc<Self>, st: &mut State, serial: u64, properties: &Value) {
        let Some(turn) = st.turn(serial) else { return };
        let part_id = text(properties, "partID").unwrap_or("").to_owned();
        let message = text(properties, "messageID").unwrap_or("");
        let delta = text(properties, "delta").unwrap_or("");
        if text(properties, "field") != Some("text") {
            return;
        }
        let Some(part) = turn.parts.get(&part_id).cloned() else {
            let early = turn.early_deltas.get(&part_id);
            let bytes = delta.len();
            if early.is_some_and(|early| early.message_id != message)
                || (early.is_none() && turn.early_deltas.len() >= MAX_EARLY_DELTAS)
                || turn.early_delta_bytes + bytes > MAX_BUFFER_BYTES
            {
                self.broken_locked(
                    st,
                    "OpenCode early message deltas exceeded the session limit",
                );
                return;
            }
            let joined = format!("{}{delta}", early.map_or("", |early| early.text.as_str()));
            turn.early_delta_bytes += bytes;
            turn.early_deltas.insert(
                part_id,
                EarlyDelta {
                    message_id: message.to_owned(),
                    text: joined,
                },
            );
            return;
        };
        if matches!(text(&part, "type"), Some("text" | "reasoning")) {
            let mut updated = part;
            let joined = format!("{}{delta}", text(&updated, "text").unwrap_or(""));
            if let Some(fields) = updated.as_object_mut() {
                fields.insert("text".into(), Value::String(joined));
            }
            turn.parts.insert(part_id, updated.clone());
            self.emit_text(turn, &updated);
            if delta.is_empty() && text(properties, "delta").is_some() {
                self.empty_reasoning_delta(turn, &updated);
            }
        }
    }

    /// Classify `session.status` retry frames for usage limits and retain any explicit reset time.
    fn record_status_retry(&self, turn: &mut super::state::Turn, properties: &Value) {
        let status = properties.get("status").unwrap_or(&Value::Null);
        billing_retry::report(self.sink.as_ref(), &turn.id, status, status);
        let status_code = status
            .get("statusCode")
            .or_else(|| status.get("status"))
            .and_then(Value::as_u64)
            .and_then(|code| u16::try_from(code).ok());
        let kind = text(status, "code")
            .or_else(|| text(status, "errorType"))
            .or_else(|| status.get("error").and_then(|err| text(err, "type")))
            .or_else(|| status.get("error").and_then(|err| text(err, "code")));
        let name =
            text(status, "name").or_else(|| status.get("error").and_then(|err| text(err, "name")));
        let combined = [
            text(status, "message"),
            status.get("error").and_then(|err| text(err, "message")),
            status
                .get("error")
                .and_then(|err| err.get("data"))
                .and_then(|data| text(data, "message")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
        let category = failure_category(&FailureSignal {
            status: status_code,
            name,
            kind,
            text: (!combined.is_empty()).then_some(combined.as_str()),
        });
        if category == Some(FailureCategory::UsageLimit) {
            let parsed_reset = extract_reset_at_from_value(status)
                .or_else(|| extract_reset_at_from_text(&combined));
            if let Some(reset_at) = parsed_reset {
                turn.usage_limit_reset_at = Some(reset_at);
            }
            let (message, _, _) = safe_failure("OpenCode", FailureCategory::UsageLimit);
            self.sink.usage_limited(
                Some(&turn.id),
                &message,
                turn.usage_limit_reset_at.as_deref(),
            );
            if let Some(signal) =
                account_signal(category, status, turn.usage_limit_reset_at.as_deref())
            {
                self.sink.account_signal(signal);
            }
        }
    }

    /// `session.ts:551-564`: a provider failure ends the turn with a fixed, classified message (the
    /// provider's own text is only classified, never shown); context overflow waits for idle.
    fn session_error(self: &Arc<Self>, st: &mut State, serial: u64, properties: &Value) {
        let Some(turn) = st.turn(serial) else { return };
        let error = properties.get("error").unwrap_or(&Value::Null);
        let name = text(error, "name");
        if name == Some("ContextOverflowError") {
            turn.overflow = true;
            return;
        }
        let data = error.get("data").unwrap_or(&Value::Null);
        let status = data
            .get("statusCode")
            .or_else(|| data.get("status"))
            .or_else(|| error.get("statusCode"))
            .and_then(Value::as_u64)
            .and_then(|code| u16::try_from(code).ok());
        let kind = text(data, "type")
            .or_else(|| text(data, "code"))
            .or_else(|| text(error, "type"))
            .or_else(|| text(error, "code"));
        let combined = [
            text(data, "message"),
            text(data, "responseBody"),
            text(error, "message"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
        if error_names_schema_failure(error) {
            let message = self.schema_failure(turn);
            self.finish(st, serial, TurnOutcome::Failed { reason: message });
            return;
        }
        let category = failure_category(&FailureSignal {
            status,
            name,
            kind,
            text: (!combined.is_empty()).then_some(combined.as_str()),
        });
        let classified = category.map(|category| safe_failure("OpenCode", category));
        let provider_auth = name == Some("ProviderAuthError");
        let auth = provider_auth || classified.as_ref().is_some_and(|(_, _, auth)| *auth);
        if auth {
            self.sink.auth_required(
                Some(&turn.id),
                None,
                "OpenCode provider sign-in required",
                None,
            );
        }
        let message = if provider_auth {
            "OpenCode provider sign-in required".to_owned()
        } else {
            classified.as_ref().map_or_else(
                || "OpenCode turn failed".to_owned(),
                |(message, _, _)| message.clone(),
            )
        };
        let usage = (name == Some("APIError") && status == Some(429))
            || classified
                .as_ref()
                .is_some_and(|(_, class, _)| *class == "usage_limit");
        let reset_at = if usage {
            extract_reset_at_from_value(error)
                .or_else(|| extract_reset_at_from_text(&combined))
                .or_else(|| turn.usage_limit_reset_at.clone())
        } else {
            None
        };
        if let Some(signal) = account_signal(category, error, reset_at.as_deref()) {
            self.sink.account_signal(signal);
        }
        let id = format!("{}:error", turn.id);
        let now = self.sink.now();
        let value = error_item_with_reset_at(
            &self.base(&id, &turn.id, &now),
            &message,
            if usage {
                "usage_limit"
            } else {
                "provider_error"
            },
            reset_at.as_deref(),
        );
        self.completed(&turn.id, &turn.emitted, &id, value);
        self.finish(st, serial, TurnOutcome::Failed { reason: message });
    }
}
