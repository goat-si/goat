//! Images in the messages of a subagent: finished rows of the turn that started it. They are no part of the
//! parent's reply, so they neither close it nor count as output of its model step.

use sha2::{Digest as _, Sha256};

use super::*;
use crate::items::image_row;

/// Rows of images one subagent may add to the timeline.
const MAX_IMAGE_ROWS: u32 = 32;
/// What the images of all children no subagent has claimed yet may take together, as sent.
const MAX_PENDING_IMAGE_BYTES: usize = goat2_engine_api::tool_media::MAX_TOTAL_BYTES as usize;

/// The images one subagent sent.
#[derive(Debug, Default)]
pub(super) struct ChildImages {
    /// The images of each message that has no row yet.
    waiting: Vec<Vec<Value>>,
    rows: u32,
    /// The hashes of those shown: a whole message repeats the images of its chunks.
    seen: HashSet<[u8; 32]>,
}

impl ChildImages {
    #[cfg(test)]
    pub(super) fn seen_count(&self) -> usize {
        self.seen.len()
    }

    pub(super) fn add(&mut self, mut images: Vec<Value>) {
        if self.rows >= MAX_IMAGE_ROWS {
            return;
        }
        images.retain(|image| {
            let data = image["data"].as_str().unwrap_or_default();
            self.seen.insert(Sha256::digest(data).into())
        });
        if !images.is_empty() {
            self.rows += 1;
            self.waiting.push(images);
        }
    }
}

impl SubagentTracker {
    /// Write the images the subagent sent since the last call. While its turn runs they come next in it;
    /// later they take the place of the subagent, whose turn has no place left.
    pub(super) fn show_images(
        &mut self,
        index: usize,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let waiting = std::mem::take(&mut self.subagents[index].images.waiting);
        let subagent = &self.subagents[index];
        if subagent.quiet {
            return;
        }
        let first = subagent.images.rows as usize - waiting.len();
        for (offset, images) in waiting.into_iter().enumerate() {
            let ordinal = match turn.as_mut() {
                Some(turn) if turn.turn_id == subagent.owner_turn_id => {
                    turn.projector.take_ordinal()
                }
                _ => subagent.ordinal,
            };
            let mut item = self.item(subagent, true);
            item.parent_item_id = Some(item.id.clone());
            item.id = ItemId::new(format!("{}:image:{}", item.id, first + offset + 1));
            item.ordinal = ordinal;
            item.status = TurnItemStatus::Completed;
            item.title = Some("Image".into());
            item.started_at = None;
            if let Some(native) = &mut item.native_item_ref {
                native.native_id = None;
                native.strength = NativeRefStrength::Weak;
            }
            item.body = image_row(images);
            out.push(EngineEvent::ItemCompleted {
                turn_id: subagent.owner_turn_id.clone(),
                item: Box::new(item),
                locator: None,
            });
        }
    }

    /// Keep a message of a child no subagent has claimed yet. Over the bound its images are left out and
    /// its text is kept.
    pub(super) fn buffer_child_message(&mut self, session: &str, update: &Value) {
        if !self.pending_child.contains_key(session)
            && self.pending_child.len() >= MAX_PENDING_CHILDREN
        {
            return;
        }
        let mut update = update.clone();
        let size = image_bytes(&update);
        if size > 0 {
            let held: usize = self.pending_child.values().flatten().map(image_bytes).sum();
            if held + size > MAX_PENDING_IMAGE_BYTES {
                let Some(Value::Array(blocks)) = update.get_mut("content") else {
                    return;
                };
                blocks.retain(|block| !is_image(block));
                if blocks.is_empty() {
                    return;
                }
            }
        }
        let buffered = self.pending_child.entry(session.to_owned()).or_default();
        if buffered.len() < MAX_PENDING_PER_CHILD {
            buffered.push(update);
        }
    }
}

fn is_image(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("image")
}

fn blocks(update: &Value) -> &[Value] {
    match update.get("content") {
        Some(Value::Array(blocks)) => blocks,
        Some(block) => std::slice::from_ref(block),
        None => &[],
    }
}

/// The message has an image, usable or not.
pub(super) fn has_image(update: &Value) -> bool {
    blocks(update).iter().any(is_image)
}

/// What the images of a message take, as sent.
fn image_bytes(update: &Value) -> usize {
    fn text_bytes(value: &Value) -> usize {
        match value {
            Value::String(text) => text.len(),
            Value::Array(values) => values.iter().map(text_bytes).sum(),
            Value::Object(map) => map.values().map(text_bytes).sum(),
            _ => 0,
        }
    }
    let images = blocks(update).iter().filter(|block| is_image(block));
    images.map(text_bytes).sum()
}
