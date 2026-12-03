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

/// Verify the held checkout's `.git` pointer and the corresponding Git admin backlinks.
#[cfg(unix)]
pub(crate) fn linked_checkout_backlinks(
    held: &std::os::fd::OwnedFd,
    named: &Path,
    common: &Path,
) -> bool {
    use std::io::Read;
    let read = |mut file: std::fs::File| -> Option<String> {
        let mut value = String::new();
        file.by_ref().take(8193).read_to_string(&mut value).ok()?;
        (value.len() <= 8192).then_some(value)
    };
    let Some(pointer) =
        super::super::files::anchored::open_file_at(held, std::ffi::OsStr::new(".git"))
            .ok()
            .and_then(read)
    else {
        return false;
    };
    let Some(gitdir) = pointer.trim().strip_prefix("gitdir: ") else {
        return false;
    };
    let admin = named.join(gitdir);
    let Ok(admin) = std::fs::canonicalize(admin) else {
        return false;
    };
    let Ok(common) = std::fs::canonicalize(common) else {
        return false;
    };
    if admin.parent() != Some(common.join("worktrees").as_path()) {
        return false;
    }
    let Ok(admin_fd) = super::super::files::anchored::open_root(&admin) else {
        return false;
    };
    let read_admin = |name: &str| -> Option<String> {
        read(
            super::super::files::anchored::open_file_at(&admin_fd, std::ffi::OsStr::new(name))
                .ok()?,
        )
    };
    let Some(backlink) = read_admin("gitdir") else {
        return false;
    };
    let Some(commondir) = read_admin("commondir") else {
        return false;
    };
    let backlink = Path::new(backlink.trim());
    let backlink = if backlink.is_absolute() {
        backlink.to_path_buf()
    } else {
        admin.join(backlink)
    };
    let backlink_parent = backlink
        .parent()
        .and_then(|p| std::fs::canonicalize(p).ok());
    backlink.file_name() == Some(std::ffi::OsStr::new(".git"))
        && backlink_parent.as_deref() == Some(named)
        && std::fs::canonicalize(admin.join(commondir.trim()))
            .ok()
            .as_deref()
            == Some(common.as_path())
}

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
