//! Mutating Git operations: stage, unstage, commit, branch switch, and confirmation flows (`M1-G2`).
//!
//! Disjoint lane ownership: `M1-G2` owns `crates/goat2-client-core/src/domains/git_write/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi.rs`.

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Mutating Git command category requiring explicit confirmation or repository state checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitWriteAction {
    Stage,
    Unstage,
    Commit,
    CheckoutBranch,
    CreateBranch,
    DiscardChanges,
}

/// Typed error surface for `M1-G2` Git write operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GitWriteDomainError {
    #[error("git write rejected: working tree has unresolved conflicts")]
    MergeConflict,
    #[error("git commit message cannot be empty")]
    EmptyCommitMessage,
    #[error(transparent)]
    Domain(#[from] DomainError),
}
