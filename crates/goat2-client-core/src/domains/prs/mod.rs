//! Pull request list, detail, CI checks rollup, review comments, and watch-state store (`M1-H1`).
//!
//! Pure deterministic projector reusable across Web/WASM, iOS, and Android.

mod gates;
#[cfg(test)]
mod grammar_tests;
mod links;
mod query;
mod rollup;
mod store;
#[cfg(test)]
mod tests;

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use gates::{
    GitActionBlock, GitActionContext, GitActionGates, GitQuickAction, PrActionContext,
    PrActionGates, PrMergeBlock, allowed_merge_methods, allowed_update_methods,
    can_perform_pull_request_action, git_action_gates, pull_request_action_gates,
    pull_request_merge_block, requires_default_branch_confirmation, resolve_merge_method,
};
pub use links::{
    ForgeUrlError, ParsedIssueUrl, ParsedPullRequestUrl, parse_issue_url, parse_pull_request_url,
};
pub use query::{
    ParsedPrQuery, ParsedPrSearchText, PrChecksFilter, PrDraftFilter, PrFilterChange,
    PrListFilters, PrReviewFilter, apply_pull_request_filter_change, parse_pull_request_query,
    parse_pull_request_search_text, pull_request_menu_filters, resolve_pull_request_author,
};
pub use rollup::{PullRequestChecksRollup, compute_check_rollup, rollup_pull_request_checks};
pub use store::PrStore;

/// Overhead bytes charged per queued PR change event during pull-drain batching.
pub const PR_CHANGE_OVERHEAD_BYTES: u64 = 64;

/// Pull request review verdict submitted via host forge RPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestReviewEvent {
    Comment,
    Approve,
    RequestChanges,
}

/// Typed error surface for pull request domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PullRequestDomainError {
    #[error("pull request `{pr_id}` was not found")]
    NotFound { pr_id: String },
    #[error("head SHA mismatch for pull request `{pr_id}`")]
    StaleHeadSha { pr_id: String },
    #[error("stale observation for pull request `{pr_id}` (current {current}, got {got})")]
    StaleObservation {
        pr_id: String,
        current: u64,
        got: u64,
    },
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Lifecycle state of a pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    Open,
    Draft,
    Merged,
    Closed,
}

/// Mergeability / conflict readiness reported by the forge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrMergeableState {
    Mergeable,
    Conflicting,
    Behind,
    Blocked,
    Unknown,
}

/// Execution phase of a CI check run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrCheckStatus {
    Queued,
    InProgress,
    Completed,
}

/// Outcome of a CI check run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrCheckConclusion {
    Success,
    Failure,
    Neutral,
    Cancelled,
    TimedOut,
    Skipped,
    ActionRequired,
    Pending,
}

/// Rolled-up CI readiness summary across all check runs on a PR head commit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrCheckRollupState {
    #[default]
    Empty,
    Passing,
    Pending,
    Failing,
    Cancelled,
}

/// One CI check run attached to a pull request head SHA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrCheckRun {
    pub check_id: String,
    pub name: String,
    pub status: PrCheckStatus,
    pub conclusion: PrCheckConclusion,
    pub details_url: Option<String>,
    pub updated_at_ms: Option<u64>,
}

/// Aggregated CI check rollup counts and overall state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrCheckRollup {
    pub state: PrCheckRollupState,
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
    pub skipped: u32,
    pub neutral: u32,
    pub cancelled: u32,
}

/// A review comment anchored to a pull request (general or inline on a file/line).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrReviewComment {
    pub comment_id: String,
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub resolved: bool,
    pub created_at_ms: u64,
    pub event: Option<PullRequestReviewEvent>,
}

/// List-level summary row for a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrSummary {
    pub pr_id: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: PrState,
    pub mergeable: PrMergeableState,
    pub head_ref: String,
    pub base_ref: String,
    pub head_sha: String,
    pub observed_seq: u64,
    pub watched: bool,
    pub check_rollup: PrCheckRollup,
    pub comment_count: u32,
    pub unresolved_comment_count: u32,
    pub updated_at_ms: u64,
}

/// Full detail projection for a single pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrDetail {
    pub summary: PrSummary,
    pub body: String,
    pub url: Option<String>,
    pub checks: Vec<PrCheckRun>,
    pub review_comments: Vec<PrReviewComment>,
}

/// Input payload used to insert or refresh a pull request in [`PrStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrDetailInput {
    pub pr_id: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub url: Option<String>,
    pub state: PrState,
    pub mergeable: PrMergeableState,
    pub head_ref: String,
    pub base_ref: String,
    pub head_sha: String,
    pub observed_seq: u64,
    /// When `None`, preserves existing watch state (or defaults to `false` on insert).
    pub watched: Option<bool>,
    pub checks: Vec<PrCheckRun>,
    pub review_comments: Vec<PrReviewComment>,
    pub updated_at_ms: u64,
}

/// Filter criteria for projecting the PR list view.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrFilter {
    pub state: Option<PrState>,
    pub repo: Option<String>,
    pub watched_only: bool,
    pub search_query: Option<String>,
}

/// Complete PR store snapshot suitable for initial view hydration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrSnapshot {
    pub revision: u64,
    pub filter: PrFilter,
    pub total_count: u32,
    pub watched_count: u32,
    pub items: Vec<PrSummary>,
}

/// Incremental change emitted by [`PrStore`] for pull-drain subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrChange {
    PrUpserted {
        pr_id: String,
        repo: String,
        state: PrState,
        mergeable: PrMergeableState,
        rollup_state: PrCheckRollupState,
    },
    ChecksUpdated {
        pr_id: String,
        head_sha: String,
        rollup: PrCheckRollup,
    },
    CommentsUpdated {
        pr_id: String,
        comment_count: u32,
        unresolved_count: u32,
    },
    MergeableChanged {
        pr_id: String,
        head_sha: String,
        mergeable: PrMergeableState,
    },
    WatchChanged {
        pr_id: String,
        watched: bool,
    },
    PrRemoved {
        pr_id: String,
    },
    FilterChanged,
}

impl PrChange {
    pub(crate) fn byte_cost(&self) -> u64 {
        let extra = match self {
            Self::PrUpserted { pr_id, repo, .. } => (pr_id.len() + repo.len()) as u64,
            Self::ChecksUpdated {
                pr_id, head_sha, ..
            }
            | Self::MergeableChanged {
                pr_id, head_sha, ..
            } => (pr_id.len() + head_sha.len()) as u64,
            Self::CommentsUpdated { pr_id, .. }
            | Self::WatchChanged { pr_id, .. }
            | Self::PrRemoved { pr_id } => pr_id.len() as u64,
            Self::FilterChanged => 0,
        };
        PR_CHANGE_OVERHEAD_BYTES.saturating_add(extra)
    }
}

/// Byte-budgeted batch returned by [`PrStore::drain_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<PrChange>,
    pub has_more: bool,
}
