//! `workspaceStrategy: {type: "snapshot"}`: a managed worktree with the source folder's `HEAD` and
//! uncommitted changes. The source is only read; the captured ref lives for one attempt.

use super::flow::{prepare_with_approval_inner, resumable};
use super::*;
use crate::worktree::carry::capture::{Snapshot, capture_snapshot};
use goat2_contracts::GitRefName;

/// Other threads may write in the source while it is read; capture notices and starts over.
const CAPTURE_ATTEMPTS: usize = 3;

pub(super) async fn prepare_snapshot(
    git: &Git,
    req: &PrepareRequest,
    approval: &SetupScriptApproval,
    on_progress: OnProgress<'_>,
    cancel: Cancel,
    defer_setup: bool,
) -> Result<Prepared, PreparationFailure> {
    let log = Log(Arc::new(Mutex::new(PreparationLog::new())));
    let refused = |detail: String| {
        fail(
            &log,
            PreparationFailureReason::Add,
            true,
            format!(
                "Could not make a snapshot of {}: {detail}",
                req.project_root.display()
            ),
        )
    };
    let mut worktree = req.clone();
    let mut captured = None;
    let base = match &req.resume {
        // The checkout of an earlier attempt already has the changes of the launch.
        Some(made) if resumable(git, req, made).await => git
            .stdout(
                "worktree.prepare",
                Path::new(&made.path),
                &["rev-parse", "--verify", "HEAD^{commit}"],
            )
            .await
            .map_err(|e| refused(e.detail))?,
        gone => {
            let snapshot = tokio::select! {
                biased;
                () = stop_signal(cancel.clone()) => {
                    return Err(stopped(&log, PreparationFailureReason::Add));
                }
                snapshot = capture(git, req) => snapshot.map_err(refused)?,
            };
            let base = snapshot.base_commit.clone();
            worktree.resume = None;
            worktree.planned_branch = match &req.planned_branch {
                Some(branch) if gone.is_none() && fits(git, req, branch, &base).await => {
                    Some(branch.clone())
                }
                _ => None,
            };
            worktree.extras.carry_snapshot = Some(snapshot.ref_name.clone());
            worktree.extras.carry_snapshot_oid = Some(snapshot.commit_oid.clone());
            captured = Some(snapshot);
            base
        }
    };
    worktree.strategy = WorkspaceStrategy::Worktree {
        base_ref: GitRefName::parse(&base),
        branch: None,
        start_from_origin: Some(false),
        submodules: None,
        repo_url: None,
        github_repo: None,
    };
    // The saved launch never names the ref of this attempt, so its removal is not recorded there.
    let progress = |step: PrepareProgress| match step {
        PrepareProgress::SnapshotConsumed { .. } => Ok(()),
        step => on_progress(step),
    };
    let result = prepare_with_approval_inner(
        git,
        &worktree,
        approval,
        &progress,
        cancel,
        defer_setup,
        true,
    )
    .await;
    if let Some(mut snapshot) = captured {
        // A finished preparation removed the ref; a failed one may have left it.
        if result.is_err() {
            let _ = snapshot.cleanup().await;
        }
        snapshot.retain();
    }
    let mut prepared = result?;
    prepared.workspace.note = Some(snapshot_note(&req.project_root));
    Ok(prepared)
}

async fn capture(git: &Git, req: &PrepareRequest) -> Result<Snapshot, String> {
    let common = git
        .stdout(
            "worktree.prepare",
            &req.project_root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await
        .map_err(|e| e.detail)?;
    // Kept so the cleanup of old refs finds the repository of one a crash left.
    let data_dir = req.default_dir.parent().unwrap_or(&req.default_dir);
    crate::worktree::stored_launch::register_snapshot_repository(data_dir, Path::new(&common))
        .map_err(|e| e.to_string())?;
    let mut attempt = 1;
    loop {
        match capture_snapshot(git, &req.project_root).await {
            Ok(snapshot) => return Ok(snapshot),
            // Only what can pass by itself: the source changed while it was read, or is being
            // cleaned up. A submodule or an unfinished merge is reported at once.
            Err(e)
                if attempt < CAPTURE_ATTEMPTS
                    && (e.reason == GitFailureReason::WorkspaceBusy
                        || e.detail.contains("changed during snapshot")) =>
            {
                attempt += 1;
            }
            Err(e) => return Err(e.detail.replace(" Retry the fork.", "")),
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// Whether the branch an earlier attempt planned can start from `base`. One with commits the source
/// no longer has cannot; one that is checked out is kept, so the attempt says where.
async fn fits(git: &Git, req: &PrepareRequest, branch: &str, base: &str) -> bool {
    !matches!(
        inspect_existing_branch(git, &req.project_root, branch, base).await,
        Ok(Some(state)) if state.unique_commits > 0 && state.worktree_path.is_none()
    )
}
