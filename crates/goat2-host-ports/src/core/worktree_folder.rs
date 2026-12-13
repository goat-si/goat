//! The refusal of a worktree launch whose folder cannot hold a worktree, answered before anything
//! is made: a folder GOAT cannot read is named as such with its retryable reason, never as "not a
//! Git repository" (#4106), and a folder inside no Git repository is refused outright. Without
//! it a bot's `task.create` made a child whose preparation then failed for good and stayed in its
//! Tasks list (#5893).

use std::path::Path;

use goat2_host_worktree::folder_access::{FolderProblem, probe_folder};

use crate::api::{ErrorCode, SurfaceResult};

/// None when `folder` is inside a Git repository (preparation checks the rest). `intro` says
/// what the folder is to this launch before a folder problem; a folder inside no repository is
/// refused with `reason` and the text `not_repository` makes.
pub async fn worktree_folder_refusal(
    folder: &Path,
    intro: &str,
    reason: &str,
    not_repository: impl FnOnce() -> String,
) -> Option<SurfaceResult> {
    if let Err(problem) = probe_folder(folder).await {
        let code = match problem.problem {
            FolderProblem::Missing => ErrorCode::FailedPrecondition,
            FolderProblem::PermissionDenied => ErrorCode::PermissionDenied,
            FolderProblem::Io => ErrorCode::Unavailable,
        };
        let subject = format!("That folder ({})", folder.display());
        return Some(SurfaceResult::err(
            code,
            problem.problem.reason_code(),
            format!("{intro} {}", problem.describe(&subject)),
            true,
        ));
    }
    // Git follows a symlink to the folder it points at, so a link into a repository is inside it.
    let real = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let in_repository = |p: &Path| p.ancestors().any(|d| d.join(".git").exists());
    if in_repository(folder) || in_repository(&real) {
        return None;
    }
    Some(SurfaceResult::err(
        ErrorCode::InvalidRequest,
        reason,
        not_repository(),
        false,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn reason(folder: &Path) -> Option<String> {
        match worktree_folder_refusal(folder, "Intro.", "not_a_git_repository", || "no".into())
            .await
        {
            Some(SurfaceResult::Error { error }) => Some(error.reason),
            Some(other) => panic!("{other:?}"),
            None => None,
        }
    }

    #[tokio::test]
    async fn a_folder_inside_a_repository_passes_and_any_other_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        assert_eq!(reason(&repo.join("sub")).await, None);
        assert_eq!(
            reason(&plain).await.as_deref(),
            Some("not_a_git_repository")
        );
        assert_eq!(
            reason(&dir.path().join("gone")).await.as_deref(),
            Some("folder_missing")
        );
        // A link into a repository is inside it, as git sees it.
        #[cfg(unix)]
        {
            let link = plain.join("link");
            std::os::unix::fs::symlink(repo.join("sub"), &link).unwrap();
            assert_eq!(reason(&link).await, None);
        }
    }
}
