//! Partial-file commit safety (lane goat2_git_sync item 4), ported from GOAT 1 @ 064e2b2814d:
//! `apps/server/src/vcs/commitOperationHeads.ts:1-6` (operation heads) and
//! `apps/server/src/vcs/GitVcsDriverCore.ts:1839-1904` (`stageCommitChanges`: operation heads
//! including reftable refs, unselected conflicts kept).

use std::path::{Path, PathBuf};

use super::{GitActionError, non_interactive_env};
use crate::worktree::git::{Git, GitOptions, QUICK_TIMEOUT, complete};

/// v1 `commitOperationHeads.ts:1-6`: the state files (or refs) of an operation a partial commit
/// would break, with the name the refusal uses.
const OPERATION_HEADS: [(&str, &str); 4] = [
    ("MERGE_HEAD", "merge"),
    ("CHERRY_PICK_HEAD", "cherry-pick"),
    ("REVERT_HEAD", "revert"),
    ("sequencer", "cherry-pick or revert"),
];

/// v1 `GitVcsDriverCore.ts:1847-1849`: reftable keeps these two as refs with no file under .git.
const OPERATION_REFS: [&str; 2] = ["CHERRY_PICK_HEAD", "REVERT_HEAD"];

const CHECK_FAILED: &str = "Could not check whether a merge, cherry-pick or revert is in progress.";

/// One path per `--git-path` argument, exactly as git printed it: only the line break is
/// dropped, never leading spaces (a relative git dir may start with one; v1's `trim()` at
/// GitVcsDriverCore.ts:1844 would hide the operation, a deliberate safety difference). Any missing
/// or empty line makes the whole check fail closed.
pub(super) fn parse_git_path_lines(stdout: &str, expected: usize) -> Option<Vec<&str>> {
    let body = stdout.strip_suffix('\n').unwrap_or(stdout);
    let lines: Vec<&str> = body
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    (lines.len() == expected && lines.iter().all(|line| !line.is_empty())).then_some(lines)
}

fn quick(allow_non_zero_exit: bool) -> GitOptions<'static> {
    GitOptions {
        allow_non_zero_exit,
        env: non_interactive_env(),
        timeout: Some(QUICK_TIMEOUT),
        ..Default::default()
    }
}

/// The operation in progress that forbids a partial commit, if any (v1
/// `GitVcsDriverCore.ts:1840-1892`): the first head whose state file exists, or, for
/// CHERRY_PICK_HEAD and REVERT_HEAD, which resolves as that very ref.
pub(super) async fn in_progress_operation(
    git: &Git,
    cwd: &Path,
) -> Result<Option<&'static str>, GitActionError> {
    let mut args = vec!["rev-parse"];
    for (head, _) in OPERATION_HEADS {
        args.extend(["--git-path", head]);
    }
    let out = git
        .run(
            "git_actions.partial_commit.operation_heads",
            cwd,
            &args,
            quick(true),
        )
        .await
        .map_err(|_| GitActionError::GitFailed(CHECK_FAILED.to_owned()))?;
    if !out.success() || out.stdout_truncated || out.stdout_unfinished {
        return Err(GitActionError::GitFailed(CHECK_FAILED.to_owned()));
    }
    let paths = parse_git_path_lines(&out.stdout, OPERATION_HEADS.len())
        .ok_or_else(|| GitActionError::GitFailed(CHECK_FAILED.to_owned()))?;
    // v1 :1845-1846: git's relative paths use the physical cwd, also behind a symlink.
    let physical_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    for (index, (head, operation)) in OPERATION_HEADS.into_iter().enumerate() {
        let raw = paths[index];
        let exists = {
            let path = PathBuf::from(raw);
            if path.is_absolute() {
                path.exists()
            } else {
                physical_cwd.join(path).exists()
            }
        };
        if exists || (OPERATION_REFS.contains(&head) && is_operation_ref(git, cwd, head).await?) {
            return Ok(Some(operation));
        }
    }
    Ok(None)
}

/// v1 `GitVcsDriverCore.ts:1850-1864`: whether `head` resolves as that pseudo-ref. A branch of
/// the same name resolves to its full name (`refs/heads/...`), and the ambiguity warning that
/// would blank stdout is off.
pub(super) async fn is_operation_ref(
    git: &Git,
    cwd: &Path,
    head: &str,
) -> Result<bool, GitActionError> {
    is_operation_ref_capped(git, cwd, head, None).await
}

/// [`is_operation_ref`] with an output cap override (tests).
pub(super) async fn is_operation_ref_capped(
    git: &Git,
    cwd: &Path,
    head: &str,
    max_stdout: Option<usize>,
) -> Result<bool, GitActionError> {
    let out = git
        .run(
            "git_actions.partial_commit.operation_ref",
            cwd,
            &[
                "-c",
                "core.warnAmbiguousRefs=false",
                "rev-parse",
                "--verify",
                "--quiet",
                "--symbolic-full-name",
                head,
            ],
            GitOptions {
                max_stdout,
                ..quick(true)
            },
        )
        .await
        .map_err(|_| GitActionError::GitFailed(CHECK_FAILED.to_owned()))?;
    // A cut-off answer cannot prove the ref is not an open operation (review R2 P2).
    if out.stdout_truncated || out.stdout_unfinished {
        return Err(GitActionError::GitFailed(CHECK_FAILED.to_owned()));
    }
    Ok(out.success() && out.stdout.trim() == head)
}

/// v1 `GitVcsDriverCore.ts:1893-1901`: whether a conflicted (unmerged) path is outside the
/// selection. `reset` drops every conflict stage, so the caller then keeps the index and
/// commits with `--only`. `cwd` is the repository root; paths are repository-relative.
pub(super) async fn has_unselected_conflicts(
    git: &Git,
    repo_root: &Path,
    selected: &[String],
) -> Result<bool, GitActionError> {
    has_unselected_conflicts_capped(git, repo_root, selected, None).await
}

/// [`has_unselected_conflicts`] with an output cap override (tests). A cut-off list cannot prove
/// that every conflict is selected, so it fails the check (v1 reads it under
/// `maxOutputBytes`, GitVcsDriverCore.ts:1894-1899, and fails rather than parse a part).
pub(super) async fn has_unselected_conflicts_capped(
    git: &Git,
    repo_root: &Path,
    selected: &[String],
    max_stdout: Option<usize>,
) -> Result<bool, GitActionError> {
    let operation = "git_actions.partial_commit.unmerged_paths";
    let out = git
        .run(
            operation,
            repo_root,
            &[
                "-c",
                "diff.relative=false",
                "diff",
                "--cached",
                "--name-only",
                "--diff-filter=U",
                "-z",
            ],
            GitOptions {
                max_stdout,
                ..quick(false)
            },
        )
        .await
        .map_err(super::map_git_error)?;
    complete(operation, repo_root, &out).map_err(super::map_git_error)?;
    Ok(out
        .stdout
        .split('\0')
        .any(|file| !file.is_empty() && !selected.iter().any(|s| s == file)))
}
