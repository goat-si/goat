//! Defers missed image attachments past slash commands and provider wake-up turns until an
//! ordinary user prompt consumes them.

use goat2_contracts::{ChatAttachment, ChatAttachmentType};
use goat2_engine_api::{EngineInput, EngineInputKind};

/// Pending missed image attachments waiting for an ordinary user prompt.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DeferredPromptContext {
    missed_images: Vec<ChatAttachment>,
}

/// Deferred image attachments temporarily taken for an ordinary user prompt; restored on
/// pre-write decline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakenDeferredContext {
    missed_images: Vec<ChatAttachment>,
}

impl DeferredPromptContext {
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
        self.missed_images.is_empty()
    }

    pub fn pending_missed_images(&self) -> &[ChatAttachment] {
        &self.missed_images
    }

    /// Extract and stage image attachments from a slash-command or wake-up turn so they are not
    /// dropped and instead ride on the next ordinary user prompt.
    pub fn defer_images_from_inputs(&mut self, inputs: &mut [EngineInput]) {
        for input in inputs {
            let mut kept = Vec::with_capacity(input.attachments.len());
            for att in input.attachments.drain(..) {
                if att.kind == ChatAttachmentType::Image {
                    self.stage_missed_images([att]);
                } else {
                    kept.push(att);
                }
            }
            input.attachments = kept;
        }
    }

    /// Consume deferred image attachments only when this turn is an ordinary user prompt.
    /// Slash commands (e.g. `/compact`, `/clear`, `/status`, including multi-line slash commands)
    /// and provider wake-up turns leave the staged images untouched for the next ordinary prompt.
    pub fn take_for_turn(
        &mut self,
        inputs: &[EngineInput],
        is_provider_wake: bool,
    ) -> Option<TakenDeferredContext> {
        if self.is_empty() || !is_ordinary_user_prompt(inputs, is_provider_wake) {
            return None;
        }
        Some(TakenDeferredContext {
            missed_images: std::mem::take(&mut self.missed_images),
        })
    }
}

impl TakenDeferredContext {
    /// Apply the consumed missed image attachments onto a copy of `inputs`.
    pub fn apply_to_inputs(&self, inputs: &[EngineInput]) -> Vec<EngineInput> {
        let mut out = inputs.to_vec();
        if self.missed_images.is_empty() || out.is_empty() {
            return out;
        }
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
        out
    }

    /// Restore unconsumed context if the turn was declined before reaching the engine.
    pub fn restore_into(self, target: &mut DeferredPromptContext) {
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

/// Known non-prompt control slash commands that cannot consume image attachments or prompt
/// context (unlike custom prompt/skill commands such as `/fix-ui` or `/review`).
const DEFERRED_CONTROL_SLASH_COMMANDS: &[&str] = &[
    "compact",
    "clear",
    "status",
    "help",
    "model",
    "memory",
    "cost",
    "context",
    "usage",
    "doctor",
    "config",
    "permissions",
    "mcp",
];

/// True when `inputs` represent a known control slash command (`/compact`, `/clear`, `/status`,
/// including multi-line forms) rather than an ordinary prompt, custom skill command (`/fix-ui`),
/// or leading filesystem path.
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
    let Some(first_non_empty) = inputs
        .iter()
        .map(|input| input.text.trim())
        .find(|text| !text.is_empty())
    else {
        return false;
    };
    let first_line = first_non_empty.lines().next().unwrap_or("");
    let Some(rest) = first_line.strip_prefix('/') else {
        return false;
    };
    let command = rest.split_whitespace().next().unwrap_or("");
    DEFERRED_CONTROL_SLASH_COMMANDS
        .iter()
        .any(|known| command.eq_ignore_ascii_case(known))
}

/// True when a turn may consume pending missed image attachments: never on provider wake-up turns,
/// never on slash commands, and never on empty inputs.
pub fn is_ordinary_user_prompt(inputs: &[EngineInput], is_provider_wake: bool) -> bool {
    if is_provider_wake || inputs.is_empty() {
        return false;
    }
    !is_slash_command_inputs(inputs)
}
