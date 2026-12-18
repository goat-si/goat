//! Read-only Git status and diff hunk domain controller (`M1-G1`).
//!
//! Disjoint lane ownership: `M1-G1` owns `crates/goat2-client-core/src/domains/diff_read/**` and
//! `crates/goat2-client-ffi/src/domains_mvp_ffi.rs`.

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Scope selector for reading repository diffs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffScope {
    WorkingTree,
    Staged,
    BranchBase,
}

/// Typed error surface for `M1-G1` diff-read operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DiffReadError {
    #[error("diff target `{path}` was not found")]
    FileNotFound { path: String },
    #[error("diff payload exceeded budget ({bytes} bytes, max {max_bytes})")]
    DiffTooLarge { bytes: u64, max_bytes: u64 },
    #[error(transparent)]
    Domain(#[from] DomainError),
}
