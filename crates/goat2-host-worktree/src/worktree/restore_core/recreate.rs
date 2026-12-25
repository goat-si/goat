//! Recreate a missing worktree (v1 `RecreateWorktree.ts`).

use super::*;

pub struct SnapshotTarget {
    pub snapshot_sha: String,
    pub head_sha: String,
    pub snapshot_ref: Option<String>,
}

pub async fn has_commit(git: &Git, cwd: &Path, rev: &str) -> bool {
    git_text(
        git,
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
        QUICK_TIMEOUT,
    )
    .await
    .is_ok_and(|s| !s.is_empty())
}

pub async fn resolve_commit(git: &Git, cwd: &Path, rev: &str) -> Result<String, String> {
    git_text(
        git,
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
        QUICK_TIMEOUT,
    )
    .await
}

pub async fn list_local_branches(git: &Git, cwd: &Path) -> Result<Vec<String>, String> {
    let out = git_text(
        git,
        cwd,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
        QUICK_TIMEOUT,
    )
    .await?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

pub async fn list_remotes(git: &Git, cwd: &Path) -> Vec<String> {
    git_text(git, cwd, &["remote"], QUICK_TIMEOUT)
        .await
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub async fn resolve_recreate_base(
    git: &Git,
    cwd: &Path,
    remote: Option<&str>,
) -> Option<(String, Option<String>)> {
    if let Ok(current) = git_text(
        git,
        cwd,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        QUICK_TIMEOUT,
    )
    .await
        && !current.is_empty()
    {
        let full = format!("refs/heads/{current}");
        if has_commit(git, cwd, &full).await {
            return Some((full.clone(), Some(full)));
        }
    }
    if let Some(remote) = remote {
        let remote_head = format!("refs/remotes/{remote}/HEAD");
        if let Ok(sha) = resolve_commit(git, cwd, &remote_head).await {
            return Some((sha, Some(remote_head)));
        }
    }
    if has_commit(git, cwd, "HEAD").await {
        return Some(("HEAD".into(), None));
    }
    None
}

/// `link_project_directories`: as [CreateWorktreeInput::link_project_directories].
#[allow(clippy::too_many_arguments)] // reason: the restore's inputs, passed through unchanged
pub async fn recreate_missing_worktree(
    git: &Git,
    data_dir: &Path,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
    snapshot: Option<&SnapshotTarget>,
    had_existing_pending: bool,
    link_project_directories: bool,
    lease: &crate::worktree::lease::WorkspaceLease,
) -> Result<(PendingRestoredFrom, String), RestoreError> {
    forget_stale_entry_for_path(git, project_root, worktree_path)
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
    let local_branches = list_local_branches(git, project_root)
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;

    let (restored_from, ref_name, new_branch, base_ref_name, head_sha) = if let Some(snap) =
        snapshot
    {
        if !is_valid_oid(&snap.snapshot_sha) || !is_valid_oid(&snap.head_sha) {
            return Err(RestoreError::failed(
                RestoreErrorKind::GitFailed,
                "Snapshot record contains an invalid git object id.",
            ));
        }
        let snap_head = resolve_commit(git, project_root, &format!("{}^1", snap.snapshot_sha))
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
        if snap_head != snap.head_sha {
            return Err(RestoreError::passing(
                RestoreErrorKind::SnapshotConflict,
                format!(
                    "Branch {branch} moved since the worktree was cleaned up; restoring the snapshot there could overwrite work."
                ),
            ));
        }
        git_text(
            git,
            project_root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{}^2^{{tree}}", snap.snapshot_sha),
            ],
            QUICK_TIMEOUT,
        )
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
        let (ref_name, new_branch) = if local_branches.iter().any(|b| b == branch) {
            let actual_head = resolve_commit(git, project_root, &format!("refs/heads/{branch}"))
                .await
                .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
            if actual_head != snap.head_sha {
                return Err(RestoreError::passing(
                    RestoreErrorKind::SnapshotConflict,
                    format!(
                        "Branch {branch} moved since the worktree was cleaned up; restoring the snapshot there could overwrite work."
                    ),
                ));
            }
            (branch.to_string(), None)
        } else {
            (snap.head_sha.clone(), Some(branch.to_string()))
        };
        (
            PendingRestoredFrom::Snapshot,
            ref_name,
            new_branch,
            None,
            snap.head_sha.clone(),
        )
    } else if local_branches.iter().any(|b| b == branch) {
        let head = resolve_commit(git, project_root, &format!("refs/heads/{branch}"))
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
        (
            PendingRestoredFrom::Branch,
            branch.to_string(),
            None,
            None,
            head,
        )
    } else {
        let remotes = list_remotes(git, project_root).await;
        let remote = primary_remote(&remotes);
        let remote_ref = remote
            .as_deref()
            .map(|r| format!("refs/remotes/{r}/{branch}"));
        if let Some(rref) = remote_ref
            && let Ok(head) = resolve_commit(git, project_root, &rref).await
        {
            (
                PendingRestoredFrom::RemoteBranch,
                rref,
                Some(branch.to_string()),
                None,
                head,
            )
        } else {
            let Some((base_ref, base_config)) =
                resolve_recreate_base(git, project_root, remote.as_deref()).await
            else {
                return Err(RestoreError::failed(
                    RestoreErrorKind::GitFailed,
                    format!(
                        "Could not recreate branch '{branch}' at {}: the project workspace has no commit to start it from.",
                        worktree_path.display()
                    ),
                ));
            };
            let head = resolve_commit(git, project_root, &base_ref)
                .await
                .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
            (
                PendingRestoredFrom::Base,
                base_ref,
                Some(branch.to_string()),
                base_config,
                head,
            )
        }
    };

    // Write pending marker before git creates the worktree (v1 `beforeCreate`).
    let pending_before = RestorePendingState {
        restored_from,
        head_sha: head_sha.clone(),
        snapshot_sha: snapshot.map(|s| s.snapshot_sha.clone()),
        snapshot_ref: snapshot.and_then(|s| s.snapshot_ref.clone()),
        applied: Some(false),
    };
    write_pending(
        git,
        data_dir,
        worktree_path,
        Some(project_root),
        &pending_before,
    )
    .await
    .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;

    let input = CreateWorktreeInput {
        cwd: project_root.to_path_buf(),
        ref_name,
        new_branch,
        base_ref_name,
        path: Some(worktree_path.to_path_buf()),
        worktrees_directory: String::new(),
        default_dir: data_dir.join("worktrees"),
        home: goat2_engine_api::home::home_dir(),
        submodules: None,
        skip_setup_hook: true,
        gate_post_checkout_hook:
            crate::worktree::setup_script::worktree_hook_digest_enforcement_env_opted_in(),
        reuse_existing_branch: false,
        adopt_existing_checkout: false,
        link_project_directories,
        carry_snapshot: None,
        carry_snapshot_oid: None,
    };
    let noop_log = |_: &str| {};
    let created = match create_worktree(git, &input, &noop_log).await {
        Ok(created) => created,
        Err(e) => {
            // If no checkout was created and we were not resuming an existing pending restore,
            // clear the marker we just wrote so a manual checkout later is not stuck marked pending.
            if !had_existing_pending && !worktree_path.join(".git").exists() {
                let _ = clear_pending(git, data_dir, worktree_path, Some(project_root)).await;
            }
            return Err(RestoreError::failed(RestoreErrorKind::GitFailed, e.detail));
        }
    };
    // Release git's creation lock now; our process-wide WorkspaceLease guards the checkout.
    release_worktree(git, project_root, &created).await;

    verify_worktree_registration(git, project_root, worktree_path)
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
    verify_restored_worktree(
        git,
        worktree_path,
        worktree_path,
        branch,
        Some(&head_sha),
        None,
    )
    .await
    .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;

    if let Some(snap) = snapshot {
        apply_snapshot_to_worktree(git, worktree_path, &snap.snapshot_sha, lease.hold())
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
    }
    verify_restored_worktree(
        git,
        worktree_path,
        worktree_path,
        branch,
        Some(&head_sha),
        snapshot.map(|s| s.snapshot_sha.as_str()),
    )
    .await
    .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;

    Ok((restored_from, head_sha))
}
