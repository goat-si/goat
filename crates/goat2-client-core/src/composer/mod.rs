//! Composer drafts, staged attachment path rebasing, and queued edits (`M1-E`).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-core/src/composer/**` and
//! `crates/goat2-client-ffi/src/composer_outbox_ffi.rs`.

use crate::contracts::CoreContractError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Logical key identifying a persisted composer draft (existing thread, bot, or new-task draft).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerDraftKey {
    pub environment_id: String,
    pub scope_id: String,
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
