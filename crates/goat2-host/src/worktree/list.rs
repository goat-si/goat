//! `git worktree list --porcelain -z`.
//!
//! Ported from v1 `apps/server/src/vcs/worktreeListParsing.ts:20-49` and the worktree records v1
//! reads for its creation lock (`GitVcsDriverCore.ts` `readWorktreeRecords`). The `-z` form never
//! C-quotes paths, so the line-form unquoting (`worktreeListParsing.ts:7-18`) is not needed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::git::{Git, GitCommandError, GitOptions, complete};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeRecord {
    pub path: PathBuf,
    pub head: Option<String>,
    /// Short branch name (`refs/heads/` removed).
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    /// `Some("")` when locked without a reason.
    pub locked: Option<String>,
    pub prunable: bool,
}

pub fn parse_worktree_list_z(stdout: &str) -> Vec<WorktreeRecord> {
    let mut records = Vec::new();
    let mut current: Option<WorktreeRecord> = None;
    for field in stdout.split('\0') {
        if field.is_empty() {
            if let Some(r) = current.take() {
                records.push(r);
            }
            continue;
        }
        if let Some(path) = field.strip_prefix("worktree ") {
            if let Some(r) = current.take() {
                records.push(r);
            }
            current = Some(WorktreeRecord {
                path: PathBuf::from(path),
                ..Default::default()
            });
            continue;
        }
        let Some(r) = current.as_mut() else { continue };
        if let Some(head) = field.strip_prefix("HEAD ") {
            r.head = Some(head.to_string());
        } else if let Some(branch) = field.strip_prefix("branch refs/heads/") {
            r.branch = Some(branch.to_string());
        } else if field == "detached" {
            r.detached = true;
        } else if field == "bare" {
            r.bare = true;
        } else if field == "locked" {
            r.locked = Some(String::new());
        } else if let Some(reason) = field.strip_prefix("locked ") {
            r.locked = Some(reason.to_string());
        } else if field == "prunable" || field.starts_with("prunable ") {
            r.prunable = true;
        }
    }
    if let Some(r) = current.take() {
        records.push(r);
    }
    records
}

/// v1 `parseWorktreeBranchPaths`: branch -> checkout path, skipping prunable records.
pub fn worktree_branch_paths(records: &[WorktreeRecord]) -> BTreeMap<String, PathBuf> {
    records
        .iter()
        .filter(|r| !r.prunable)
        .filter_map(|r| r.branch.clone().map(|b| (b, r.path.clone())))
        .collect()
}

pub async fn list_worktrees(
    git: &Git,
    operation: &'static str,
    cwd: &Path,
) -> Result<Vec<WorktreeRecord>, GitCommandError> {
    let out = git
        .run(
            operation,
            cwd,
            &["worktree", "list", "--porcelain", "-z"],
            GitOptions {
                fallback_detail: Some("git worktree list failed"),
                ..Default::default()
            },
        )
        .await?;
    // A cut listing would hide worktrees (and the locks GOAT owns); it is refused, not parsed.
    complete(operation, cwd, &out)?;
    Ok(parse_worktree_list_z(&out.stdout))
}
