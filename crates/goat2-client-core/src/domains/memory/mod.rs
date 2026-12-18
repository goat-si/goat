//! Memory v2 search, edit, deletion, and undo-queue controller (`M1-G2`).
//!
//! Disjoint lane ownership: `M1-G2` owns `crates/goat2-client-core/src/domains/memory/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi.rs`.

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Scope of a Memory v2 query or mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    Workspace,
    Personal,
    All,
}

/// Typed error surface for `M1-G2` memory domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MemoryDomainError {
    #[error("memory entry `{entry_id}` was not found")]
    NotFound { entry_id: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}
