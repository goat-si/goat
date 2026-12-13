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
    if folder.ancestors().any(|d| d.join(".git").exists()) {
        return None;
    }
    Some(SurfaceResult::err(
        ErrorCode::InvalidRequest,
        reason,
        not_repository(),
        false,
    ))
}
