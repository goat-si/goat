//! OpenCode 2 assistant and reasoning text projection.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use goat2_contracts::ContentStreamKind;
use serde_json::Value;

use crate::{
    common::items::{ItemBase, assistant_message, reasoning},
    seam::Sink,
};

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

pub(super) struct Projection {
    sink: Arc<dyn Sink>,
    turn_id: String,
    texts: Vec<(String, TextState)>,
    indexes: HashMap<String, usize>,
    seen: HashSet<String>,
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
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
