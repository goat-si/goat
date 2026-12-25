//! Text, reasoning, compaction and context usage of one OpenCode 2 turn.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/events.ts:1-121` (adapted there from v1
//! `v2/adapter.ts:458-480, 1240-1285, 1680-1800` at 916b5ccc1b). The session owns event filtering
//! and lifetime; this projection only turns the turn's own events into deltas and items.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use goat2_contracts::{ContentStreamKind, ThreadTokenUsageSnapshot};
use serde_json::{Map, Value, json};

use crate::common::items::{ItemBase, assistant_message, item, reasoning};
use crate::seam::Sink;

use super::usage::context_usage_with_cost;

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
/// The most distinct events one turn's projection remembers (`events.ts:80`).
const MAX_SEEN: usize = 16384;

/// Streamed text contradicted what was already shown or recovered (the TS `throw`s). The session
/// fails visibly on it ("OpenCode 2 event content conflicted with recovered history").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Conflict(pub &'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextKind {
    Text,
    Reasoning,
}

impl TextKind {
    fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Reasoning => "reasoning",
        }
    }
}

struct TextState {
    kind: TextKind,
    message: String,
    text: String,
    sent: String,
    completed: bool,
}

/// How a turn ended, for its last compaction (`events.ts:116`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FinishOutcome {
    Done,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompactionStatus {
    Running,
    Completed,
    Failed,
}

impl CompactionStatus {
    pub(super) fn parse(value: &str) -> Option<Self> {
        match value {
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

struct Recovered {
    status: CompactionStatus,
    summary: Option<String>,
}

/// One turn's projection (`events.ts:19-121` `OpenCode2Projection`).
pub(super) struct Projection {
    sink: Arc<dyn Sink>,
    turn_id: String,
    /// Insertion order kept so [Projection::finish] completes in the TS Map's order.
    order: Vec<String>,
    texts: HashMap<String, TextState>,
    seen: HashSet<String>,
    last_usage: Option<Value>,
    step: StepEnd,
    compaction_id: Option<String>,
    compaction_native_id: Option<String>,
    compaction_count: u64,
    finalized_compactions: u64,
    recovered_compactions: HashMap<String, Recovered>,
    replaying_compaction: Option<String>,
}

fn data_str<'a>(data: &'a Value, key: &str) -> Option<&'a str> {
    data.get(key).and_then(Value::as_str)
}

/// A JSON value as JavaScript's template literals print it (ids and ordinals in item ids).
pub(super) fn js_text(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => match number.as_f64() {
            Some(float) if float.fract() == 0.0 && float.abs() < 1e21 => format!("{float:.0}"),
            _ => number.to_string(),
        },
        Some(other) => other.to_string(),
    }
}

impl Projection {
    pub(super) fn new(sink: Arc<dyn Sink>, turn_id: impl Into<String>) -> Self {
        Self {
            sink,
            turn_id: turn_id.into(),
            order: Vec::new(),
            texts: HashMap::new(),
            seen: HashSet::new(),
            last_usage: None,
            step: StepEnd::default(),
            compaction_id: None,
            compaction_native_id: None,
            compaction_count: 0,
            finalized_compactions: 0,
            recovered_compactions: HashMap::new(),
            replaying_compaction: None,
        }
    }

    fn state(&mut self, id: &str, kind: TextKind, message: &str) -> &mut TextState {
        if !self.texts.contains_key(id) {
            self.order.push(id.to_owned());
        }
        self.texts
            .entry(id.to_owned())
            .or_insert_with(|| TextState {
                kind,
                message: message.to_owned(),
                text: String::new(),
                sent: String::new(),
                completed: false,
            })
    }

    /// `events.ts:33-41` `emitText`.
    fn emit_text(
        sink: &dyn Sink,
        turn_id: &str,
        id: &str,
        state: &mut TextState,
    ) -> Result<(), Conflict> {
        if state.completed {
            return Ok(());
        }
        let Some(suffix) = state.text.strip_prefix(state.sent.as_str()) else {
            return Err(Conflict("OpenCode text changed after streaming"));
        };
        if !suffix.is_empty() {
            match state.kind {
                TextKind::Text => sink.text_delta(turn_id, id, suffix),
                TextKind::Reasoning => {
                    sink.content_delta(turn_id, id, ContentStreamKind::ReasoningText, suffix)
                }
            }
        }
        state.sent = state.text.clone();
        Ok(())
    }

    /// `events.ts:42-47` `completeText`.
    fn complete_text(
        sink: &dyn Sink,
        turn_id: &str,
        id: &str,
        state: &mut TextState,
    ) -> Result<(), Conflict> {
        if state.completed {
            return Ok(());
        }
        if state.text.is_empty() {
            state.completed = true;
            return Ok(());
        }
        Self::emit_text(sink, turn_id, id, state)?;
        state.completed = true;
        let now = sink.now();
        let base = base(id, turn_id, &now);
        let completed = match state.kind {
            TextKind::Text => assistant_message(&base, &state.text, Some(&state.message)),
            TextKind::Reasoning => reasoning(&base, &state.text),
        };
        sink.item_completed(
            turn_id,
            completed,
            Some((turn_id.to_owned(), id.to_owned())),
        );
        Ok(())
    }

    /// `events.ts:48-56` `recoverText`: history read after a reconnect.
    pub(super) fn recover_text(
        &mut self,
        message: &str,
        kind: TextKind,
        ordinal: u64,
        text: &str,
        completed: bool,
    ) -> Result<(), Conflict> {
        let id = format!("{message}:{}:{ordinal}", kind.name());
        let sink = self.sink.clone();
        let turn_id = self.turn_id.clone();
        let state = self.state(&id, kind, message);
        if state.completed {
            if completed && text != state.text {
                return Err(Conflict(
                    "OpenCode recovered text conflicts with completed output",
                ));
            }
            return Ok(());
        }
        if text.starts_with(state.text.as_str()) {
            state.text = text.to_owned();
        } else if completed {
            return Err(Conflict(
                "OpenCode recovered text conflicts with streamed output",
            ));
        }
        Self::emit_text(sink.as_ref(), &turn_id, &id, state)?;
        if completed {
            Self::complete_text(sink.as_ref(), &turn_id, &id, state)?;
        }
        Ok(())
    }

    /// `events.ts:57-63` `finishCompaction`.
    fn finish_compaction(&mut self, status: &str, summary: Option<&str>) {
        let Some(id) = self.compaction_id.take() else {
            return;
        };
        self.finalized_compactions += 1;
        if status == "completed" {
            self.last_usage = None;
        }
        let title = match status {
            "completed" => "Context compacted",
            "failed" => "Compaction failed",
            _ => "Compaction interrupted",
        };
        let now = self.sink.now();
        let mut base = base(&id, &self.turn_id, &now);
        base.title = Some(title);
        base.status = Some(status);
        let mut body = Map::new();
        body.insert("driver".into(), json!("opencode"));
        if let Some(summary) = summary.filter(|summary| !summary.is_empty()) {
            body.insert("summary".into(), json!(summary));
        }
        let completed = item(&base, "compaction", body);
        self.sink
            .item_completed(&self.turn_id, completed, Some((self.turn_id.clone(), id)));
    }

    /// `events.ts:64-70` `recoverCompaction`.
    pub(super) fn recover_compaction(
        &mut self,
        id: &str,
        ordinal: u64,
        status: CompactionStatus,
        summary: Option<&str>,
    ) {
        self.recovered_compactions.insert(
            id.to_owned(),
            Recovered {
                status,
                summary: summary.map(str::to_owned),
            },
        );
        if ordinal < self.finalized_compactions {
            return;
        }
        let started_before_gap =
            self.compaction_native_id.as_deref() == Some(id) && self.compaction_id.is_some();
        if self.compaction_id.is_none() {
            self.compaction_id = Some(format!(
                "{}:compaction:{}",
                self.turn_id, self.compaction_count
            ));
            self.compaction_count += 1;
        }
        if status != CompactionStatus::Running {
            let name = if status == CompactionStatus::Completed {
                "completed"
            } else {
                "failed"
            };
            self.finish_compaction(name, summary);
            if started_before_gap {
                self.replaying_compaction = Some(id.to_owned());
            }
        }
    }

    /// `events.ts:71-115` `handle`: `Ok(false)` when the event is not this projection's kind.
    pub(super) fn handle(&mut self, event: &Value) -> Result<bool, Conflict> {
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        const HANDLED: [&str; 11] = [
            "session.text.started",
            "session.text.delta",
            "session.text.ended",
            "session.reasoning.started",
            "session.reasoning.delta",
            "session.reasoning.ended",
            "session.step.ended",
            "session.step.failed",
            "session.compaction.started",
            "session.compaction.ended",
            "session.compaction.failed",
        ];
        if !HANDLED.contains(&kind) {
            return Ok(false);
        }
        let event_id = js_text(event.get("id"));
        let empty = Value::Null;
        let data = event.get("data").unwrap_or(&empty);
        if kind == "session.compaction.started" {
            // OpenCode 2.0.28 stores inputID, or its event ID with evt_ replaced by msg_.
            let id = match data_str(data, "inputID") {
                Some(input) => input.to_owned(),
                None => match event_id.strip_prefix("evt_") {
                    Some(rest) => format!("msg_{rest}"),
                    None => event_id.clone(),
                },
            };
            if self.recovered_compactions.contains_key(&id) {
                self.replaying_compaction = Some(id);
                return Ok(true);
            }
            self.replaying_compaction = None;
            self.compaction_native_id = Some(id);
        }
        if self.seen.contains(&event_id) {
            return Ok(true);
        }
        if self.seen.len() >= MAX_SEEN {
            return Err(Conflict("OpenCode event limit exceeded"));
        }
        self.seen.insert(event_id);
        match kind {
            "session.step.ended" | "session.step.failed" => {
                self.step.ended(kind, data);
                if let Some(usage) = data
                    .get("tokens")
                    .and_then(|tokens| context_usage_with_cost(tokens, data.get("cost")))
                {
                    self.last_usage = Some(usage);
                }
                Ok(true)
            }
            "session.compaction.started" => {
                self.compaction_id = Some(format!(
                    "{}:compaction:{}",
                    self.turn_id, self.compaction_count
                ));
                self.compaction_count += 1;
                Ok(true)
            }
            "session.compaction.ended" | "session.compaction.failed" => {
                let ended = kind == "session.compaction.ended";
                let text = data_str(data, "text");
                if let Some(replaying) = self.replaying_compaction.take() {
                    let prior = self.recovered_compactions.get(&replaying);
                    if prior.is_some_and(|prior| prior.status == CompactionStatus::Running) {
                        self.finish_compaction(
                            if ended { "completed" } else { "failed" },
                            if ended { text } else { None },
                        );
                        return Ok(true);
                    }
                    let conflicts = if ended {
                        !prior.is_some_and(|prior| {
                            prior.status == CompactionStatus::Completed
                                && prior.summary.as_deref() == text
                        })
                    } else {
                        !prior.is_some_and(|prior| prior.status == CompactionStatus::Failed)
                    };
                    if conflicts {
                        return Err(Conflict(
                            "OpenCode recovered compaction conflicts with stream",
                        ));
                    }
                    return Ok(true);
                }
                self.finish_compaction(
                    if ended { "completed" } else { "failed" },
                    if ended { text } else { None },
                );
                Ok(true)
            }
            _ => self.handle_text(kind, data),
        }
    }

    fn handle_text(&mut self, kind: &str, data: &Value) -> Result<bool, Conflict> {
        let text_kind = if kind.starts_with("session.text.") {
            TextKind::Text
        } else {
            TextKind::Reasoning
        };
        let message = js_text(data.get("assistantMessageID"));
        let id = format!(
            "{message}:{}:{}",
            text_kind.name(),
            js_text(data.get("ordinal"))
        );
        let sink = self.sink.clone();
        let turn_id = self.turn_id.clone();
        self.step.active(&message);
        let state = self.state(&id, text_kind, &message);
        if state.completed {
            if let Some(text) = data.get("text")
                && text.as_str() != Some(state.text.as_str())
            {
                return Err(Conflict(
                    "OpenCode stream text conflicts with recovered output",
                ));
            }
            return Ok(true);
        }
        let next = if let Some(delta) = data.get("delta") {
            format!("{}{}", state.text, js_text(Some(delta)))
        } else if let Some(text) = data.get("text") {
            js_text(Some(text))
        } else {
            state.text.clone()
        };
        if !next.starts_with(state.sent.as_str()) {
            return Err(Conflict("OpenCode text changed after streaming"));
        }
        state.text = next;
        Self::emit_text(sink.as_ref(), &turn_id, &id, state)?;
        // An empty reasoning delta says nothing, but it shows the model is still thinking.
        if kind == "session.reasoning.delta" && data_str(data, "delta") == Some("") {
            sink.content_delta(&turn_id, &id, ContentStreamKind::ReasoningText, "");
        }
        if kind.ends_with(".ended") {
            Self::complete_text(sink.as_ref(), &turn_id, &id, state)?;
        }
        Ok(true)
    }

    /// `events.ts:116-120` `finish`: complete open text, end an open compaction, report usage.
    pub(super) fn finish(
        &mut self,
        max_tokens: Option<f64>,
        outcome: FinishOutcome,
    ) -> Result<(), Conflict> {
        let sink = self.sink.clone();
        for id in self.order.clone() {
            if let Some(state) = self.texts.get_mut(&id) {
                Self::complete_text(sink.as_ref(), &self.turn_id, &id, state)?;
            }
        }
        self.finish_compaction(
            if outcome == FinishOutcome::Failed {
                "failed"
            } else {
                "interrupted"
            },
            None,
        );
        if let Some(usage) = &self.last_usage {
            let mut usage = usage.clone();
            if let Some(max) = max_tokens
                && max.fract() == 0.0
                && max > 0.0
                && max <= MAX_SAFE_INTEGER as f64
            {
                usage["maxTokens"] = json!(max as u64);
            }
            if let Ok(snapshot) = serde_json::from_value::<ThreadTokenUsageSnapshot>(usage) {
                self.sink.token_usage(Some(&self.turn_id), snapshot);
            }
        }
        Ok(())
    }
}

fn base<'a>(id: &'a str, turn_id: &'a str, now: &'a str) -> ItemBase<'a> {
    ItemBase {
        id,
        turn_id,
        driver: "opencode",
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

mod step_end;
use step_end::StepEnd;

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
