//! `git worktree remove` and `prune`.
//!
//! Ported from v1 `GitVcsDriverCore.ts:4846-4950` (`removeWorktree`, `removeLeftoverLinks`,
//! `pruneWorktrees`), `worktreeRemoval.ts:62-175` (the non-Windows path) and
//! `gitStatusParsing.ts:21-27`. The Windows junction deletion and the git-annex `.git` link
//! swap (`worktreeRemoval.ts:12-35,98-140,175-258`) are not ported.

use std::path::Path;

use super::directory::normalize;
use super::git::{Git, GitCommandError, GitFailureReason, GitOptions, WORKTREE_REMOVE_TIMEOUT};

const OP: &str = "worktree.remove";

/// v1 `isMissingWorktreeStderr`.
pub fn is_missing_worktree_stderr(stderr: &str) -> bool {
    let s = stderr.to_lowercase();
    s.contains("is not a working tree") || s.contains("cannot remove working tree")
}

/// Removes a linked worktree. Git refuses one with changes unless `force`; untracked files
/// always count (`status.showUntrackedFiles=normal`, so a repository that hides them cannot have
/// them deleted silently). A worktree already gone (removed outside GOAT) is a no-op that prunes
/// git's record of it. The branch is kept.
pub async fn remove_worktree(
    git: &Git,
    cwd: &Path,
    path: &Path,
    force: bool,
) -> Result<(), GitCommandError> {
    // Git also matches a worktree by its short name, which can name another folder; one
    // resolved path keeps git and the leftover cleanup on the same directory.
    let target = normalize(&cwd.join(path));
    let target_str = target.to_string_lossy().into_owned();
    let mut args = vec![
        "-c",
        "status.showUntrackedFiles=normal",
        "worktree",
        "remove",
    ];
    if force {
        args.push("--force");
    }
    args.extend(["--", target_str.as_str()]);
    let result = super::admin::run(
        git,
        OP,
        cwd,
        &args,
        || GitOptions {
            allow_non_zero_exit: true,
            timeout: Some(WORKTREE_REMOVE_TIMEOUT),
            ..Default::default()
        },
        || async { true },
    )
    .await?;
    if result.success() {
        if target.exists() {
            match remove_leftover_links(&target) {
                Ok(true) => {}
                Ok(false) => {
                    tracing::warn!(path = %target_str, "kept files written after git removed the worktree")
                }
                Err(e) => {
                    tracing::warn!(path = %target_str, error = %e, "failed to delete leftover links")
                }
            }
        }
        return Ok(());
    }
    if is_missing_worktree_stderr(&result.stderr) && !target.exists() {
        return prune_worktrees(git, cwd).await;
    }
    let detail = super::git::stderr_summary(&result.stderr)
        .map(|t| format!("git worktree remove failed: {t}"))
        .unwrap_or_else(|| "git worktree remove failed".into());
    Err(GitCommandError {
        operation: OP,
        command: format!("git {}", args.join(" ")),
        cwd: cwd.to_path_buf(),
        detail,
        reason: GitFailureReason::NonZeroExit,
        exit_code: result.exit_code,
    })
}

/// `GitVcsDriverCore.ts:4846-4865`: unlinks links under `target` without following them and
/// removes the directories that leaves empty. False when anything else remains.
fn remove_leftover_links(target: &Path) -> std::io::Result<bool> {
    let meta = std::fs::symlink_metadata(target)?;
    if meta.file_type().is_symlink() {
        std::fs::remove_file(target)?;
        return Ok(true);
    }
    if !meta.is_dir() {
        return Ok(false);
    }
    let mut empty = true;
    for entry in std::fs::read_dir(target)? {
        if !remove_leftover_links(&entry?.path())? {
            empty = false;
        }
    }
    // Only an empty directory goes, so files written since the listing stay.
    Ok(empty && std::fs::remove_dir(target).is_ok())
}

/// `GitVcsDriverCore.ts:4934-4941`.
pub async fn prune_worktrees(git: &Git, cwd: &Path) -> Result<(), GitCommandError> {
    super::admin::run(
        git,
        "worktree.prune",
        cwd,
        &["worktree", "prune"],
        || GitOptions {
            timeout: Some(std::time::Duration::from_secs(15)),
            fallback_detail: Some("git worktree prune failed"),
            ..Default::default()
        },
        || async { true },
    )
    .await
    .map(|_| ())
}
