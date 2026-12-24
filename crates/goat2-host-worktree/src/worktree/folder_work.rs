//! What exists only in one worktree folder, read before a thread that worked there is deleted (#7237).

use std::path::Path;
use std::time::Duration;

use goat2_contracts::WorktreeKeepWhen;

use super::cleanup_core::{LocalFiles, local_files};
use super::git::Git;
use super::remove_core::line;

/// A folder that takes longer counts as unreadable.
const READ_LIMIT: Duration = Duration::from_secs(5);

/// Work that no other place holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FolderWork {
    pub files: LocalFiles,
    /// Commits on no remote and no other branch.
    pub commits: u32,
}

impl FolderWork {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Reads `path`, a worktree on `branch`. A folder that is gone holds nothing. None: it is there and could
/// not be read.
pub async fn read(git: &Git, path: &Path, branch: Option<&str>) -> Option<FolderWork> {
    if matches!(path.try_exists(), Ok(false)) {
        return Some(FolderWork::default());
    }
    tokio::time::timeout(READ_LIMIT, async {
        let (files, commits) = tokio::join!(
            local_files(git, path, &WorktreeKeepWhen::AnyLocalFiles),
            only_here(git, path, branch)
        );
        Some(FolderWork {
            files: files.ok()?,
            commits: commits?,
        })
    })
    .await
    .ok()
    .flatten()
}

async fn only_here(git: &Git, path: &Path, branch: Option<&str>) -> Option<u32> {
    let count = ["rev-list", "--count", "HEAD", "--not", "--remotes"];
    let commits = line(git, path, &count, 5).await?.trim().parse().ok()?;
    if commits == 0 {
        return Some(0);
    }
    let holders = [
        "for-each-ref",
        "--contains",
        "HEAD",
        "--format=%(refname:short)",
        "refs/heads",
    ];
    let elsewhere = line(git, path, &holders, 5)
        .await?
        .lines()
        .map(str::trim)
        .any(|name| !name.is_empty() && Some(name) != branch);
    Some(if elsewhere { 0 } else { commits })
}
