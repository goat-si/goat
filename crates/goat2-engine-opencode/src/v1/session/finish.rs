//! Ending a turn: held outcomes, role reconciliation, usage and the terminal emissions.
//!
//! Ports `finish`, `contextLimit`, `settleSteer`, `prepareTerminalSteers`, `releaseSteer`,
//! `stopOutcome`, `hasUnknownRoles`, `reconcileRoles`, `finishPart`, `emitText`, `emitCompaction`,
//! `completed` and `base` of `apps/engine-helper/src/engines/opencode/session.ts:225-372`.

use std::sync::Arc;

use goat2_contracts::{ContentStreamKind, ThreadTokenUsageSnapshot};
use goat2_engine_api::{SteerStatus, TurnOutcome};
use serde_json::{Map, Value, json};

use super::{
    Inner,
    api::READ_TIMEOUT,
    state::{
        Detached, Emitted, Ordered, State, Turn, first_emit, is_emitted, parsed_model, text, truthy,
    },
};
use crate::{
    common::items::{ItemBase, assistant_message, item, reasoning},
    seam::LogLevel,
    v1::project::{DRIVER, project_running_tool, project_tool},
};

pub(super) const ROLE_UNKNOWN: &str = "OpenCode message role could not be determined";

fn failed(outcome: &TurnOutcome) -> bool {
    matches!(outcome, TurnOutcome::Failed { .. })
}

/// `session.ts:317-320` `stopOutcome`.
pub(super) fn stop_outcome(turn: &Turn) -> TurnOutcome {
    if let Some(reason) = &turn.reconciliation_failure {
        return TurnOutcome::Failed {
            reason: reason.clone(),
        };
    }
    match &turn.held_outcome {
        Some(held @ TurnOutcome::Failed { .. }) => held.clone(),
        _ => TurnOutcome::Interrupted,
    }
}

/// `session.ts:321-323` `hasUnknownRoles`: a text or reasoning part whose message role is unknown.
pub(super) fn has_unknown_roles(turn: &Turn) -> bool {
    turn.parts.values().any(|part| {
        matches!(text(part, "type"), Some("text" | "reasoning"))
            && !turn
                .roles
                .contains_key(text(part, "messageID").unwrap_or(""))
    })
}

/// `session.ts:303-305` `prepareTerminalSteers`: drop unaccepted steers, mark the rest ready.
pub(super) fn prepare_terminal_steers(turn: &mut Turn) {
    turn.steers.retain(|receipt| receipt.accepted);
    for key in turn.steers.keys() {
        if let Some(receipt) = turn.steers.get_mut(&key) {
            receipt.ready = true;
        }
    }
}

impl Inner {
    /// `session.ts:225` `base`.
    pub(super) fn base<'a>(&self, id: &'a str, turn_id: &'a str, now: &'a str) -> ItemBase<'a> {
        ItemBase {
            id,
            turn_id,
            driver: DRIVER,
            native_id: Some(id),
            strength: None,
            parent_item_id: None,
            status: None,
            title: None,
            started_at: None,
            completed_at: None,
            now,
        }
    }

    /// `session.ts:226-229` `completed`: each item id once per turn.
    pub(super) fn completed(&self, turn_id: &str, emitted: &Emitted, id: &str, value: Value) {
        if first_emit(emitted, id) {
            self.sink
                .item_completed(turn_id, value, Some((turn_id.to_owned(), id.to_owned())));
        }
    }

    /// `session.ts:230-236` `emitCompaction`: one weak compaction item; usage before it is void.
    pub(super) fn emit_compaction(&self, turn: &mut Turn) {
        let id = format!("{}:compaction", turn.id);
        turn.last_usage = None;
        turn.void_step_ends();
        for pending in turn.usage_pending.values() {
            turn.usage_part_ids.extend(pending.keys().cloned());
        }
        turn.usage_pending.clear();
        let now = self.sink.now();
        let mut base = self.base(&id, &turn.id, &now);
        base.strength = Some("weak");
        base.title = Some("Context compacted");
        let value = item(
            &base,
            "compaction",
            Map::from_iter([
                ("driver".to_owned(), json!(DRIVER)),
                ("summary".to_owned(), json!("Context compacted")),
            ]),
        );
        self.completed(&turn.id, &turn.emitted, &id, value);
    }

    /// `session.ts:363-372` `emitText`: stream the new suffix of an assistant text or reasoning part.
    pub(super) fn emit_text(&self, turn: &mut Turn, part: &Value) {
        let Some(id) = text(part, "id") else { return };
        let kind = text(part, "type");
        if turn.early_deltas.contains_key(id)
            || turn
                .roles
                .get(text(part, "messageID").unwrap_or(""))
                .map(String::as_str)
                != Some("assistant")
            || (kind == Some("text")
                && (truthy(part.get("ignored")) || truthy(part.get("synthetic"))))
        {
            return;
        }
        let body = text(part, "text").unwrap_or("");
        let before = turn.sent_text.get(id).map(String::as_str).unwrap_or("");
        if body.starts_with(before) && body.len() > before.len() {
            let delta = &body[before.len()..];
            if kind == Some("reasoning") {
                self.sink
                    .content_delta(&turn.id, id, ContentStreamKind::ReasoningText, delta);
            } else {
                self.sink.text_delta(&turn.id, id, delta);
            }
            turn.sent_text.insert(id.to_owned(), body.to_owned());
        }
    }

    /// `session.ts:355-362` `finishPart`: complete an assistant text, a reasoning part or a finished
    /// tool (never a question tool or a detached child's task).
    pub(super) fn finish_part(&self, turn: &Turn, detached: &Ordered<Detached>, part: &Value) {
        let Some(id) = text(part, "id") else { return };
        if turn.early_deltas.contains_key(id) {
            return;
        }
        let kind = text(part, "type").unwrap_or("");
        let message = text(part, "messageID").unwrap_or("");
        if matches!(kind, "text" | "reasoning")
            && turn.roles.get(message).map(String::as_str) != Some("assistant")
        {
            return;
        }
        let now = self.sink.now();
        let base = self.base(id, &turn.id, &now);
        let body = text(part, "text").unwrap_or("");
        let value = match kind {
            "text" if !truthy(part.get("ignored")) && !truthy(part.get("synthetic")) => {
                assistant_message(&base, body, Some(message))
            }
            "reasoning" => reasoning(&base, body),
            "tool" => {
                let tool = text(part, "tool").unwrap_or("").to_lowercase();
                let status = part
                    .get("state")
                    .and_then(|state| text(state, "status"))
                    .unwrap_or("");
                if tool == "question"
                    || detached.contains(id)
                    || !matches!(status, "completed" | "error")
                {
                    return;
                }
                project_tool(
                    part,
                    &turn.id,
                    &now,
                    turn.settings.model_selection.instance_id.as_str(),
                )
            }
            _ => return,
        };
        self.completed(&turn.id, &turn.emitted, id, value);
    }

    /// Show a tool that still runs as a live row: a running part, or a background task whose child
    /// works on after its call returned. Never a question (its request shows it) nor an item that
    /// already completed.
    pub(super) fn start_part(&self, turn: &Turn, detached: &Ordered<Detached>, part: &Value) {
        let Some(id) = text(part, "id") else { return };
        let status = part.get("state").and_then(|state| text(state, "status"));
        if (status != Some("running") && !detached.contains(id)) || is_emitted(&turn.emitted, id) {
            return;
        }
        let row = project_running_tool(
            part,
            &turn.id,
            &self.sink.now(),
            turn.settings.model_selection.instance_id.as_str(),
        );
        self.sink.item_started(&turn.id, row);
    }

    /// `session.ts:298-302` `settleSteer`: an accepted, ready steer reports completed or cancelled.
    pub(super) fn settle_steer(&self, turn: &mut Turn, id: &str, observed: bool) {
        if !turn
            .steers
            .get(id)
            .is_some_and(|receipt| receipt.accepted && receipt.ready)
        {
            return;
        }
        let Some(receipt) = turn.steers.remove(id) else {
            return;
        };
        let status = if observed {
            SteerStatus::Completed
        } else {
            SteerStatus::Cancelled {
                reason: "OpenCode turn ended before steering was read".into(),
            }
        };
        self.sink.steer_updated(&turn.id, receipt.input_ids, status);
    }

    /// `session.ts:306-316` `releaseSteer`: a steer's reply arrived; a held outcome may finish now.
    pub(super) fn release_steer(self: &Arc<Self>, st: &mut State, serial: u64, id: &str) {
        let Some(turn) = st.turn(serial) else { return };
        if let Some(receipt) = turn.steers.get_mut(id) {
            receipt.ready = true;
            if receipt.observed {
                self.settle_steer(turn, id, true);
            }
        }
        let Some(outcome) = turn.held_outcome.clone() else {
            return;
        };
        if turn.interrupted {
            if !turn.stop_pending && turn.stop_idle {
                let last = stop_outcome(turn);
                turn.held_outcome = None;
                self.finish(st, serial, last);
            }
            return;
        }
        if !turn.stop_pending && turn.steers.values().all(|receipt| receipt.ready) {
            turn.held_outcome = None;
            self.finish(st, serial, outcome);
        }
    }

    /// `session.ts:237-285` `finish`: end the active turn `serial` with `outcome`, unless a stop, an
    /// unsettled steer, unknown roles or a usage lookup must come first (then the outcome is held
    /// and the turn finishes when they settle).
    pub(super) fn finish(self: &Arc<Self>, st: &mut State, serial: u64, outcome: TurnOutcome) {
        let State { active, s } = st;
        let Some(turn) = active.as_mut().filter(|turn| turn.serial == serial) else {
            return;
        };
        let mut outcome = outcome;
        if turn.interrupted && outcome == TurnOutcome::Done {
            if !turn.stop_idle {
                return;
            }
            outcome = stop_outcome(turn);
        }
        if failed(&outcome) {
            let before = turn.steers.len();
            turn.steers.retain(|receipt| receipt.accepted);
            if turn.steers.len() != before {
                s.uncertain = true;
                turn.abort();
            }
        }
        if turn.stop_pending || turn.steers.values().any(|receipt| !receipt.ready) {
            if !matches!(turn.held_outcome, Some(TurnOutcome::Failed { .. })) || failed(&outcome) {
                turn.held_outcome = Some(outcome);
            }
            return;
        }
        if !failed(&outcome) && (!turn.early_deltas.is_empty() || has_unknown_roles(turn)) {
            if !turn.reconciling {
                turn.reconciling = true;
                tokio::spawn(Arc::clone(self).reconcile_roles(serial, outcome));
            }
            return;
        }
        let usage = turn
            .last_usage
            .as_ref()
            .filter(|last| {
                !turn
                    .usage_pending
                    .values()
                    .any(|pending| pending.values().any(|entry| entry.order > last.order))
            })
            .map(|last| last.usage.clone());
        if usage.is_some() && outcome == TurnOutcome::Done && !turn.usage_lookup_done {
            turn.held_outcome = Some(outcome.clone());
            if turn.usage_lookup.is_none() {
                let lookup = s.next();
                turn.usage_lookup = Some(lookup);
                let model = turn.settings.model_selection.model.clone();
                tokio::spawn(Arc::clone(self).usage_lookup(serial, lookup, model, outcome));
            }
            return;
        }
        for part in turn.parts.values() {
            self.finish_part(turn, &s.detached_children, part);
        }
        let outcome = self.settle_step_end(turn, outcome);
        if let Some(todos) = &turn.todos {
            let id = format!("{}:todo", turn.id);
            let steps: Vec<Value> = todos
                .iter()
                .enumerate()
                .filter_map(|(index, todo)| {
                    let status = text(todo, "status").unwrap_or("");
                    if status == "cancelled" {
                        return None;
                    }
                    let content = text(todo, "content").unwrap_or("").trim();
                    let step_text = if content.is_empty() {
                        format!("Todo {}", index + 1)
                    } else {
                        content.to_owned()
                    };
                    let step_status = match status {
                        "completed" => "completed",
                        "in_progress" => "running",
                        _ => "pending",
                    };
                    Some(json!({"id": format!("{id}:{}", index + 1), "text": step_text, "status": step_status}))
                })
                .collect();
            let now = self.sink.now();
            let value = item(
                &self.base(&id, &turn.id, &now),
                "todo_list",
                Map::from_iter([
                    ("planId".to_owned(), json!(id)),
                    ("steps".to_owned(), Value::Array(steps)),
                ]),
            );
            self.completed(&turn.id, &turn.emitted, &id, value);
        }
        for key in s.requests.keys() {
            if !s.session_requests.contains(&key) {
                s.requests.remove(&key);
                self.sink.request_closed(&key);
            }
        }
        for key in turn.steers.keys() {
            let observed = turn
                .steers
                .get(&key)
                .is_some_and(|receipt| receipt.observed);
            self.settle_steer(turn, &key, observed);
        }
        if let Some(mut usage) = usage {
            if let (Some(max), Some(fields)) = (turn.max_tokens, usage.as_object_mut()) {
                fields.insert("maxTokens".into(), json!(max));
            }
            match serde_json::from_value::<ThreadTokenUsageSnapshot>(usage) {
                Ok(snapshot) => self.sink.token_usage(Some(&turn.id), snapshot),
                Err(_) => self
                    .sink
                    .log(LogLevel::Warn, "OpenCode turn usage did not validate"),
            }
        }
        let turn_id = turn.id.clone();
        *active = None;
        self.sink.turn_finished(&turn_id, outcome);
    }

    /// `session.ts:261-271`: read the model's context limit, then finish with the held outcome
    /// unless the turn moved on.
    async fn usage_lookup(
        self: Arc<Self>,
        serial: u64,
        lookup: u64,
        model: String,
        outcome: TurnOutcome,
    ) {
        let max = self.context_limit(&model).await;
        let mut guard = self.lock();
        let st = &mut *guard;
        let Some(turn) = st.turn(serial) else { return };
        if turn.usage_lookup != Some(lookup) {
            return;
        }
        turn.usage_lookup_done = true;
        if max.is_some() {
            turn.max_tokens = max;
        }
        let last = turn.held_outcome.take().unwrap_or(outcome);
        self.finish(st, serial, last);
    }

    /// `session.ts:286-297` `contextLimit`: the model's input (else context) limit from
    /// `provider.list`, within 10 seconds; nothing on any failure.
    async fn context_limit(&self, model: &str) -> Option<u64> {
        let (provider, model) = parsed_model(model)?;
        let catalog = tokio::time::timeout(READ_TIMEOUT, self.api.providers())
            .await
            .ok()?
            .ok()?;
        let limit = catalog
            .get("all")?
            .as_array()?
            .iter()
            .find(|entry| text(entry, "id") == Some(provider.as_str()))?
            .get("models")?
            .get(&model)?
            .get("limit")?;
        let value = match limit.get("input") {
            Some(input) if !input.is_null() => input,
            _ => limit.get("context")?,
        };
        let number = value.as_u64()?;
        (number > 0 && number <= 9_007_199_254_740_991).then_some(number)
    }

    /// `session.ts:324-354` `reconcileRoles`: read the native history for message roles and the
    /// text of parts that only arrived as early deltas, then finish; a part that stays unresolved
    /// fails the turn visibly.
    async fn reconcile_roles(self: Arc<Self>, serial: u64, outcome: TurnOutcome) {
        let history = tokio::time::timeout(READ_TIMEOUT, self.api.messages(&self.engine_ref)).await;
        let mut guard = self.lock();
        let st = &mut *guard;
        let Some(turn) = st.turn(serial) else { return };
        let resolved = match history {
            Ok(Ok(Value::Array(entries))) => self.apply_history(turn, &entries),
            _ => Err(()),
        };
        turn.reconciling = false;
        match resolved {
            Ok(()) => {
                if turn.interrupted {
                    if !turn.stop_pending && turn.stop_idle {
                        let last = stop_outcome(turn);
                        self.finish(st, serial, last);
                    }
                    return;
                }
                self.finish(st, serial, outcome);
            }
            Err(()) => {
                if turn.interrupted && (turn.stop_pending || !turn.stop_idle) {
                    turn.reconciliation_failure = Some(ROLE_UNKNOWN.into());
                    return;
                }
                self.finish(
                    st,
                    serial,
                    TurnOutcome::Failed {
                        reason: ROLE_UNKNOWN.into(),
                    },
                );
            }
        }
    }

    /// The body of `reconcileRoles`' `try`: roles for this turn's messages, early deltas replaced by
    /// their history parts, text streamed; an inconsistent or unresolved part is an error.
    fn apply_history(&self, turn: &mut Turn, entries: &[Value]) -> Result<(), ()> {
        for entry in entries {
            let info = entry.get("info").ok_or(())?;
            let id = text(info, "id").ok_or(())?;
            let known = turn
                .parts
                .values()
                .any(|part| text(part, "messageID") == Some(id))
                || turn
                    .early_deltas
                    .values()
                    .any(|delta| delta.message_id == id);
            if known {
                turn.roles
                    .insert(id.to_owned(), text(info, "role").unwrap_or("").to_owned());
            }
            for part in entry.get("parts").and_then(Value::as_array).ok_or(())? {
                let part_id = text(part, "id").unwrap_or("");
                let Some(early) = turn.early_deltas.get(part_id) else {
                    continue;
                };
                if text(part, "messageID") != Some(early.message_id.as_str())
                    || text(part, "sessionID") != Some(self.engine_ref.as_str())
                    || !matches!(text(part, "type"), Some("text" | "reasoning"))
                {
                    return Err(());
                }
                turn.early_delta_bytes = turn.early_delta_bytes.saturating_sub(early.text.len());
                turn.early_deltas.remove(part_id);
                turn.parts.insert(part_id.to_owned(), part.clone());
            }
        }
        let parts: Vec<Value> = turn
            .parts
            .values()
            .filter(|part| matches!(text(part, "type"), Some("text" | "reasoning")))
            .cloned()
            .collect();
        for part in &parts {
            self.emit_text(turn, part);
        }
        if !turn.early_deltas.is_empty() || has_unknown_roles(turn) {
            return Err(());
        }
        Ok(())
    }
}
