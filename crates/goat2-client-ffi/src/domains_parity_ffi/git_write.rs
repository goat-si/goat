//! Thin UniFFI handle for `goat2_client_core::domains::git_write::GitWriteStore`.

use std::sync::Arc;

use goat2_client_core::domains::git_write::{
    GitCommitDraft, GitConfirmationChallenge, GitFileStatus, GitRepoSnapshot, GitWorkingFile,
    GitWorktreeSummary, GitWriteAction, GitWriteChange, GitWriteChangeBatch, GitWriteStore,
};

use super::wake::{
    FfiParityDomain, FfiParityRpcRequest, FfiParityStoreError, ParityChangeListener,
    ParityStoreCell,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiGitWriteAction {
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

impl From<FfiGitWriteAction> for GitWriteAction {
    fn from(value: FfiGitWriteAction) -> Self {
        match value {
            FfiGitWriteAction::Stage => Self::Stage,
            FfiGitWriteAction::Unstage => Self::Unstage,
            FfiGitWriteAction::Commit => Self::Commit,
            FfiGitWriteAction::CheckoutBranch => Self::CheckoutBranch,
            FfiGitWriteAction::CreateBranch => Self::CreateBranch,
            FfiGitWriteAction::DiscardChanges => Self::DiscardChanges,
            FfiGitWriteAction::Stash => Self::Stash,
            FfiGitWriteAction::CreateWorktree => Self::CreateWorktree,
            FfiGitWriteAction::SwitchWorktree => Self::SwitchWorktree,
        }
    }
}

impl From<GitWriteAction> for FfiGitWriteAction {
    fn from(value: GitWriteAction) -> Self {
        match value {
            GitWriteAction::Stage => Self::Stage,
            GitWriteAction::Unstage => Self::Unstage,
            GitWriteAction::Commit => Self::Commit,
            GitWriteAction::CheckoutBranch => Self::CheckoutBranch,
            GitWriteAction::CreateBranch => Self::CreateBranch,
            GitWriteAction::DiscardChanges => Self::DiscardChanges,
            GitWriteAction::Stash => Self::Stash,
            GitWriteAction::CreateWorktree => Self::CreateWorktree,
            GitWriteAction::SwitchWorktree => Self::SwitchWorktree,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiGitFileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

impl From<FfiGitFileStatus> for GitFileStatus {
    fn from(v: FfiGitFileStatus) -> Self {
        match v {
            FfiGitFileStatus::Modified => Self::Modified,
            FfiGitFileStatus::Added => Self::Added,
            FfiGitFileStatus::Deleted => Self::Deleted,
            FfiGitFileStatus::Renamed => Self::Renamed,
            FfiGitFileStatus::Untracked => Self::Untracked,
            FfiGitFileStatus::Conflicted => Self::Conflicted,
        }
    }
}

impl From<GitFileStatus> for FfiGitFileStatus {
    fn from(v: GitFileStatus) -> Self {
        match v {
            GitFileStatus::Modified => Self::Modified,
            GitFileStatus::Added => Self::Added,
            GitFileStatus::Deleted => Self::Deleted,
            GitFileStatus::Renamed => Self::Renamed,
            GitFileStatus::Untracked => Self::Untracked,
            GitFileStatus::Conflicted => Self::Conflicted,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitWorkingFile {
    pub path: String,
    pub status: FfiGitFileStatus,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub conflicted: bool,
}

impl From<FfiGitWorkingFile> for GitWorkingFile {
    fn from(v: FfiGitWorkingFile) -> Self {
        Self {
            path: v.path,
            status: v.status.into(),
            staged: v.staged,
            unstaged: v.unstaged,
            untracked: v.untracked,
            conflicted: v.conflicted,
        }
    }
}

impl From<GitWorkingFile> for FfiGitWorkingFile {
    fn from(v: GitWorkingFile) -> Self {
        Self {
            path: v.path,
            status: v.status.into(),
            staged: v.staged,
            unstaged: v.unstaged,
            untracked: v.untracked,
            conflicted: v.conflicted,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitWorktreeSummary {
    pub path: String,
    pub branch: String,
    pub head_sha: String,
    pub is_current: bool,
}

impl From<FfiGitWorktreeSummary> for GitWorktreeSummary {
    fn from(v: FfiGitWorktreeSummary) -> Self {
        Self {
            path: v.path,
            branch: v.branch,
            head_sha: v.head_sha,
            is_current: v.is_current,
        }
    }
}

impl From<GitWorktreeSummary> for FfiGitWorktreeSummary {
    fn from(v: GitWorktreeSummary) -> Self {
        Self {
            path: v.path,
            branch: v.branch,
            head_sha: v.head_sha,
            is_current: v.is_current,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitRepoSnapshot {
    pub environment_id: String,
    pub repo_path: String,
    pub current_branch: String,
    pub has_merge_conflicts: bool,
    pub files: Vec<FfiGitWorkingFile>,
    pub branches: Vec<String>,
    pub worktrees: Vec<FfiGitWorktreeSummary>,
}

impl From<FfiGitRepoSnapshot> for GitRepoSnapshot {
    fn from(v: FfiGitRepoSnapshot) -> Self {
        Self {
            environment_id: v.environment_id,
            repo_path: v.repo_path,
            current_branch: v.current_branch,
            has_merge_conflicts: v.has_merge_conflicts,
            files: v.files.into_iter().map(Into::into).collect(),
            branches: v.branches,
            worktrees: v.worktrees.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitCommitDraft {
    pub subject: String,
    pub body: String,
    pub amend: bool,
}

impl From<GitCommitDraft> for FfiGitCommitDraft {
    fn from(v: GitCommitDraft) -> Self {
        Self {
            subject: v.subject,
            body: v.body,
            amend: v.amend,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitConfirmationChallenge {
    pub token: String,
    pub action: FfiGitWriteAction,
    pub target_summary: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

impl From<GitConfirmationChallenge> for FfiGitConfirmationChallenge {
    fn from(v: GitConfirmationChallenge) -> Self {
        Self {
            token: v.token,
            action: v.action.into(),
            target_summary: v.target_summary,
            issued_at_ms: v.issued_at_ms,
            expires_at_ms: v.expires_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiGitWriteChange {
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
        action: FfiGitWriteAction,
        target_summary: String,
        expires_at_ms: u64,
    },
    ConfirmationConsumed {
        action: FfiGitWriteAction,
    },
    RequestBuilt {
        action: FfiGitWriteAction,
        method: String,
    },
}

impl From<GitWriteChange> for FfiGitWriteChange {
    fn from(v: GitWriteChange) -> Self {
        match v {
            GitWriteChange::SnapshotHydrated {
                current_branch,
                file_count,
                has_merge_conflicts,
            } => Self::SnapshotHydrated {
                current_branch,
                file_count,
                has_merge_conflicts,
            },
            GitWriteChange::SelectionUpdated {
                stage_count,
                unstage_count,
            } => Self::SelectionUpdated {
                stage_count,
                unstage_count,
            },
            GitWriteChange::CommitDraftUpdated { has_subject, amend } => {
                Self::CommitDraftUpdated { has_subject, amend }
            }
            GitWriteChange::ConfirmationIssued {
                action,
                target_summary,
                expires_at_ms,
            } => Self::ConfirmationIssued {
                action: action.into(),
                target_summary,
                expires_at_ms,
            },
            GitWriteChange::ConfirmationConsumed { action } => Self::ConfirmationConsumed {
                action: action.into(),
            },
            GitWriteChange::RequestBuilt { action, method } => Self::RequestBuilt {
                action: action.into(),
                method,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGitWriteChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiGitWriteChange>,
    pub has_more: bool,
}

impl From<GitWriteChangeBatch> for FfiGitWriteChangeBatch {
    fn from(v: GitWriteChangeBatch) -> Self {
        Self {
            from_revision: v.from_revision,
            revision: v.revision,
            changes: v.changes.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
        }
    }
}

/// Thread-safe UniFFI facade over [`GitWriteStore`] with lock-safe wake signaling.
#[derive(uniffi::Object)]
pub struct GitWriteStoreHandle {
    cell: ParityStoreCell<GitWriteStore>,
}

fn meta(store: &GitWriteStore) -> (u64, u64) {
    (store.revision(), store.pending_changes())
}

#[uniffi::export]
impl GitWriteStoreHandle {
    #[uniffi::constructor]
    pub fn new(environment_id: String, repo_path: String) -> Arc<Self> {
        Arc::new(Self {
            cell: ParityStoreCell::new(
                FfiParityDomain::GitWrite,
                GitWriteStore::new(environment_id, repo_path),
            ),
        })
    }

    pub fn apply_snapshot(&self, snapshot: FfiGitRepoSnapshot) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.apply_snapshot(snapshot.into()), meta)?
            .map_err(Into::into)
    }

    pub fn select_for_stage(&self, paths: Vec<String>) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.select_for_stage(&paths), meta)?
            .map_err(Into::into)
    }

    pub fn select_for_unstage(&self, paths: Vec<String>) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.select_for_unstage(&paths), meta)?
            .map_err(Into::into)
    }

    pub fn toggle_stage_selection(&self, path: String) -> Result<bool, FfiParityStoreError> {
        self.cell
            .mutate(|store| store.toggle_stage_selection(&path), meta)?
            .map_err(Into::into)
    }

    pub fn clear_selections(&self) -> Result<(), FfiParityStoreError> {
        self.cell.mutate(GitWriteStore::clear_selections, meta)
    }

    pub fn set_commit_draft(
        &self,
        subject: String,
        body: String,
        amend: bool,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(|store| store.set_commit_draft(subject, body, amend), meta)
    }

    pub fn commit_draft(&self) -> Result<FfiGitCommitDraft, FfiParityStoreError> {
        self.cell.read(|store| store.commit_draft().clone().into())
    }

    pub fn build_stage_request(&self) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .mutate(GitWriteStore::build_stage_request, meta)?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_unstage_request(&self) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .mutate(GitWriteStore::build_unstage_request, meta)?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_commit_request(&self) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .mutate(GitWriteStore::build_commit_request, meta)?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_create_branch_request(
        &self,
        branch: String,
        base_ref: Option<String>,
        checkout: bool,
    ) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.build_create_branch_request(&branch, base_ref.as_deref(), checkout),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_checkout_branch_request(
        &self,
        branch: String,
    ) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .mutate(|store| store.build_checkout_branch_request(&branch), meta)?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_create_worktree_request(
        &self,
        branch: String,
        worktree_path: String,
        base_ref: Option<String>,
    ) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| {
                    store.build_create_worktree_request(
                        &branch,
                        &worktree_path,
                        base_ref.as_deref(),
                    )
                },
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_switch_worktree_request(
        &self,
        worktree_path: String,
    ) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.build_switch_worktree_request(&worktree_path),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn request_confirmation(
        &self,
        action: FfiGitWriteAction,
        targets: Vec<String>,
        now_ms: u64,
    ) -> Result<FfiGitConfirmationChallenge, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.request_confirmation(action.into(), &targets, now_ms),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_discard_request(
        &self,
        paths: Vec<String>,
        confirmation_token: Option<String>,
        now_ms: u64,
    ) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.build_discard_request(&paths, confirmation_token.as_deref(), now_ms),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_stash_request(
        &self,
        message: Option<String>,
        include_untracked: bool,
        confirmation_token: Option<String>,
        now_ms: u64,
    ) -> Result<FfiParityRpcRequest, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| {
                    store.build_stash_request(
                        message.as_deref(),
                        include_untracked,
                        confirmation_token.as_deref(),
                        now_ms,
                    )
                },
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn subscribe(
        &self,
        listener: Arc<dyn ParityChangeListener>,
    ) -> Result<u64, FfiParityStoreError> {
        self.cell.subscribe(listener, meta)
    }

    pub fn unsubscribe(&self, id: u64) -> Result<bool, FfiParityStoreError> {
        self.cell.unsubscribe(id, meta)
    }

    pub fn drain_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiGitWriteChangeBatch, FfiParityStoreError> {
        self.cell.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn listener_failures(&self) -> u64 {
        self.cell.listener_failures()
    }
}

#[cfg(test)]
impl GitWriteStoreHandle {
    pub(crate) fn poison_for_test(&self) {
        self.cell.poison_for_test();
    }
}
