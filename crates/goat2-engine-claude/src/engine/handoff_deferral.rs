//! Defers pending inline context handoffs and missed image attachments past slash commands and
//! provider wake-up turns until an ordinary user prompt consumes them.

use goat2_contracts::{ChatAttachment, ChatAttachmentType};
use goat2_engine_api::{EngineInput, EngineInputKind};

/// Pending inline handoff text and missed image attachments waiting for an ordinary user prompt.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DeferredPromptContext {
    inline_handoff: Option<String>,
    missed_images: Vec<ChatAttachment>,
}

/// Deferred context temporarily taken for an ordinary user prompt; restored on pre-write failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakenDeferredContext {
    inline_handoff: Option<String>,
    missed_images: Vec<ChatAttachment>,
}

impl DeferredPromptContext {
    /// Stage an inline context handoff payload to be prepended to the next ordinary user prompt.
    pub fn stage_inline_handoff(&mut self, handoff: String) {
        if !handoff.trim().is_empty() {
            self.inline_handoff = Some(handoff);
        }
    }

    /// Stage missed image attachments to be re-attached on the next ordinary user prompt
    /// (deduplicated by attachment id; non-image attachments are ignored).
    pub fn stage_missed_images(&mut self, images: impl IntoIterator<Item = ChatAttachment>) {
        for attachment in images {
            if attachment.kind != ChatAttachmentType::Image {
                continue;
            }
            if !self
                .missed_images
                .iter()
                .any(|existing| existing.id == attachment.id)
            {
                self.missed_images.push(attachment);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.inline_handoff.is_none() && self.missed_images.is_empty()
    }

    pub fn pending_inline_handoff(&self) -> Option<&str> {
        self.inline_handoff.as_deref()
    }

    pub fn pending_missed_images(&self) -> &[ChatAttachment] {
        &self.missed_images
    }

    /// Consume deferred handoff/image context only when this turn is an ordinary user prompt.
    /// Slash commands (e.g. `/compact`, `/clear`, `/status`) and provider wake-up turns leave the
    /// staged context untouched for the next ordinary prompt.
    pub fn take_for_turn(
        &mut self,
        inputs: &[EngineInput],
        is_provider_wake: bool,
    ) -> Option<TakenDeferredContext> {
        if self.is_empty() || !is_ordinary_user_prompt(inputs, is_provider_wake) {
            return None;
        }
        Some(TakenDeferredContext {
            inline_handoff: self.inline_handoff.take(),
            missed_images: std::mem::take(&mut self.missed_images),
        })
    }
}

impl TakenDeferredContext {
    /// Apply the consumed inline handoff and missed image attachments onto a copy of `inputs`.
    pub fn apply_to_inputs(&self, inputs: &[EngineInput]) -> Vec<EngineInput> {
        let mut out = inputs.to_vec();
        let Some(first) = out.first_mut() else {
            return out;
        };
        if let Some(handoff) = self.inline_handoff.as_deref()
            && !handoff.trim().is_empty()
        {
            first.prepend_context(&format!("{handoff}\n\nUser message:\n"));
        }
        if !self.missed_images.is_empty() {
            let existing_ids: std::collections::HashSet<&str> = out
                .iter()
                .flat_map(|input| input.attachments.iter().map(|a| a.id.as_str()))
                .collect();
            let to_append: Vec<ChatAttachment> = self
                .missed_images
                .iter()
                .filter(|img| !existing_ids.contains(img.id.as_str()))
                .cloned()
                .collect();
            if let Some(first) = out.first_mut() {
                first.attachments.extend(to_append);
            }
        }
        out
    }

    /// Restore unconsumed context if the turn failed or was declined before reaching the engine.
    pub fn restore_into(self, target: &mut DeferredPromptContext) {
        if let Some(handoff) = self.inline_handoff
            && target.inline_handoff.is_none()
        {
            target.inline_handoff = Some(handoff);
        }
        if !self.missed_images.is_empty() {
            let mut merged = self.missed_images;
            for newer in target.missed_images.drain(..) {
                if !merged.iter().any(|img| img.id == newer.id) {
                    merged.push(newer);
                }
            }
            target.missed_images = merged;
        }
    }
}

/// True when `inputs` represent a slash command (`/compact`, `/clear`, `/status`, ...) rather than
/// an ordinary prompt or a leading filesystem path (`/Users/me/file.rs`).
pub fn is_slash_command_inputs(inputs: &[EngineInput]) -> bool {
    if inputs.is_empty() {
        return false;
    }
    if inputs
        .iter()
        .any(|input| matches!(input.kind, EngineInputKind::Compact { .. }))
    {
        return true;
    }
    if inputs.iter().any(|input| !input.attachments.is_empty()) {
        return false;
    }
    let joined = inputs
        .iter()
        .map(|input| input.text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if joined.is_empty() || joined.contains('\n') {
        return false;
    }
    crate::catalog::is_slash_command(&joined)
}

/// True when a turn may consume pending inline handoffs and missed image attachments: never on
/// provider wake-up turns, never on slash commands, and never on empty inputs.
pub fn is_ordinary_user_prompt(inputs: &[EngineInput], is_provider_wake: bool) -> bool {
    if is_provider_wake || inputs.is_empty() {
        return false;
    }
    !is_slash_command_inputs(inputs)
}
