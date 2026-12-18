//! Pull request list, saved views, diffs, reviews, comments, and merge controller (`M1-G2`).
//!
//! Disjoint lane ownership: `M1-G2` owns `crates/goat2-client-core/src/domains/prs/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi.rs`.

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Pull request review verdict submitted via host forge RPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestReviewEvent {
    Comment,
    Approve,
    RequestChanges,
}

/// Typed error surface for `M1-G2` pull request domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PullRequestDomainError {
    #[error("pull request `{pr_id}` was not found")]
    NotFound { pr_id: String },
    #[error("head SHA mismatch for pull request `{pr_id}`")]
    StaleHeadSha { pr_id: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}
