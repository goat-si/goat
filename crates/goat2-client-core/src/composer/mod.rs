//! Composer drafts, staged attachment manifest & path rebasing, `@mention`/`/slash`/`$skill`
//! trigger extraction, model/effort/mode state, and safe send validation (`M1-E`).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-core/src/composer/**` and
//! `crates/goat2-client-ffi/src/composer_outbox_ffi.rs`.

mod attachments;
mod draft;
mod triggers;

#[cfg(test)]
mod tests;

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Logical key identifying a persisted composer draft (existing thread, bot, or new-task draft).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerDraftKey {
    pub environment_id: String,
    pub scope_id: String,
}

impl ComposerDraftKey {
    pub fn new(environment_id: impl Into<String>, scope_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            scope_id: scope_id.into(),
        }
    }
}

/// Owned composer draft payload persisted in the Rust store.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerDraft {
    pub text: String,
    pub attachment_paths: Vec<String>,
    pub updated_at_ms: u64,
}

/// Typed error surface for `M1-E` composer draft operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ComposerError {
    #[error("invalid composer draft `{field}`: {reason}")]
    InvalidDraft { field: String, reason: String },
    #[error("staged attachment path rejected: {reason}")]
    InvalidAttachmentPath { reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}

pub use attachments::{
    COMPOSER_ATTACHMENT_DIRECTORY, ComposerAttachmentManifest, MAX_ATTACHMENT_BYTES,
    MAX_ATTACHMENTS_PER_DRAFT, MAX_TOTAL_ATTACHMENTS_BYTES, rebase_ios_container_attachment_path,
    validate_attachment_manifest, validate_attachment_path,
};
pub use draft::{
    ComposerChange, ComposerChangeBatch, ComposerDraftState, ComposerInteractionMode,
    ComposerModelSelection, ComposerStore, MAX_DRAFT_TEXT_BYTES, MAX_DRAFTS_STORED,
    ReasoningEffort, ValidatedSendPayload,
};
pub use triggers::{
    ComposerTriggerKind, ComposerTriggerMatch, MentionPrefix, TokenReplacement, extract_trigger,
    is_cursor_in_markdown_code_context, replace_trigger_token,
};
