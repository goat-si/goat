//! Plain data records, errors, and change events for the `git_write` domain store.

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
    Stash,
    CreateWorktree,
    SwitchWorktree,
}

impl GitWriteAction {
    /// Whether this action is destructive and requires a single-use confirmation fence.
    pub const fn requires_confirmation(self) -> bool {
        matches!(self, Self::DiscardChanges | Self::Stash)
    }
}

/// Typed error surface for `M1-H2` Git write operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GitWriteDomainError {
    #[error("git write rejected: working tree has unresolved conflicts")]
    MergeConflict,
    #[error("git commit message cannot be empty")]
    EmptyCommitMessage,
    #[error("git commit message exceeds limit ({actual} > {limit})")]
    CommitMessageTooLong { actual: u64, limit: u64 },
    #[error("git commit rejected: no staged files")]
    NoStagedFiles,
    #[error("git selection is empty for action {action:?}")]
    EmptySelection { action: GitWriteAction },
    #[error("destructive git action {action:?} requires explicit confirmation for {target}")]
    ConfirmationRequired {
        action: GitWriteAction,
        target: String,
    },
    #[error("invalid or mismatched confirmation token")]
    InvalidConfirmationToken,
    #[error("confirmation token expired")]
    ConfirmationExpired,
    #[error("invalid git branch name: {reason}")]
    InvalidBranchName { reason: String },
    #[error("branch `{branch}` already exists")]
    BranchAlreadyExists { branch: String },
    #[error("invalid repository path `{path}`: {reason}")]
    InvalidPath { path: String, reason: String },
    #[error("invalid worktree path: {reason}")]
    WorktreePathInvalid { reason: String },
    #[error("snapshot environment `{actual}` does not match store environment `{expected}`")]
    EnvironmentMismatch { expected: String, actual: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Working-tree file status classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitFileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

/// One file tracked in the working tree snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorkingFile {
    pub path: String,
    pub status: GitFileStatus,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub conflicted: bool,
}

/// Summary of an attached git worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeSummary {
    pub path: String,
    pub branch: String,
    pub head_sha: String,
    pub is_current: bool,
}

/// Point-in-time working tree snapshot hydrated from host RPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRepoSnapshot {
    pub environment_id: String,
    pub repo_path: String,
    pub current_branch: String,
    pub has_merge_conflicts: bool,
    pub files: Vec<GitWorkingFile>,
    pub branches: Vec<String>,
    pub worktrees: Vec<GitWorktreeSummary>,
}

/// Draft commit inputs validated before building a `git.commit` RPC request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitDraft {
    pub subject: String,
    pub body: String,
    pub amend: bool,
}

/// Single-use confirmation challenge issued for destructive operations (stash / discard).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitConfirmationChallenge {
    pub token: String,
    pub action: GitWriteAction,
    pub target_summary: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Revisioned change emitted by [`crate::domains::git_write::GitWriteStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GitWriteChange {
    SnapshotHydrated {
        current_branch: String,
        file_count: u64,
        has_merge_conflicts: bool,
    },
    SelectionUpdated {
        stage_count: u64,
        unstage_count: u64,
    },
    CommitDraftUpdated {
        has_subject: bool,
        amend: bool,
    },
    ConfirmationIssued {
        action: GitWriteAction,
        target_summary: String,
        expires_at_ms: u64,
    },
    ConfirmationConsumed {
        action: GitWriteAction,
    },
    RequestBuilt {
        action: GitWriteAction,
        method: String,
    },
}

impl GitWriteChange {
    /// Approximate serialized budget cost in bytes for bounded 64 KiB batch draining.
    pub fn byte_cost(&self) -> u64 {
        const BASE_OVERHEAD: u64 = 64;
        let payload = match self {
            Self::SnapshotHydrated { current_branch, .. } => current_branch.len() as u64,
            Self::SelectionUpdated { .. }
            | Self::CommitDraftUpdated { .. }
            | Self::ConfirmationConsumed { .. } => 16,
            Self::ConfirmationIssued { target_summary, .. } => target_summary.len() as u64,
            Self::RequestBuilt { method, .. } => method.len() as u64,
        };
        BASE_OVERHEAD.saturating_add(payload)
    }
}

/// Bounded batch of drained `git_write` changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWriteChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<GitWriteChange>,
    pub has_more: bool,
}
