//! Translate a bounded Git repository check into an actionable worktree launch refusal.

use crate::api::{ErrorCode, SurfaceResult};

/// Translate the bounded repository check into an actionable launch refusal.
pub fn worktree_repository_refusal(
    error: goat2_host_worktree::preflight::PreflightError,
) -> SurfaceResult {
    use goat2_host_worktree::preflight::PreflightError;
    match &error {
        PreflightError::FolderUnavailable { problem, .. } => {
            use goat2_host_worktree::folder_access::FolderProblem;
            let code = match problem.problem {
                FolderProblem::Missing => ErrorCode::FailedPrecondition,
                FolderProblem::PermissionDenied => ErrorCode::PermissionDenied,
                FolderProblem::Io => ErrorCode::Unavailable,
            };
            SurfaceResult::err(code, problem.problem.reason_code(), error.to_string(), true)
        }
        PreflightError::NotRepository {
            check_failed: Some(_),
            ..
        } => SurfaceResult::err(
            ErrorCode::Unavailable,
            "repository_check_failed",
            error.to_string(),
            true,
        ),
        _ => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "target_required",
            error.to_string(),
            false,
        ),
    }
}

/// Run the bounded repository check on `folder` and translate any failure to a launch refusal.
pub async fn check_worktree_repository_refusal(folder: &std::path::Path) -> Option<SurfaceResult> {
    goat2_host_worktree::preflight::check_repository(
        &goat2_host_worktree::git::Git::default(),
        folder,
        "workspace",
    )
    .await
    .err()
    .map(worktree_repository_refusal)
}

/// Give task callers the actionable isolation error while preserving retryable folder errors.
pub fn worktree_task_repository_refusal(
    error: goat2_host_worktree::preflight::PreflightError,
    folder: &std::path::Path,
) -> SurfaceResult {
    if matches!(
        &error,
        goat2_host_worktree::preflight::PreflightError::NotRepository {
            check_failed: None,
            ..
        }
    ) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "not_a_git_repository",
            format!(
                "isolation \"worktree\" needs a folder inside a Git repository, and the folder ({}), is not one. Nothing was started. Pass a cwd inside a repository, or leave out isolation to work in the folder itself.",
                folder.display()
            ),
            false,
        );
    }
    worktree_repository_refusal(error)
}
