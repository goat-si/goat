//! Pure promotion planning, branch-name validation, clean-checkout checks, and per-repo locks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::{ThreadCard, ThreadId, ThreadStatus};
use serde::{Deserialize, Serialize};

use super::refuse;
use crate::api::{Reason, Refusal};
use crate::worktree::git::Git;

/// Strategy used when promoting a thread's worktree branch into its target branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromoteMode {
    #[default]
    FastForward,
    MergeNoFf,
    Squash,
}

/// Request parameters for promoting a thread's worktree branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromoteRequest {
    pub target_branch: Option<String>,
    #[serde(default)]
    pub mode: PromoteMode,
    pub commit_message: Option<String>,
}

/// Result of a successful `thread.promote` operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromoteOutcome {
    pub thread_id: ThreadId,
    pub source_branch: String,
    pub target_branch: String,
    pub previous_target_oid: String,
    pub promoted_oid: String,
    pub mode: PromoteMode,
}

/// Validated branch and workspace plan produced before running git commands for promotion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromotePlan {
    pub workspace_root: PathBuf,
    pub worktree_path: PathBuf,
    pub source_branch: String,
    pub requested_target_branch: Option<String>,
    pub fallback_base_ref: Option<String>,
}

pub fn validate_branch_name(label: &str, name: &str) -> Result<String, Refusal> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(Refusal::new(
            Reason::InvalidRequest,
            format!("{label} branch name cannot be empty."),
        ));
    }
    if trimmed.starts_with('-')
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.ends_with('.')
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
        || trimmed
            .chars()
            .any(|c| (c as u32) <= 0x20 || c == '\x7f' || "~^:?*[]\\".contains(c))
    {
        return Err(Refusal::new(
            Reason::InvalidRequest,
            format!("{label} branch name \"{trimmed}\" is invalid."),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Pure validation of a thread card before promoting its worktree branch.
pub fn validate_promote_card(
    card: &ThreadCard,
    running: bool,
    req: &PromoteRequest,
) -> Result<PromotePlan, Refusal> {
    let id = &card.id;
    if card.archived_at.is_some() {
        return Err(refuse(format!("Thread {id} is archived.")));
    }
    if running || card.status == ThreadStatus::Running {
        return Err(refuse(format!(
            "Thread {id} is still running. Stop it before promoting."
        )));
    }
    let Some(workspace) = &card.workspace else {
        return Err(refuse(format!("Thread {id} has no worktree to promote.")));
    };
    let Some(worktree_path) = workspace
        .worktree_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    else {
        return Err(refuse(format!("Thread {id} has no worktree to promote.")));
    };
    let Some(raw_source) = workspace
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    else {
        return Err(refuse(format!("Thread {id} has no branch to promote.")));
    };
    let source_branch = validate_branch_name("Source", raw_source)?;
    let requested_target_branch = match req.target_branch.as_deref() {
        Some(target) => {
            let clean = validate_branch_name("Target", target)?;
            if clean == source_branch {
                return Err(Refusal::new(
                    Reason::InvalidRequest,
                    format!("Source and target branch cannot both be \"{source_branch}\"."),
                ));
            }
            Some(clean)
        }
        None => None,
    };
    Ok(PromotePlan {
        workspace_root: PathBuf::from(&workspace.root),
        worktree_path: PathBuf::from(worktree_path),
        source_branch,
        requested_target_branch,
        fallback_base_ref: workspace.base_ref.clone(),
    })
}

pub async fn ensure_clean_checkout(git: &Git, path: &Path, label: &str) -> Result<(), Refusal> {
    if !path.is_dir() {
        return Err(refuse(format!(
            "{label} directory {} does not exist.",
            path.display()
        )));
    }
    let git_dir = git
        .stdout(
            "thread.promote",
            path,
            &["rev-parse", "--path-format=absolute", "--git-dir"],
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "{label} is not a valid git checkout: {}",
                err.detail
            ))
        })?;
    let git_dir = PathBuf::from(git_dir.trim());
    for sentinel in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
        "rebase-merge",
        "rebase-apply",
    ] {
        if git_dir.join(sentinel).exists() {
            return Err(refuse(format!(
                "{label} has an in-progress git operation ({sentinel}). Finish or abort it before promoting."
            )));
        }
    }
    let status = git
        .stdout(
            "thread.promote",
            path,
            &[
                "-c",
                "status.showUntrackedFiles=normal",
                "status",
                "--porcelain",
            ],
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "Could not inspect {label} working tree: {}",
                err.detail
            ))
        })?;
    if !status.trim().is_empty() {
        return Err(refuse(format!(
            "{label} has uncommitted changes. Commit or clean them before promoting."
        )));
    }
    Ok(())
}

static PROMOTE_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn promote_lock_for(workspace_root: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let key =
        std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let mut map = PROMOTE_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
    map.entry(key)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}
