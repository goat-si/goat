//! What an explicit or existing worktree path is, before GOAT uses it.
//!
//! Owner decision 2026-11-29 (PRD part5/mcp §6): worktree dispatch defaults to the managed folder
//! but is not forced. A path outside it is allowed and answered with `outsideManagedRoot` and a
//! note (shown as "set by hand", never cleaned up automatically); a worktree of another
//! repository is not refused but answered with its real repository (its git common dir) so the
//! caller can offer to attach it to that project. Paths are compared after realpath and case
//! folding ([`same_real_path`]).

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::directory::{is_managed_worktree_path, same_real_path};
use super::git::{Git, GitCommandError, GitFailureReason};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreePathCheck {
    /// The checkout's top folder.
    pub worktree_root: PathBuf,
    /// The repository the checkout belongs to: its main checkout, or the git dir of a bare one.
    pub repository: PathBuf,
    pub branch: Option<String>,
    /// It belongs to the project's own repository.
    pub same_repository: bool,
    pub outside_managed_root: bool,
    /// One line for the person or agent, when something is unusual.
    pub note: Option<String>,
}

/// The note for a worktree outside the managed folder.
pub fn outside_managed_note(managed_root: &Path) -> String {
    format!(
        "This worktree is outside GOAT's worktrees folder ({}); GOAT shows it as set by hand and will not clean it up unless you add it to management.",
        managed_root.display()
    )
}

fn repository_of(common_dir: &Path) -> PathBuf {
    if common_dir.file_name().is_some_and(|n| n == ".git") {
        common_dir.parent().unwrap_or(common_dir).to_path_buf()
    } else {
        common_dir.to_path_buf()
    }
}

/// Inspects `path` (an existing checkout) against the project at `project_root`.
pub async fn check_worktree_path(
    git: &Git,
    project_root: &Path,
    path: &Path,
    managed_roots: &[PathBuf],
) -> Result<WorktreePathCheck, GitCommandError> {
    let op = "worktree.attach";
    if !path.is_absolute() {
        return Err(GitCommandError::new(
            op,
            path,
            GitFailureReason::InvalidInput,
            "A worktree path must be absolute.",
        ));
    }
    let read = |cwd: PathBuf| async move {
        git.stdout(
            op,
            &cwd,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-common-dir",
                "--abbrev-ref",
                "HEAD",
            ],
        )
        .await
    };
    let theirs = read(path.to_path_buf()).await.map_err(|mut e| {
        e.detail = format!("{} is not a git checkout: {}", path.display(), e.detail);
        e
    })?;
    let ours = read(project_root.to_path_buf()).await?;
    let mut t = theirs.lines();
    let root = PathBuf::from(t.next().unwrap_or_default());
    let common = PathBuf::from(t.next().unwrap_or_default());
    let branch = t.next().filter(|b| *b != "HEAD").map(str::to_string);
    let our_common = PathBuf::from(ours.lines().nth(1).unwrap_or_default());
    let same_repository = same_real_path(&common, &our_common);
    let repository = repository_of(&common);
    let outside_managed_root = !is_managed_worktree_path(path, managed_roots);
    let note = if !same_repository {
        Some(format!(
            "{} is a worktree of {}, not of this project. Attach it to that project instead?",
            path.display(),
            repository.display()
        ))
    } else if outside_managed_root {
        managed_roots.first().map(|r| outside_managed_note(r))
    } else {
        None
    };
    Ok(WorktreePathCheck {
        worktree_root: root,
        repository,
        branch,
        same_repository,
        outside_managed_root,
        note,
    })
}
