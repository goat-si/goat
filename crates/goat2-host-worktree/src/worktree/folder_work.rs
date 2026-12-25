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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderWork {
    /// The branch checked out there now.
    pub branch: Option<String>,
    pub files: LocalFiles,
    /// Commits on no remote and no other branch.
    pub commits: u32,
}

impl FolderWork {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files == LocalFiles::default() && self.commits == 0
    }
}

/// Reads `path`, a worktree made for `own`. A folder that is gone holds nothing. None: it is there and could
/// not be read.
pub async fn read(git: &Git, path: &Path, own: Option<&str>) -> Option<FolderWork> {
    if matches!(path.try_exists(), Ok(false)) {
        return Some(FolderWork::default());
    }
    tokio::time::timeout(READ_LIMIT, async {
        // None: a detached HEAD, or a folder git cannot read, which the count below then says.
        let head = ["symbolic-ref", "--quiet", "HEAD"];
        let branch = line(git, path, &head, 5).await;
        let branch =
            branch.and_then(|name| Some(name.trim().strip_prefix("refs/heads/")?.to_owned()));
        let (files, commits) = tokio::join!(
            local_files(git, path, &WorktreeKeepWhen::AnyLocalFiles),
            only_here(git, path, branch.as_deref(), own)
        );
        Some(FolderWork {
            branch,
            files: files.ok()?,
            commits: commits?,
        })
    })
    .await
    .ok()
    .flatten()
}

/// The commits of the checked-out branch and of `own` that no remote and no third branch has. An agent may have
/// switched branches, so both are read.
async fn only_here(git: &Git, path: &Path, head: Option<&str>, own: Option<&str>) -> Option<u32> {
    let own = match own.filter(|own| Some(*own) != head) {
        None => None,
        Some(own) => {
            let known = format!("refs/heads/{own}");
            let known = ["rev-parse", "--verify", "--quiet", &known];
            line(git, path, &known, 5).await.map(|_| own)
        }
    };
    let mut args = vec!["rev-list".to_owned(), "--count".into(), "HEAD".into()];
    args.extend(own.map(|own| format!("refs/heads/{own}")));
    args.push("--not".into());
    let ours = head.into_iter().chain(own);
    args.extend(ours.map(|name| format!("--exclude={name}")));
    args.extend(["--branches".into(), "--remotes".into()]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    line(git, path, &args, 5).await?.trim().parse().ok()
}
