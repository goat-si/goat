//! Pure deterministic reducer & request builder for mutating Git operations.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::json;

use crate::contracts::{DEFAULT_DRAIN_BATCH_BYTES, RpcRequestSpec};
use crate::domains::git_write::confirmation::{ConfirmationFence, ConsumeConfirmationRequest};
use crate::domains::git_write::types::{
    GitCommitDraft, GitConfirmationChallenge, GitFileStatus, GitRepoSnapshot, GitWorkingFile,
    GitWorktreeSummary, GitWriteAction, GitWriteChange, GitWriteChangeBatch, GitWriteDomainError,
};
use crate::domains::git_write::validation::{
    validate_git_branch_name, validate_repo_relative_path, validate_worktree_path,
};

/// Maximum allowed characters in a commit subject line.
pub const MAX_COMMIT_SUBJECT_CHARS: usize = 500;
/// Maximum allowed UTF-8 bytes in a commit body.
pub const MAX_COMMIT_BODY_BYTES: usize = 64 * 1024;
/// Upper bound on queued undrained changes before evicting the oldest.
const MAX_PENDING_CHANGES: usize = 2_048;

/// Deterministic store for staging, commit validation, branch/worktree requests, and confirmation fencing.
#[derive(Debug, Clone)]
pub struct GitWriteStore {
    environment_id: String,
    repo_path: String,
    current_branch: String,
    has_merge_conflicts: bool,
    files: BTreeMap<String, GitWorkingFile>,
    branches: BTreeSet<String>,
    worktrees: Vec<GitWorktreeSummary>,
    selected_stage: BTreeSet<String>,
    selected_unstage: BTreeSet<String>,
    commit_draft: GitCommitDraft,
    fence: ConfirmationFence,
    changes: VecDeque<(u64, GitWriteChange)>,
    revision: u64,
    delivered_revision: u64,
}

impl GitWriteStore {
    /// Create a fresh store bound to one host environment and repository root.
    pub fn new(environment_id: impl Into<String>, repo_path: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            repo_path: repo_path.into(),
            current_branch: String::new(),
            has_merge_conflicts: false,
            files: BTreeMap::new(),
            branches: BTreeSet::new(),
            worktrees: Vec::new(),
            selected_stage: BTreeSet::new(),
            selected_unstage: BTreeSet::new(),
            commit_draft: GitCommitDraft::default(),
            fence: ConfirmationFence::default(),
            changes: VecDeque::new(),
            revision: 0,
            delivered_revision: 0,
        }
    }

    pub fn environment_id(&self) -> &str {
        &self.environment_id
    }

    pub fn repo_path(&self) -> &str {
        &self.repo_path
    }

    pub fn current_branch(&self) -> &str {
        &self.current_branch
    }

    pub fn has_merge_conflicts(&self) -> bool {
        self.has_merge_conflicts
    }

    pub fn files(&self) -> Vec<GitWorkingFile> {
        self.files.values().cloned().collect()
    }

    pub fn branches(&self) -> Vec<String> {
        self.branches.iter().cloned().collect()
    }

    pub fn worktrees(&self) -> &[GitWorktreeSummary] {
        &self.worktrees
    }

    pub fn selected_stage_paths(&self) -> Vec<String> {
        self.selected_stage.iter().cloned().collect()
    }

    pub fn selected_unstage_paths(&self) -> Vec<String> {
        self.selected_unstage.iter().cloned().collect()
    }

    pub fn commit_draft(&self) -> &GitCommitDraft {
        &self.commit_draft
    }

    /// Hydrate repository working-tree state from a host snapshot, rejecting foreign environments,
    /// invalidating confirmations on repository switch, and pruning stale selections.
    pub fn apply_snapshot(&mut self, snapshot: GitRepoSnapshot) -> Result<(), GitWriteDomainError> {
        if snapshot.environment_id != self.environment_id {
            return Err(GitWriteDomainError::EnvironmentMismatch {
                expected: self.environment_id.clone(),
                actual: snapshot.environment_id,
            });
        }
        if snapshot.repo_path != self.repo_path {
            self.fence.clear();
            self.selected_stage.clear();
            self.selected_unstage.clear();
            self.commit_draft = GitCommitDraft::default();
            self.repo_path = snapshot.repo_path;
        }
        self.current_branch = snapshot.current_branch;
        let any_conflicted = snapshot
            .files
            .iter()
            .any(|f| f.conflicted || f.status == GitFileStatus::Conflicted);
        self.has_merge_conflicts = snapshot.has_merge_conflicts || any_conflicted;
        self.files.clear();
        for file in snapshot.files {
            self.files.insert(file.path.clone(), file);
        }
        self.branches = snapshot.branches.into_iter().collect();
        self.worktrees = snapshot.worktrees;
        self.selected_stage.retain(|path| {
            self.files
                .get(path)
                .is_some_and(|f| f.unstaged || f.untracked)
        });
        self.selected_unstage
            .retain(|path| self.files.get(path).is_some_and(|f| f.staged));
        self.push_change(GitWriteChange::SnapshotHydrated {
            current_branch: self.current_branch.clone(),
            file_count: self.files.len() as u64,
            has_merge_conflicts: self.has_merge_conflicts,
        });
        Ok(())
    }

    /// Select paths for staging. Every path must be safe and present as unstaged/untracked.
    pub fn select_for_stage(&mut self, paths: &[String]) -> Result<(), GitWriteDomainError> {
        let validated = self.validate_paths_for(paths, true)?;
        for path in validated {
            self.selected_stage.insert(path);
        }
        self.emit_selection_change();
        Ok(())
    }

    /// Select paths for unstaging. Every path must be safe and currently staged.
    pub fn select_for_unstage(&mut self, paths: &[String]) -> Result<(), GitWriteDomainError> {
        let validated = self.validate_paths_for(paths, false)?;
        for path in validated {
            self.selected_unstage.insert(path);
        }
        self.emit_selection_change();
        Ok(())
    }

    /// Toggle a file's membership in the stage selection set.
    pub fn toggle_stage_selection(&mut self, path: &str) -> Result<bool, GitWriteDomainError> {
        validate_repo_relative_path(path)?;
        if self.selected_stage.remove(path) {
            self.emit_selection_change();
            return Ok(false);
        }
        let Some(file) = self.files.get(path) else {
            return Err(GitWriteDomainError::InvalidPath {
                path: path.to_owned(),
                reason: "path is not in working tree".into(),
            });
        };
        if !file.unstaged && !file.untracked {
            return Err(GitWriteDomainError::InvalidPath {
                path: path.to_owned(),
                reason: "path has no unstaged changes".into(),
            });
        }
        self.selected_stage.insert(path.to_owned());
        self.emit_selection_change();
        Ok(true)
    }

    /// Clear both stage and unstage selections.
    pub fn clear_selections(&mut self) {
        self.selected_stage.clear();
        self.selected_unstage.clear();
        self.emit_selection_change();
    }

    /// Update the local commit message draft.
    pub fn set_commit_draft(
        &mut self,
        subject: impl Into<String>,
        body: impl Into<String>,
        amend: bool,
    ) {
        self.commit_draft = GitCommitDraft {
            subject: subject.into(),
            body: body.into(),
            amend,
        };
        self.push_change(GitWriteChange::CommitDraftUpdated {
            has_subject: !self.commit_draft.subject.trim().is_empty(),
            amend,
        });
    }

    /// Validate commit preconditions without building an RPC request.
    pub fn validate_commit_draft(&self) -> Result<(), GitWriteDomainError> {
        if self.has_merge_conflicts {
            return Err(GitWriteDomainError::MergeConflict);
        }
        let subject = self.commit_draft.subject.trim();
        if subject.is_empty() {
            return Err(GitWriteDomainError::EmptyCommitMessage);
        }
        let subject_chars = subject.chars().count();
        if subject_chars > MAX_COMMIT_SUBJECT_CHARS {
            return Err(GitWriteDomainError::CommitMessageTooLong {
                actual: subject_chars as u64,
                limit: MAX_COMMIT_SUBJECT_CHARS as u64,
            });
        }
        if self.commit_draft.body.len() > MAX_COMMIT_BODY_BYTES {
            return Err(GitWriteDomainError::CommitMessageTooLong {
                actual: self.commit_draft.body.len() as u64,
                limit: MAX_COMMIT_BODY_BYTES as u64,
            });
        }
        let has_staged = self.files.values().any(|f| f.staged);
        if !has_staged && !self.commit_draft.amend {
            return Err(GitWriteDomainError::NoStagedFiles);
        }
        Ok(())
    }

    /// Build a `git.stage` RPC request from the current stage selection.
    pub fn build_stage_request(&mut self) -> Result<RpcRequestSpec, GitWriteDomainError> {
        if self.selected_stage.is_empty() {
            return Err(GitWriteDomainError::EmptySelection {
                action: GitWriteAction::Stage,
            });
        }
        let paths: Vec<String> = self.selected_stage.iter().cloned().collect();
        self.emit_rpc(
            GitWriteAction::Stage,
            "git.stage",
            json!({ "repoPath": self.repo_path, "paths": paths }),
        )
    }

    /// Build a `git.unstage` RPC request from the current unstage selection.
    pub fn build_unstage_request(&mut self) -> Result<RpcRequestSpec, GitWriteDomainError> {
        if self.selected_unstage.is_empty() {
            return Err(GitWriteDomainError::EmptySelection {
                action: GitWriteAction::Unstage,
            });
        }
        let paths: Vec<String> = self.selected_unstage.iter().cloned().collect();
        self.emit_rpc(
            GitWriteAction::Unstage,
            "git.unstage",
            json!({ "repoPath": self.repo_path, "paths": paths }),
        )
    }

    /// Validate draft and build a `git.commit` RPC request.
    pub fn build_commit_request(&mut self) -> Result<RpcRequestSpec, GitWriteDomainError> {
        self.validate_commit_draft()?;
        let subject = self.commit_draft.subject.trim();
        let body = self.commit_draft.body.trim_end();
        let full_message = if body.is_empty() {
            subject.to_owned()
        } else {
            format!("{subject}\n\n{body}")
        };
        self.emit_rpc(
            GitWriteAction::Commit,
            "git.commit",
            json!({
                "repoPath": self.repo_path,
                "message": full_message,
                "amend": self.commit_draft.amend,
            }),
        )
    }

    /// Build a `git.branch.create` RPC request after strict ref validation.
    pub fn build_create_branch_request(
        &mut self,
        branch: &str,
        base_ref: Option<&str>,
        checkout: bool,
    ) -> Result<RpcRequestSpec, GitWriteDomainError> {
        validate_git_branch_name(branch)?;
        if self.branches.contains(branch) {
            return Err(GitWriteDomainError::BranchAlreadyExists {
                branch: branch.to_owned(),
            });
        }
        if let Some(base) = base_ref {
            validate_git_branch_name(base)?;
        }
        if checkout && self.has_merge_conflicts {
            return Err(GitWriteDomainError::MergeConflict);
        }
        self.emit_rpc(
            GitWriteAction::CreateBranch,
            "git.branch.create",
            json!({
                "repoPath": self.repo_path,
                "branch": branch,
                "baseRef": base_ref,
                "checkout": checkout,
            }),
        )
    }

    /// Build a `git.branch.checkout` RPC request after conflict & ref validation.
    pub fn build_checkout_branch_request(
        &mut self,
        branch: &str,
    ) -> Result<RpcRequestSpec, GitWriteDomainError> {
        if self.has_merge_conflicts {
            return Err(GitWriteDomainError::MergeConflict);
        }
        validate_git_branch_name(branch)?;
        self.emit_rpc(
            GitWriteAction::CheckoutBranch,
            "git.branch.checkout",
            json!({ "repoPath": self.repo_path, "branch": branch }),
        )
    }

    /// Build a `git.worktree.create` RPC request with validated branch and worktree path.
    pub fn build_create_worktree_request(
        &mut self,
        branch: &str,
        worktree_path: &str,
        base_ref: Option<&str>,
    ) -> Result<RpcRequestSpec, GitWriteDomainError> {
        validate_git_branch_name(branch)?;
        validate_worktree_path(worktree_path)?;
        if let Some(base) = base_ref {
            validate_git_branch_name(base)?;
        }
        self.emit_rpc(
            GitWriteAction::CreateWorktree,
            "git.worktree.create",
            json!({
                "repoPath": self.repo_path,
                "branch": branch,
                "worktreePath": worktree_path,
                "baseRef": base_ref,
            }),
        )
    }

    /// Build a `git.worktree.switch` RPC request for switching active worktree.
    pub fn build_switch_worktree_request(
        &mut self,
        worktree_path: &str,
    ) -> Result<RpcRequestSpec, GitWriteDomainError> {
        validate_worktree_path(worktree_path)?;
        self.emit_rpc(
            GitWriteAction::SwitchWorktree,
            "git.worktree.switch",
            json!({ "repoPath": self.repo_path, "worktreePath": worktree_path }),
        )
    }

    /// Mint a single-use confirmation challenge for a destructive action (`DiscardChanges` or `Stash`).
    pub fn request_confirmation(
        &mut self,
        action: GitWriteAction,
        targets: &[String],
        now_ms: u64,
    ) -> Result<GitConfirmationChallenge, GitWriteDomainError> {
        let challenge = self.fence.issue(
            &self.environment_id,
            &self.repo_path,
            action,
            targets,
            now_ms,
        )?;
        self.push_change(GitWriteChange::ConfirmationIssued {
            action: challenge.action,
            target_summary: challenge.target_summary.clone(),
            expires_at_ms: challenge.expires_at_ms,
        });
        Ok(challenge)
    }

    /// Build a `git.discard` RPC request. Fails closed unless `confirmation_token` is valid,
    /// unexpired, and bound to the exact canonical set of `paths`.
    pub fn build_discard_request(
        &mut self,
        paths: &[String],
        confirmation_token: Option<&str>,
        now_ms: u64,
    ) -> Result<RpcRequestSpec, GitWriteDomainError> {
        if paths.is_empty() {
            return Err(GitWriteDomainError::EmptySelection {
                action: GitWriteAction::DiscardChanges,
            });
        }
        let mut sorted = BTreeSet::new();
        for path in paths {
            validate_repo_relative_path(path)?;
            sorted.insert(path.clone());
        }
        let canonical: Vec<String> = sorted.into_iter().collect();
        let fp = format!("discard:{}", canonical.join("\0"));
        let summary = format!("discard {} file(s)", canonical.len());
        self.fence.consume(ConsumeConfirmationRequest {
            environment_id: &self.environment_id,
            repo_path: &self.repo_path,
            action: GitWriteAction::DiscardChanges,
            expected_fp: &fp,
            target_summary: &summary,
            token: confirmation_token,
            now_ms,
        })?;
        self.push_change(GitWriteChange::ConfirmationConsumed {
            action: GitWriteAction::DiscardChanges,
        });
        self.emit_rpc(
            GitWriteAction::DiscardChanges,
            "git.discard",
            json!({ "repoPath": self.repo_path, "paths": canonical, "literalPathspec": true }),
        )
    }

    /// Build a `git.stash.push` RPC request. Fails closed unless `confirmation_token` is valid,
    /// unexpired, and matches `include_untracked`.
    pub fn build_stash_request(
        &mut self,
        message: Option<&str>,
        include_untracked: bool,
        confirmation_token: Option<&str>,
        now_ms: u64,
    ) -> Result<RpcRequestSpec, GitWriteDomainError> {
        if self.has_merge_conflicts {
            return Err(GitWriteDomainError::MergeConflict);
        }
        let fp = format!("stash:untracked={include_untracked}");
        let summary = if include_untracked {
            "stash working tree + untracked files"
        } else {
            "stash working tree changes"
        };
        self.fence.consume(ConsumeConfirmationRequest {
            environment_id: &self.environment_id,
            repo_path: &self.repo_path,
            action: GitWriteAction::Stash,
            expected_fp: &fp,
            target_summary: summary,
            token: confirmation_token,
            now_ms,
        })?;
        self.push_change(GitWriteChange::ConfirmationConsumed {
            action: GitWriteAction::Stash,
        });
        let trimmed_message = message.map(str::trim).filter(|m| !m.is_empty());
        self.emit_rpc(
            GitWriteAction::Stash,
            "git.stash.push",
            json!({
                "repoPath": self.repo_path,
                "message": trimmed_message,
                "includeUntracked": include_untracked,
            }),
        )
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.changes.len() as u64
    }

    /// Drain queued changes within `byte_budget` (`0` defaults to `DEFAULT_DRAIN_BATCH_BYTES`).
    pub fn drain_changes(&mut self, byte_budget: u64) -> GitWriteChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget
        };
        let from_revision = self.delivered_revision;
        let mut drained = Vec::new();
        let mut used = 0u64;
        while let Some((_, front)) = self.changes.front() {
            let cost = front.byte_cost();
            if !drained.is_empty() && used.saturating_add(cost) > budget {
                break;
            }
            if let Some((rev, change)) = self.changes.pop_front() {
                used = used.saturating_add(cost);
                self.delivered_revision = rev;
                drained.push(change);
            }
        }
        GitWriteChangeBatch {
            from_revision,
            revision: self.delivered_revision,
            changes: drained,
            has_more: !self.changes.is_empty(),
        }
    }

    fn validate_paths_for(
        &self,
        paths: &[String],
        for_stage: bool,
    ) -> Result<Vec<String>, GitWriteDomainError> {
        let mut out = Vec::with_capacity(paths.len());
        for path in paths {
            validate_repo_relative_path(path)?;
            let Some(file) = self.files.get(path) else {
                return Err(GitWriteDomainError::InvalidPath {
                    path: path.clone(),
                    reason: "path is not in working tree".into(),
                });
            };
            if for_stage && !file.unstaged && !file.untracked {
                return Err(GitWriteDomainError::InvalidPath {
                    path: path.clone(),
                    reason: "path has no unstaged changes".into(),
                });
            }
            if !for_stage && !file.staged {
                return Err(GitWriteDomainError::InvalidPath {
                    path: path.clone(),
                    reason: "path is not staged".into(),
                });
            }
            out.push(path.clone());
        }
        Ok(out)
    }

    fn emit_rpc(
        &mut self,
        action: GitWriteAction,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcRequestSpec, GitWriteDomainError> {
        let spec = RpcRequestSpec {
            environment_id: self.environment_id.clone(),
            method: method.to_owned(),
            params_json: params.to_string(),
            timeout_ms: None,
        };
        self.push_change(GitWriteChange::RequestBuilt {
            action,
            method: spec.method.clone(),
        });
        Ok(spec)
    }

    fn emit_selection_change(&mut self) {
        self.push_change(GitWriteChange::SelectionUpdated {
            stage_count: self.selected_stage.len() as u64,
            unstage_count: self.selected_unstage.len() as u64,
        });
    }

    fn push_change(&mut self, change: GitWriteChange) {
        self.revision = self.revision.saturating_add(1);
        if self.changes.len() >= MAX_PENDING_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back((self.revision, change));
    }
}
