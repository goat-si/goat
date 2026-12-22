//! goat2-host-checkpoint with the glue that reads the thread store and resolves the thread's folder
//! (moved from goat2-host `checkpoint.rs`, PART_HOT Wave 2 W2-ws): the WebSocket router, the host's
//! peer panel functions and core's tests call it. The rest of `vcs_diff` / `vcs_patch` is in the crate.

pub use goat2_host_checkpoint::*;

use goat2_contracts::{
    CheckpointFileTotals, DiffFileChangeType, DiffFileContents, DiffList, DiffListState, DiffPatch,
    DiffScope, RunId, ThreadId,
};

/// Reject mismatched commit selectors before resolving or reading a workspace.
pub fn validate_commit_selector(
    scope: &DiffScope,
    sha: Option<&str>,
) -> Result<(), (&'static str, String)> {
    if (scope.as_str() == "commit") != sha.is_some() {
        return Err((
            "bad_frame",
            "commit scope requires commitSha, which is only valid for commit scope".into(),
        ));
    }
    Ok(())
}

pub async fn serve_commits(
    store: &dyn crate::store::ThreadStore,
    svc: &CheckpointService,
    thread: &ThreadId,
    run: Option<&RunId>,
) -> Result<goat2_contracts::LocalGitCommitList, (&'static str, String)> {
    let card = store
        .card(thread)
        .ok_or(("thread_not_found", "no such thread".into()))?;
    let cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .map_err(cwd_error_code)?;
    svc.local_commits(thread, &cwd, run)
        .await
        .map_err(|e| ("git_error", e.to_string()))
}

pub async fn serve_commit_diff(
    store: &dyn crate::store::ThreadStore,
    svc: &CheckpointService,
    thread: &ThreadId,
    run: Option<&RunId>,
    sha: &str,
    ignore_whitespace: bool,
) -> Result<DiffList, (&'static str, String)> {
    let card = store
        .card(thread)
        .ok_or(("thread_not_found", "no such thread".into()))?;
    let cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .map_err(cwd_error_code)?;
    svc.commit_diff(thread, &cwd, run, sha, ignore_whitespace)
        .await
        .map_err(|e| ("git_error", e.to_string()))
}

/// `vcs_diff` for the WebSocket: the thread's folder and running run from the store. `None`: no
/// such thread.
pub async fn serve_diff(
    store: &dyn crate::store::ThreadStore,
    svc: &std::sync::Arc<CheckpointService>,
    thread_id: &ThreadId,
    scope: &DiffScope,
    run_id: Option<&RunId>,
    ignore_whitespace: bool,
    base_ref: Option<&str>,
) -> Option<DiffList> {
    let card = store.card(thread_id)?;
    let cwd = match crate::worktree::wiring::resolve_thread_cwd(&card).await {
        Ok(cwd) => cwd,
        Err(err) => {
            return Some(DiffList {
                scope: scope.clone(),
                state: cwd_error_diff_list_state(&err, scope),
                run_id: run_id.cloned(),
                turn: None,
                from: None,
                to: None,
                files: Vec::new(),
                totals: CheckpointFileTotals {
                    count: 0,
                    additions: 0,
                    deletions: 0,
                },
                base_ref: base_ref.map(str::to_owned),
                head_ref: None,
                turns: Vec::new(),
                message: Some(err.to_string()),
                has_undo: None,
                restore_safety: None,
                redo_id: None,
                redo_phase: None,
            });
        }
    };
    Some(
        serve_diff_in_cwd(
            ListCaller::Local,
            store,
            svc,
            thread_id,
            &cwd,
            scope,
            run_id,
            ignore_whitespace,
            base_ref,
        )
        .await,
    )
}

/// `vcs_diff` executed against an already-validated canonical workspace directory, for a window of this
/// machine or for another machine (`caller`).
#[allow(clippy::too_many_arguments)]
pub async fn serve_diff_in_cwd(
    caller: ListCaller,
    store: &dyn crate::store::ThreadStore,
    svc: &std::sync::Arc<CheckpointService>,
    thread_id: &ThreadId,
    cwd: &str,
    scope: &DiffScope,
    run_id: Option<&RunId>,
    ignore_whitespace: bool,
    base_ref: Option<&str>,
) -> DiffList {
    // The latest run from the durable log first, then the active one: a run starting in between
    // reads as active (waiting), never as missing.
    let latest = store.latest_run_started(thread_id).ok().flatten();
    let active = store.fold(thread_id).and_then(|f| f.active_run_id);
    svc.diff_list_for(
        caller,
        thread_id,
        cwd,
        scope,
        run_id,
        ignore_whitespace,
        active.as_ref(),
        latest.as_ref(),
        base_ref,
    )
    .await
}

/// `vcs_patch` for the WebSocket; errors are (`error` frame code, message).
pub async fn serve_patch(
    store: &dyn crate::store::ThreadStore,
    svc: &CheckpointService,
    thread_id: &ThreadId,
    from: &str,
    to: &str,
    paths: &[String],
    ignore_whitespace: bool,
) -> Result<DiffPatch, (&'static str, String)> {
    let Some(card) = store.card(thread_id) else {
        return Err(("thread_not_found", "no such thread".to_owned()));
    };
    let cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .map_err(cwd_error_code)?;
    serve_patch_in_cwd(svc, thread_id, &cwd, from, to, paths, ignore_whitespace).await
}

/// A worktree that is still being prepared answers `WaitingForCheckpoint` on turn scope instead
/// of `Unavailable`; missing, unreadable, or non-responding workspaces stay `Unavailable`.
fn cwd_error_diff_list_state(
    err: &crate::worktree::wiring::WorktreeCwdError,
    scope: &DiffScope,
) -> DiffListState {
    match (err, scope) {
        (crate::worktree::wiring::WorktreeCwdError::WorktreePreparing, DiffScope::Turn) => {
            DiffListState::WaitingForCheckpoint
        }
        _ => DiffListState::Unavailable,
    }
}

/// The `error` frame code for a thread folder that did not resolve.
pub(crate) fn cwd_error_code(
    err: crate::worktree::wiring::WorktreeCwdError,
) -> (&'static str, String) {
    let code = match err {
        crate::worktree::wiring::WorktreeCwdError::NotResponding(_) => "workspace_not_responding",
        _ => "worktree_missing",
    };
    (code, err.to_string())
}

/// `vcs_diff_file_contents` for the WebSocket; errors are (`error` frame code, message).
#[allow(clippy::too_many_arguments)]
pub async fn serve_diff_file_contents(
    store: &dyn crate::store::ThreadStore,
    svc: &CheckpointService,
    thread_id: &ThreadId,
    from: &str,
    to: &str,
    old_path: &str,
    new_path: &str,
    change_type: DiffFileChangeType,
) -> Result<DiffFileContents, (&'static str, String)> {
    let Some(card) = store.card(thread_id) else {
        return Err(("thread_not_found", "no such thread".to_owned()));
    };
    let cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .map_err(cwd_error_code)?;
    serve_diff_file_contents_in_cwd(
        svc,
        thread_id,
        &cwd,
        from,
        to,
        old_path,
        new_path,
        change_type,
    )
    .await
}

#[cfg(test)]
mod commit_selector_tests {
    use super::*;

    #[test]
    fn commit_sha_is_required_only_for_commit_scope() {
        assert!(validate_commit_selector(&DiffScope::Commit, Some("abc")).is_ok());
        assert!(validate_commit_selector(&DiffScope::Commit, None).is_err());
        assert!(validate_commit_selector(&DiffScope::Branch, Some("abc")).is_err());
        assert!(validate_commit_selector(&DiffScope::Branch, None).is_ok());
    }

    #[test]
    fn worktree_preparing_answers_waiting_for_checkpoint_on_turn_scope() {
        let preparing = crate::worktree::wiring::WorktreeCwdError::WorktreePreparing;
        assert_eq!(
            cwd_error_diff_list_state(&preparing, &DiffScope::Turn),
            DiffListState::WaitingForCheckpoint
        );
        assert_eq!(
            cwd_error_diff_list_state(&preparing, &DiffScope::Branch),
            DiffListState::Unavailable
        );
        let missing = crate::worktree::wiring::WorktreeCwdError::WorktreeMissing {
            path: "/repo".to_owned(),
        };
        assert_eq!(
            cwd_error_diff_list_state(&missing, &DiffScope::Turn),
            DiffListState::Unavailable
        );
    }
}
