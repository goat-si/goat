//! The messages of a reply: their text and images, in the order the agent sent them.

use std::collections::HashSet;

use goat2_contracts::{AssistantMessagePhase, TurnItemBody, TurnItemStatus};
use goat2_engine_api::EngineEvent;
use serde_json::{Value, json};

use super::TurnProjector;
use crate::items::reply_parts::{REPLY_IMAGE_TOOL, ReplyPart, reply_parts};
use crate::items::segments::chunk_message_id;

impl TurnProjector {
    /// Apply an `agent_message_chunk` or `agent_message`.
    pub(super) fn reply_message(&mut self, update: &Value, out: &mut Vec<EngineEvent>) {
        let message_id = chunk_message_id(update);
        let mut held_reply_ends = false;
        for part in reply_parts(update.get("content"), Some(&self.redaction)) {
            let text = match part {
                // Before the end of a held reply: the host may hold a finished reply for its files, and
                // takes work after it as a sign that it was not the answer.
                ReplyPart::Images(images) => {
                    self.show_reply_images(images, out);
                    continue;
                }
                ReplyPart::Text(text) => {
                    if std::mem::take(&mut held_reply_ends) {
                        self.close_assistant(out);
                    }
                    text
                }
                ReplyPart::Link(link) => {
                    let in_code = (self.assistant.as_ref())
                        .is_some_and(|segment| segment.scan.in_code_fence());
                    if std::mem::take(&mut held_reply_ends) || in_code {
                        self.close_assistant(out);
                    }
                    self.close_reply_above_image(&link, message_id.as_deref(), out);
                    let follows_text =
                        (self.assistant.as_ref()).is_some_and(|segment| segment.ordinal.is_some());
                    let gap = if follows_text { "\n\n" } else { "" };
                    format!("{gap}{link}\n\n")
                }
            };
            self.close_reasoning(out);
            self.close_reply_above_image(&text, message_id.as_deref(), out);
            let (item_id, delta, release) =
                self.append_segment(false, &text, message_id.clone(), out);
            if let Some(delta) = delta {
                out.push(EngineEvent::TextDelta {
                    turn_id: self.turn_id.clone(),
                    item_id,
                    text: delta,
                });
            }
            held_reply_ends = release;
        }
        if held_reply_ends {
            self.close_assistant(out);
        }
    }

    /// The tools that only hold the turn open: a reply is finished while they run.
    pub(crate) fn set_turn_timers(&mut self, timers: &HashSet<String>) {
        if self.turn_timers != *timers {
            self.turn_timers.clone_from(timers);
        }
    }

    /// Before `text` joins the reply: end a reply an image came after, so that the text goes below the
    /// image. A finished one is part of the answer and folding keeps it, unless work came in between. A
    /// reply that a tool or the echo guard holds takes this text first: it may end in the middle of a word.
    fn close_reply_above_image(
        &mut self,
        text: &str,
        message_id: Option<&str>,
        out: &mut Vec<EngineEvent>,
    ) {
        let Some(segment) = self.assistant.as_ref().filter(|segment| {
            segment.image_follows && segment.held.is_none() && !self.text_withheld
        }) else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        let same_message = segment.message_id.as_deref() == message_id;
        let answers = !segment.work_intervened && self.open_reply_finished(&self.turn_timers);
        // The same message goes on, so what a prompt boundary left open still ends with its step.
        let boundary_pending = self.boundary_pending && same_message;
        self.close_assistant_with_phase(answers.then_some(AssistantMessagePhase::FinalAnswer), out);
        self.boundary_pending = boundary_pending;
    }

    /// Images the agent sent in its reply, as a finished row: the host stores images only from a tool's
    /// output. The reply above them stays open until more text comes, so that a reply that ends with an
    /// image is still the turn's answer.
    fn show_reply_images(&mut self, images: Vec<Value>, out: &mut Vec<EngineEvent>) {
        self.close_reasoning(out);
        self.assistant_text_seq += 1;
        if let Some(segment) = self.assistant.as_mut() {
            segment.image_follows = segment.ordinal.is_some();
        }
        let id = self.new_item_id("image");
        let item = self.item(
            id,
            None,
            TurnItemStatus::Completed,
            Some("Image".into()),
            None,
            image_row(images),
        );
        out.push(self.completed(item));
    }
}

/// The row that shows images of a message.
pub(crate) fn image_row(images: Vec<Value>) -> TurnItemBody {
    TurnItemBody::DynamicTool {
        tool_name: Some(REPLY_IMAGE_TOOL.into()),
        input: json!({}),
        output: Some(Value::Array(images)),
        output_omitted: None,
        tool_summary: None,
        output_meta: None,
    }
}
