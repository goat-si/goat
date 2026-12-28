//! Secret scrubbing and delta holdback for emitted Pi events.

use goat2_contracts::{ContentStreamKind, ItemId, TurnItem, TurnItemBody};
use goat2_engine_api::{EngineEvent, TurnOutcome};
use serde_json::Value;

use super::{PendingDelta, Translator, redact_with_needles, secret_prefix_holdback};

impl Translator {
    fn redact_str(&self, input: &str) -> String {
        redact_with_needles(input, &self.secrets)
    }
    fn redact_string_in_place(&self, value: &mut String) {
        if self.secrets.is_empty() || value.is_empty() {
            return;
        }
        let redacted = self.redact_str(value);
        if redacted != *value {
            *value = redacted;
        }
    }
    fn redact_opt_string(&self, value: &mut Option<String>) {
        if let Some(text) = value.as_mut() {
            self.redact_string_in_place(text);
        }
    }
    fn redact_value(&self, value: &mut Value) {
        if self.secrets.is_empty() {
            return;
        }
        match value {
            Value::String(text) => self.redact_string_in_place(text),
            Value::Array(items) => {
                for item in items {
                    self.redact_value(item);
                }
            }
            Value::Object(map) => {
                for entry in map.values_mut() {
                    self.redact_value(entry);
                }
            }
            _ => {}
        }
    }
    fn redact_turn_item(&self, item: &mut TurnItem) {
        if self.secrets.is_empty() {
            return;
        }
        self.redact_opt_string(&mut item.title);
        match &mut item.body {
            TurnItemBody::UserMessage { text, .. }
            | TurnItemBody::AssistantMessage { text, .. }
            | TurnItemBody::Reasoning { text, .. } => self.redact_string_in_place(text),
            TurnItemBody::ProposedPlan { markdown, .. } => self.redact_string_in_place(markdown),
            TurnItemBody::TodoList {
                steps, explanation, ..
            } => {
                for step in steps {
                    self.redact_string_in_place(&mut step.text);
                }
                self.redact_opt_string(explanation);
            }
            TurnItemBody::UserInputRequest { questions, .. } => {
                for question in questions {
                    self.redact_string_in_place(&mut question.header);
                    self.redact_string_in_place(&mut question.question);
                    for option in &mut question.options {
                        self.redact_string_in_place(&mut option.label);
                        self.redact_string_in_place(&mut option.description);
                    }
                }
            }
            TurnItemBody::ApprovalRequest { prompt, reason, .. } => {
                self.redact_opt_string(prompt);
                self.redact_opt_string(reason);
            }
            TurnItemBody::FileChange {
                file_name,
                diff_str,
                patch,
                ..
            } => {
                self.redact_string_in_place(file_name);
                self.redact_opt_string(diff_str);
                self.redact_opt_string(patch);
            }
            TurnItemBody::CommandExecution { input, output, .. } => {
                self.redact_string_in_place(input);
                self.redact_opt_string(output);
            }
            TurnItemBody::WebSearch { patterns, .. } => {
                if let Some(patterns) = patterns.as_mut() {
                    for pattern in patterns {
                        self.redact_string_in_place(pattern);
                    }
                }
            }
            TurnItemBody::FileSearch { pattern, .. } => self.redact_opt_string(pattern),
            TurnItemBody::DynamicTool {
                input,
                output,
                tool_summary,
                ..
            } => {
                self.redact_value(input);
                if let Some(output) = output.as_mut() {
                    self.redact_value(output);
                }
                self.redact_opt_string(tool_summary);
            }
            TurnItemBody::Compaction { summary, .. } => self.redact_opt_string(summary),
            TurnItemBody::Subagent {
                prompt,
                progress,
                result,
                ..
            } => {
                self.redact_string_in_place(prompt);
                self.redact_opt_string(progress);
                self.redact_opt_string(result);
            }
            TurnItemBody::Error { failure, .. } => {
                self.redact_string_in_place(&mut failure.message);
                self.redact_opt_string(&mut failure.log);
            }
            _ => {}
        }
    }
    fn flush_pending_delta(&mut self, item_id: &ItemId, out: &mut Vec<EngineEvent>) {
        if let Some(pending) = self.pending_deltas.remove(item_id) {
            let text = self.redact_str(&pending.text);
            if !text.is_empty() {
                out.push(match pending.stream_kind {
                    None => EngineEvent::TextDelta {
                        turn_id: pending.turn_id,
                        item_id: item_id.clone(),
                        text,
                    },
                    Some(stream_kind) => EngineEvent::ContentDelta {
                        turn_id: pending.turn_id,
                        item_id: item_id.clone(),
                        stream_kind,
                        text,
                    },
                });
            }
        }
    }
    fn flush_all_pending_deltas(&mut self, out: &mut Vec<EngineEvent>) {
        let keys: Vec<ItemId> = self.pending_deltas.keys().cloned().collect();
        for key in keys {
            self.flush_pending_delta(&key, out);
        }
    }
    fn push_delta_event(
        &mut self,
        turn_id: String,
        item_id: ItemId,
        stream_kind: Option<ContentStreamKind>,
        text: String,
        out: &mut Vec<EngineEvent>,
    ) {
        if crate::event_redaction::is_sign_of_life(stream_kind.as_ref(), &text)
            && let Some(stream_kind) = stream_kind
        {
            out.push(EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            });
            return;
        }
        let entry = self
            .pending_deltas
            .entry(item_id.clone())
            .or_insert_with(|| PendingDelta {
                turn_id: turn_id.clone(),
                stream_kind,
                text: String::new(),
            });
        if entry.stream_kind != stream_kind {
            // Stream kind changed unexpectedly on the same item id; flush previous first.
            let prev = std::mem::replace(
                entry,
                PendingDelta {
                    turn_id: turn_id.clone(),
                    stream_kind,
                    text: String::new(),
                },
            );
            let flushed = redact_with_needles(&prev.text, &self.secrets);
            if !flushed.is_empty() {
                out.push(match prev.stream_kind {
                    None => EngineEvent::TextDelta {
                        turn_id: prev.turn_id,
                        item_id: item_id.clone(),
                        text: flushed,
                    },
                    Some(kind) => EngineEvent::ContentDelta {
                        turn_id: prev.turn_id,
                        item_id: item_id.clone(),
                        stream_kind: kind,
                        text: flushed,
                    },
                });
            }
        }
        let mut combined = String::with_capacity(entry.text.len() + text.len());
        combined.push_str(&entry.text);
        combined.push_str(&text);
        let cleaned = redact_with_needles(&combined, &self.secrets);
        let hold = secret_prefix_holdback(&cleaned, &self.secrets);
        let emit_len = cleaned.len() - hold;
        let emit_text = cleaned[..emit_len].to_owned();
        if let Some(entry) = self.pending_deltas.get_mut(&item_id) {
            entry.turn_id = turn_id.clone();
            entry.text = cleaned[emit_len..].to_owned();
            if entry.text.is_empty() {
                self.pending_deltas.remove(&item_id);
            }
        }
        if !emit_text.is_empty() {
            out.push(match stream_kind {
                None => EngineEvent::TextDelta {
                    turn_id,
                    item_id,
                    text: emit_text,
                },
                Some(kind) => EngineEvent::ContentDelta {
                    turn_id,
                    item_id,
                    stream_kind: kind,
                    text: emit_text,
                },
            });
        }
    }
    pub(super) fn apply_redaction(&mut self, events: Vec<EngineEvent>) -> Vec<EngineEvent> {
        if self.secrets.is_empty() {
            return events;
        }
        let mut out = Vec::with_capacity(events.len());
        for event in events {
            match event {
                EngineEvent::TextDelta {
                    turn_id,
                    item_id,
                    text,
                } => self.push_delta_event(turn_id, item_id, None, text, &mut out),
                EngineEvent::ContentDelta {
                    turn_id,
                    item_id,
                    stream_kind,
                    text,
                } => self.push_delta_event(turn_id, item_id, Some(stream_kind), text, &mut out),
                EngineEvent::ProviderRetry {
                    turn_id,
                    mut failure,
                    retry,
                } => {
                    self.redact_string_in_place(&mut failure.message);
                    out.push(EngineEvent::ProviderRetry {
                        turn_id,
                        failure,
                        retry,
                    });
                }
                EngineEvent::ItemCompleted {
                    turn_id,
                    mut item,
                    locator,
                } => {
                    self.flush_pending_delta(&item.id, &mut out);
                    self.redact_turn_item(&mut item);
                    out.push(EngineEvent::ItemCompleted {
                        turn_id,
                        item,
                        locator,
                    });
                }
                EngineEvent::RequestOpened {
                    turn_id,
                    key,
                    item_id,
                    kind,
                    mut summary,
                    mut item,
                } => {
                    self.redact_string_in_place(&mut summary);
                    if let Some(item) = item.as_deref_mut() {
                        self.redact_turn_item(item);
                    }
                    out.push(EngineEvent::RequestOpened {
                        turn_id,
                        key,
                        item_id,
                        kind,
                        summary,
                        item,
                    });
                }
                EngineEvent::SessionRequestOpened {
                    key,
                    item_id,
                    kind,
                    mut summary,
                    mut item,
                } => {
                    self.redact_string_in_place(&mut summary);
                    if let Some(item) = item.as_deref_mut() {
                        self.redact_turn_item(item);
                    }
                    out.push(EngineEvent::SessionRequestOpened {
                        key,
                        item_id,
                        kind,
                        summary,
                        item,
                    });
                }
                EngineEvent::SubagentUpdate {
                    turn_id,
                    subagent_id,
                    status,
                    mut title,
                    mut progress,
                    detail,
                } => {
                    self.redact_opt_string(&mut title);
                    self.redact_opt_string(&mut progress);
                    out.push(EngineEvent::SubagentUpdate {
                        turn_id,
                        subagent_id,
                        status,
                        title,
                        progress,
                        // Only OmO's work has one, scrubbed where it is read (omo_work.rs).
                        detail,
                    });
                }
                EngineEvent::AuthRequired {
                    key,
                    turn_id,
                    url,
                    mut message,
                } => {
                    self.redact_string_in_place(&mut message);
                    out.push(EngineEvent::AuthRequired {
                        key,
                        turn_id,
                        url,
                        message,
                    });
                }
                EngineEvent::TurnFinished {
                    turn_id,
                    mut outcome,
                } => {
                    self.flush_all_pending_deltas(&mut out);
                    if let TurnOutcome::Failed { reason } = &mut outcome {
                        self.redact_string_in_place(reason);
                    }
                    out.push(EngineEvent::TurnFinished { turn_id, outcome });
                }
                EngineEvent::Exited { mut reason } => {
                    self.flush_all_pending_deltas(&mut out);
                    self.redact_string_in_place(&mut reason);
                    out.push(EngineEvent::Exited { reason });
                }
                other => out.push(other),
            }
        }
        out
    }
}
