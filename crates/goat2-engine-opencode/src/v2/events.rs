//! OpenCode 2 assistant and reasoning text projection.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use goat2_contracts::{ContentStreamKind, ThreadTokenUsageSnapshot};
use serde_json::{Map, Value, json};

use crate::{
    common::items::{ItemBase, assistant_message, item, reasoning},
    seam::Sink,
};

use super::usage::context_usage;

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Reasoning,
}

struct TextState {
    kind: Kind,
    message: String,
    text: String,
    sent: String,
    complete: bool,
}

struct RecoveredCompaction {
    status: String,
    summary: Option<String>,
}

pub(super) struct Projection {
    sink: Arc<dyn Sink>,
    turn_id: String,
    texts: Vec<(String, TextState)>,
    indexes: HashMap<String, usize>,
    seen: HashSet<String>,
    last_usage: Option<Value>,
    compaction_id: Option<String>,
    compaction_native_id: Option<String>,
    compaction_count: usize,
    finalized_compactions: usize,
    recovered_compactions: HashMap<String, RecoveredCompaction>,
    replaying_compaction: Option<String>,
}

impl Projection {
    /// Port of `apps/engine-helper/src/engines/opencode2/events.ts:19-45`.
    pub(super) fn new(sink: Arc<dyn Sink>, turn_id: String) -> Self {
        Self {
            sink,
            turn_id,
            texts: Vec::new(),
            indexes: HashMap::new(),
            seen: HashSet::new(),
            last_usage: None,
            compaction_id: None,
            compaction_native_id: None,
            compaction_count: 0,
            finalized_compactions: 0,
            recovered_compactions: HashMap::new(),
            replaying_compaction: None,
        }
    }

    fn state(&mut self, message: &str, kind: Kind, ordinal: u64) -> usize {
        let kind_name = match kind {
            Kind::Text => "text",
            Kind::Reasoning => "reasoning",
        };
        let id = format!("{message}:{kind_name}:{ordinal}");
        if let Some(index) = self.indexes.get(&id) {
            return *index;
        }
        let index = self.texts.len();
        self.indexes.insert(id.clone(), index);
        self.texts.push((
            id,
            TextState {
                kind,
                message: message.into(),
                text: String::new(),
                sent: String::new(),
                complete: false,
            },
        ));
        index
    }

    fn emit(&mut self, index: usize, finish: bool) -> Result<(), &'static str> {
        let (id, state) = &mut self.texts[index];
        if state.complete {
            return Ok(());
        }
        let Some(delta) = state.text.strip_prefix(&state.sent) else {
            return Err("OpenCode text changed after streaming");
        };
        if !delta.is_empty() {
            match state.kind {
                Kind::Text => self.sink.text_delta(&self.turn_id, id, delta),
                Kind::Reasoning => self.sink.content_delta(
                    &self.turn_id,
                    id,
                    ContentStreamKind::ReasoningText,
                    delta,
                ),
            }
        }
        state.sent.clone_from(&state.text);
        if finish {
            state.complete = true;
            if !state.text.is_empty() {
                let now = self.sink.now();
                let base = ItemBase {
                    id,
                    turn_id: &self.turn_id,
                    driver: "opencode",
                    native_id: Some(id),
                    strength: None,
                    parent_item_id: None,
                    status: None,
                    title: None,
                    started_at: None,
                    completed_at: None,
                    now: &now,
                };
                let item = match state.kind {
                    Kind::Text => assistant_message(&base, &state.text, Some(&state.message)),
                    Kind::Reasoning => reasoning(&base, &state.text),
                };
                self.sink.item_completed(
                    &self.turn_id,
                    item,
                    Some((self.turn_id.clone(), id.clone())),
                );
            }
        }
        Ok(())
    }

    /// Port of the text-event branch of `apps/engine-helper/src/engines/opencode2/events.ts:79-96`.
    pub(super) fn handle_text(&mut self, event: &Value) -> Result<bool, &'static str> {
        let Some(event_type) = event.get("type").and_then(Value::as_str) else {
            return Ok(false);
        };
        let kind = match event_type {
            "session.text.started" | "session.text.delta" | "session.text.ended" => Kind::Text,
            "session.reasoning.started" | "session.reasoning.delta" | "session.reasoning.ended" => {
                Kind::Reasoning
            }
            _ => return Ok(false),
        };
        let id = event
            .get("id")
            .and_then(Value::as_str)
            .ok_or("OpenCode event is invalid")?;
        if self.seen.contains(id) {
            return Ok(true);
        }
        if self.seen.len() >= 16_384 {
            return Err("OpenCode event limit exceeded");
        }
        self.seen.insert(id.into());
        let data = event.get("data").ok_or("OpenCode event is invalid")?;
        let message = data
            .get("assistantMessageID")
            .and_then(Value::as_str)
            .ok_or("OpenCode event is invalid")?;
        let ordinal = data
            .get("ordinal")
            .and_then(Value::as_u64)
            .ok_or("OpenCode event is invalid")?;
        let index = self.state(message, kind, ordinal);
        let state = &mut self.texts[index].1;
        if state.complete {
            if data
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| text != state.text)
            {
                return Err("OpenCode stream text conflicts with recovered output");
            }
            return Ok(true);
        }
        if let Some(delta) = data.get("delta").and_then(Value::as_str) {
            state.text.push_str(delta);
        } else if let Some(text) = data.get("text").and_then(Value::as_str) {
            state.text = text.into();
        }
        self.emit(index, event_type.ends_with(".ended"))?;
        Ok(true)
    }

    /// Port of `apps/engine-helper/src/engines/opencode2/events.ts:46-54`.
    pub(super) fn recover_text(
        &mut self,
        message: &str,
        reasoning: bool,
        ordinal: u64,
        text: &str,
        completed: bool,
    ) -> Result<(), &'static str> {
        let index = self.state(
            message,
            if reasoning {
                Kind::Reasoning
            } else {
                Kind::Text
            },
            ordinal,
        );
        let state = &mut self.texts[index].1;
        if state.complete {
            if completed && state.text != text {
                return Err("OpenCode recovered text conflicts with completed output");
            }
            return Ok(());
        }
        if text.starts_with(&state.text) {
            state.text = text.into();
        } else if completed {
            return Err("OpenCode recovered text conflicts with streamed output");
        }
        self.emit(index, completed)
    }

    /// Finalize any text left open at the end of the turn.
    pub(super) fn finish_text(&mut self) -> Result<(), &'static str> {
        for index in 0..self.texts.len() {
            self.emit(index, true)?;
        }
        Ok(())
    }

    fn allocate_compaction(&mut self) -> String {
        let id = format!("{}:compaction:{}", self.turn_id, self.compaction_count);
        self.compaction_count += 1;
        id
    }

    /// Port of `apps/engine-helper/src/engines/opencode2/events.ts:55-72`.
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
        let base = ItemBase {
            id: &id,
            turn_id: &self.turn_id,
            driver: "opencode",
            native_id: Some(&id),
            strength: None,
            parent_item_id: None,
            status: Some(status),
            title: Some(title),
            started_at: None,
            completed_at: None,
            now: &now,
        };
        let mut body = Map::from_iter([("driver".into(), json!("opencode"))]);
        if let Some(summary) = summary.filter(|summary| !summary.is_empty()) {
            body.insert("summary".into(), json!(summary));
        }
        self.sink.item_completed(
            &self.turn_id,
            item(&base, "compaction", body),
            Some((self.turn_id.clone(), id)),
        );
    }

    pub(super) fn recover_compaction(
        &mut self,
        native_id: &str,
        ordinal: usize,
        status: &str,
        summary: Option<&str>,
    ) {
        self.recovered_compactions.insert(
            native_id.into(),
            RecoveredCompaction {
                status: status.into(),
                summary: summary.map(str::to_owned),
            },
        );
        if ordinal < self.finalized_compactions {
            return;
        }
        let started_before_gap =
            self.compaction_native_id.as_deref() == Some(native_id) && self.compaction_id.is_some();
        if self.compaction_id.is_none() {
            self.compaction_id = Some(self.allocate_compaction());
        }
        if status != "running" {
            self.finish_compaction(status, summary);
            if started_before_gap {
                self.replaying_compaction = Some(native_id.into());
            }
        }
    }

    /// Port of compaction and usage handling in `apps/engine-helper/src/engines/opencode2/events.ts:74-112`.
    pub(super) fn handle(&mut self, event: &Value) -> Result<bool, &'static str> {
        if self.handle_text(event)? {
            return Ok(true);
        }
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            return Ok(false);
        };
        if ![
            "session.step.ended",
            "session.step.failed",
            "session.compaction.started",
            "session.compaction.ended",
            "session.compaction.failed",
        ]
        .contains(&kind)
        {
            return Ok(false);
        }
        let id = event
            .get("id")
            .and_then(Value::as_str)
            .ok_or("OpenCode event is invalid")?;
        let data = event.get("data").ok_or("OpenCode event is invalid")?;
        if kind == "session.compaction.started" {
            let native_id = data
                .get("inputID")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    id.strip_prefix("evt_")
                        .map_or_else(|| id.to_owned(), |suffix| format!("msg_{suffix}"))
                });
            if self.recovered_compactions.contains_key(&native_id) {
                self.replaying_compaction = Some(native_id);
                return Ok(true);
            }
            self.replaying_compaction = None;
            self.compaction_native_id = Some(native_id);
        }
        if self.seen.contains(id) {
            return Ok(true);
        }
        if self.seen.len() >= 16_384 {
            return Err("OpenCode event limit exceeded");
        }
        self.seen.insert(id.into());
        match kind {
            "session.step.ended" | "session.step.failed" => {
                if let Some(usage) = data.get("tokens").and_then(context_usage) {
                    self.last_usage = Some(usage);
                }
            }
            "session.compaction.started" => self.compaction_id = Some(self.allocate_compaction()),
            "session.compaction.ended" | "session.compaction.failed" => {
                let succeeded = kind == "session.compaction.ended";
                let text = data.get("text").and_then(Value::as_str);
                if let Some(replaying) = self.replaying_compaction.take() {
                    let prior = self.recovered_compactions.get(&replaying);
                    if prior.is_some_and(|prior| prior.status == "running") {
                        self.finish_compaction(
                            if succeeded { "completed" } else { "failed" },
                            if succeeded { text } else { None },
                        );
                    } else if prior.is_none_or(|prior| {
                        if succeeded {
                            prior.status != "completed" || prior.summary.as_deref() != text
                        } else {
                            prior.status != "failed"
                        }
                    }) {
                        return Err("OpenCode recovered compaction conflicts with stream");
                    }
                } else {
                    self.finish_compaction(
                        if succeeded { "completed" } else { "failed" },
                        if succeeded { text } else { None },
                    );
                }
            }
            _ => {}
        }
        Ok(true)
    }

    /// Port of `apps/engine-helper/src/engines/opencode2/events.ts:113-120`.
    pub(super) fn finish(
        &mut self,
        max_tokens: Option<u64>,
        failed: bool,
    ) -> Result<(), &'static str> {
        self.finish_text()?;
        self.finish_compaction(if failed { "failed" } else { "interrupted" }, None);
        if let Some(mut value) = self.last_usage.clone() {
            if let Some(max) = max_tokens.filter(|max| *max > 0 && *max <= 9_007_199_254_740_991) {
                value["maxTokens"] = json!(max);
            }
            let usage: ThreadTokenUsageSnapshot =
                serde_json::from_value(value).map_err(|_| "OpenCode usage is invalid")?;
            self.sink.token_usage(Some(&self.turn_id), usage);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
