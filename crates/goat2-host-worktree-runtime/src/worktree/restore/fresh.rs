//! Start fresh in a new managed worktree (v1 `ThreadWorkspaceService.startFresh`) and the async
//! setup task a restore leaves running.

use super::*;

#[allow(clippy::too_many_arguments)] // reason: the restore state the async setup task carries past the restore call; a struct would only rename it
pub(super) async fn spawn_async_setup(
    host: crate::core::Host,
    since: crate::projects::scripts::ScriptEpochs,
    thread_id: ThreadId,
    data_dir: PathBuf,
    script: ProjectScriptSpec,
    stop_on_settle: bool,
    file_source: bool,
    project_root: PathBuf,
    worktree_path: PathBuf,
) -> WorkspaceSetupScript {
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let shell = host
        .options()
        .project_script_shell
        .clone()
        .unwrap_or_else(default_shell);
    tokio::spawn(async move {
        let Ok(_hold) = crate::worktree::lease::try_share(&worktree_path) else {
            tracing::warn!(
                worktree = %worktree_path.display(),
                script = %script.name,
                "async restore setup script skipped: worktree became busy"
            );
            let _ = started_tx.send(Err(std::io::Error::other("worktree became busy")));
            return;
        };
        if let Err(reason) =
            verify_restore_setup_script(&data_dir, &project_root, &worktree_path, &script)
        {
            tracing::warn!(
                worktree = %worktree_path.display(),
                script = %script.name,
                reason = %reason,
                "async restore setup script refused"
            );
            let _ = started_tx.send(Err(std::io::Error::other(reason)));
            return;
        }
        if stop_on_settle {
            match host
                .forge_state()
                .project_scripts()
                .spawn_tracked_setup_script(
                    since,
                    thread_id,
                    worktree_path.to_string_lossy().into_owned(),
                    script.id.clone(),
                    &shell,
                    &script.command,
                    &project_root,
                    true,
                    file_source.then_some(&script),
                )
                .await
            {
                Ok(handle) => {
                    let _ = started_tx.send(Ok(()));
                    // Hold `_hold` (the shared worktree lease) until the tracked setup script
                    // exits or is terminated on settle, and log non-zero exits like the
                    // non-tracked path.
                    match handle.wait_exit().await {
                        Some(0) => {}
                        exit => tracing::warn!(
                            worktree = %worktree_path.display(),
                            script = %script.name,
                            exit = ?exit,
                            "async restore tracked setup script failed"
                        ),
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        worktree = %worktree_path.display(),
                        script = %script.name,
                        error = %e,
                        "async restore tracked setup script did not start"
                    );
                    let _ = started_tx.send(Err(e));
                }
            }
            return;
        }
        let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|_| {});
        match run_restore_setup(
            &data_dir,
            &shell,
            &script,
            file_source,
            &project_root,
            &worktree_path,
            on_line,
            Some(started_tx),
        )
        .await
        {
            Ok(done) if done.exit_code == Some(0) => {}
            Ok(done) => tracing::warn!(
                worktree = %worktree_path.display(),
                script = %script.name,
                exit = ?done.exit_code,
                "async restore setup script failed"
            ),
            Err(e) => tracing::warn!(
                worktree = %worktree_path.display(),
                script = %script.name,
                error = %e,
                "async restore setup script did not start"
            ),
        }
    });
    match started_rx.await {
        Ok(Ok(())) => WorkspaceSetupScript::Started,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "async restore setup did not start");
            WorkspaceSetupScript::Failed
        }
        Err(_) => {
            tracing::warn!("async restore setup ended before reporting start");
            WorkspaceSetupScript::Failed
        }
    }
}

pub(super) async fn start_fresh(
    host: &crate::core::Host,
    thread_id: &ThreadId,
) -> Result<ThreadWorkspaceRestoreResult, RestoreError> {
    // Before the thread is checked: a stop, delete or settle from here on refuses a tracked setup.
    let since = host
        .forge_state()
        .project_scripts()
        .script_epochs(thread_id);
    let loaded = load_thread(host, thread_id)?;
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&loaded.card)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    crate::mcp::remote_dispatch::check_peer_restore_project(&loaded.project_root)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    if !loaded.project_root.is_dir() {
        return Err(RestoreError::passing(
            RestoreErrorKind::ProjectUnavailable,
            "The thread's project folder is no longer available.",
        ));
    }
    if card_is_busy(host, &loaded.card) {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "The thread is running or has pending work. Try again when it is idle.",
        ));
    }

    let Some(_prev_lease) = crate::worktree::lease::try_lease(&loaded.worktree_path) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "Another task is using this worktree. Try again in a moment.",
        ));
    };

    if is_fenced(host, thread_id) {
        return Err(RestoreError::passing(
            RestoreErrorKind::RestartRequired,
            "the thread log failed to write; restart the host before restoring its workspace",
        ));
    }
    let Some(shell) = host.store().card(thread_id) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::ThreadNotFound,
            "thread not found",
        ));
    };
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&shell)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    let expected_raw_path = loaded.raw_worktree_path.clone();
    let expected_branch = loaded.branch.clone();
    if card_is_busy(host, &shell)
        || shell
            .workspace
            .as_ref()
            .and_then(|w| w.worktree_path.as_deref())
            != Some(expected_raw_path.as_str())
        || shell.workspace.as_ref().and_then(|w| w.branch.as_deref())
            != Some(expected_branch.as_str())
    {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "The thread is running or its worktree changed. Try again when it is idle.",
        ));
    }

    // Stop any warm idle engine session before creating/rebinding to a new worktree so the next
    // turn spawns in the new worktree instead of reusing an engine in the old directory.
    stop_idle_session(host, thread_id).await?;

    let data_dir = host.options().data_dir.clone();
    let git = goat2_host_worktree::managed_repo::git_for_verified_root(
        &Git::default(),
        &data_dir,
        &loaded.project_root,
    );

    // Carry the thread's commits along: its branch, else its pushed copy, else the project base.
    let local_rev = format!("refs/heads/{expected_branch}");
    let (started_from, start_sha) =
        if let Ok(sha) = resolve_commit(&git, &loaded.project_root, &local_rev).await {
            (WorkspaceStartedFrom::Branch, sha)
        } else {
            let remotes = list_remotes(&git, &loaded.project_root).await;
            let remote = primary_remote(&remotes).unwrap_or_else(|| "origin".into());
            let remote_rev = format!("refs/remotes/{remote}/{expected_branch}");
            if let Ok(sha) = resolve_commit(&git, &loaded.project_root, &remote_rev).await {
                (WorkspaceStartedFrom::RemoteBranch, sha)
            } else {
                let sha = resolve_commit(&git, &loaded.project_root, "HEAD")
                    .await
                    .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?;
                (WorkspaceStartedFrom::Base, sha)
            }
        };
    // GOAT 1 #3666: when Storage Cleanup removed the old folder, its snapshot (tracked and untracked
    // changes and the index) comes along into the new worktree, verified as Restore verifies one, and
    // the new branch starts on the commit it was taken on. Only a snapshot of this thread's current
    // worktree and branch that still applies is used (R1: never one of an earlier worktree of the
    // thread). When the branch moved since, the fresh start goes on without it, as it always did: it
    // is the way out when Restore refuses that snapshot (crates/goat2-host/tests/worktree_restore.rs),
    // and the snapshot ref stays for manual recovery.
    // A folder that is still a registered worktree keeps its own work; a leftover `.git` of a folder
    // git no longer lists is not one (R1 P2), so the snapshot still comes along then.
    let present = is_present(&git, &data_dir, &loaded.worktree_path, &loaded.project_root).await
        && verify_worktree_registration(&git, &loaded.project_root, &loaded.worktree_path)
            .await
            .is_ok();
    let snapshot = if present {
        None
    } else {
        host.forge_state()
            .worktree_snapshots()
            .latest_for_thread(&git, thread_id.as_str())
            .await
    };
    let snapshot = match snapshot {
        Some(row)
            if is_valid_oid(&row.snapshot_sha)
                // Restore already brought this one back; the person may have dropped those
                // changes since (review P2 at b58f0231f8). It stays for manual recovery.
                && row.restored_at.is_none()
                && is_valid_oid(&row.head_sha)
                && canonical_or_normalized(&row.worktree_path)
                    == canonical_or_normalized(&loaded.worktree_path)
                && row.branch.as_deref() == Some(expected_branch.as_str())
                // The branch, or its pushed copy when the local branch is gone, must still be on the
                // snapshot's commit (R1 P2: a pushed copy that moved on is not dropped for it).
                && (started_from == WorkspaceStartedFrom::Base || start_sha == row.head_sha)
                && resolve_commit(
                    &git,
                    &loaded.project_root,
                    &format!("{}^1", row.snapshot_sha),
                )
                .await
                .is_ok_and(|head| head == row.head_sha)
                && git_text(
                    &git,
                    &loaded.project_root,
                    &[
                        "rev-parse",
                        "--verify",
                        "--end-of-options",
                        &format!("{}^2^{{tree}}", row.snapshot_sha),
                    ],
                    QUICK_TIMEOUT,
                )
                .await
                .is_ok() =>
        {
            Some(row)
        }
        Some(row) => {
            tracing::info!(thread = %thread_id.as_str(), snapshot = %row.snapshot_ref, "start fresh without the cleanup snapshot: it does not apply to the thread's branch now");
            None
        }
        None => None,
    };
    let start_sha = match &snapshot {
        Some(row) => row.head_sha.clone(),
        None => start_sha,
    };

    let stamp = base36(now_ms().max(0) as u64);
    let candidate_branch = format!("{expected_branch}-fresh-{stamp}");
    let new_branch = if has_commit(
        &git,
        &loaded.project_root,
        &format!("refs/heads/{candidate_branch}"),
    )
    .await
    {
        let suffix = &uuid::Uuid::new_v4().simple().to_string()[..4];
        format!("{candidate_branch}-{suffix}")
    } else {
        candidate_branch
    };

    let input = CreateWorktreeInput {
        cwd: loaded.project_root.clone(),
        ref_name: start_sha.clone(),
        new_branch: Some(new_branch.clone()),
        base_ref_name: None,
        path: None,
        worktrees_directory: String::new(),
        default_dir: data_dir.join("worktrees"),
        home: goat2_engine_api::home::home_dir(),
        submodules: None,
        skip_setup_hook: true,
        gate_post_checkout_hook:
            crate::worktree::setup_script::worktree_hook_digest_enforcement_env_opted_in(),
        reuse_existing_branch: false,
        adopt_existing_checkout: false,
        link_project_directories: !loaded.is_snapshot(),
        carry_snapshot: None,
        carry_snapshot_oid: None,
    };
    let noop_log = |_: &str| {};
    let created = create_worktree(&git, &input, &noop_log)
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e.detail))?;
    release_worktree(&git, &loaded.project_root, &created).await;

    let new_path = created.path;
    let new_branch = created.branch.unwrap_or(new_branch);
    let kept_note = |kind: RestoreErrorKind, detail: String| {
        RestoreError::failed(
            kind,
            format!(
                "{detail} The new worktree was kept at {}.",
                new_path.display()
            ),
        )
    };

    let Some(new_lease) = crate::worktree::lease::try_lease(&new_path) else {
        return Err(kept_note(
            RestoreErrorKind::Busy,
            "The new worktree is in use. Try again.".into(),
        ));
    };

    verify_worktree_registration(&git, &loaded.project_root, &new_path)
        .await
        .map_err(|e| kept_note(RestoreErrorKind::VerifyFailed, e))?;
    verify_restored_worktree(
        &git,
        &new_path,
        &new_path,
        &new_branch,
        Some(&start_sha),
        None,
    )
    .await
    .map_err(|e| kept_note(RestoreErrorKind::VerifyFailed, e))?;

    if let Some(row) = &snapshot {
        apply_snapshot_to_worktree(&git, &new_path, &row.snapshot_sha, new_lease.hold())
            .await
            .map_err(|e| kept_note(RestoreErrorKind::GitFailed, e))?;
        verify_restored_worktree(
            &git,
            &new_path,
            &new_path,
            &new_branch,
            Some(&start_sha),
            Some(&row.snapshot_sha),
        )
        .await
        .map_err(|e| kept_note(RestoreErrorKind::VerifyFailed, e))?;
    }

    let setup_script =
        resolve_project_setup_with_source(&data_dir, &loaded.project_root, &new_path).map_err(
            |e| {
                kept_note(
                    RestoreErrorKind::SetupFailed,
                    format!("Could not resolve setup script: {e}"),
                )
            },
        )?;
    let mut async_setup: Option<(ProjectScriptSpec, bool)> = None;
    let mut setup_status = match &setup_script {
        None => WorkspaceSetupScript::None,
        Some((script, file_source)) if script.is_async() => {
            if let Err(msg) =
                verify_restore_setup_script(&data_dir, &loaded.project_root, &new_path, script)
            {
                return Err(kept_note(RestoreErrorKind::SetupFailed, msg));
            }
            async_setup = Some((script.clone(), *file_source));
            WorkspaceSetupScript::Started
        }
        Some((script, file_source)) => {
            if let Err(msg) =
                verify_restore_setup_script(&data_dir, &loaded.project_root, &new_path, script)
            {
                return Err(kept_note(RestoreErrorKind::SetupFailed, msg));
            }
            let shell = default_shell();
            let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|_| {});
            match run_restore_setup(
                &data_dir,
                &shell,
                script,
                *file_source,
                &loaded.project_root,
                &new_path,
                on_line,
                None,
            )
            .await
            {
                Ok(done) if done.exit_code == Some(0) => WorkspaceSetupScript::Started,
                Ok(done) => {
                    let code = done
                        .exit_code
                        .map_or_else(|| "no exit code".to_string(), |c| c.to_string());
                    return Err(kept_note(
                        RestoreErrorKind::SetupFailed,
                        format!("Setup script \"{}\" exited with {code}.", script.name),
                    ));
                }
                Err(e) => {
                    return Err(kept_note(
                        RestoreErrorKind::SetupFailed,
                        format!("Setup script \"{}\" did not start: {e}", script.name),
                    ));
                }
            }
        }
    };

    // As Restore does after its setup script: the snapshot's content must still be there (R1 P1: a
    // setup script that rewrote a restored file fails here instead of passing as restored).
    verify_restored_worktree(
        &git,
        &new_path,
        &new_path,
        &new_branch,
        Some(&start_sha),
        snapshot.as_ref().map(|row| row.snapshot_sha.as_str()),
    )
    .await
    .map_err(|e| kept_note(RestoreErrorKind::VerifyFailed, e))?;

    // Atomically rebind the thread card under the thread fence lock, verifying the thread is
    // still idle, unfenced, and bound to the same previous worktree and branch (v1 CAS check).
    let new_path_str = new_path.to_string_lossy().into_owned();
    let new_branch_clone = new_branch.clone();
    let _fence = host.fence_lock(thread_id).lock_owned().await;
    if is_fenced(host, thread_id) {
        return Err(kept_note(
            RestoreErrorKind::RestartRequired,
            "The thread log failed to write; restart the host before restoring its workspace."
                .into(),
        ));
    }
    let mut rebind_refusal: Option<(RestoreErrorKind, String)> = None;
    let appended = host.append_decided(thread_id, |current| {
        if card_is_busy(host, current) {
            rebind_refusal = Some((
                RestoreErrorKind::Busy,
                "The thread started running. Try again when it is idle.".into(),
            ));
            return Vec::new();
        }
        let Some(prev_ws) = current.workspace.as_ref() else {
            rebind_refusal = Some((
                RestoreErrorKind::Busy,
                "The thread's worktree changed. Try again when it is idle.".into(),
            ));
            return Vec::new();
        };
        if prev_ws.worktree_path.as_deref() != Some(expected_raw_path.as_str())
            || prev_ws.branch.as_deref() != Some(expected_branch.as_str())
        {
            rebind_refusal = Some((
                RestoreErrorKind::Busy,
                "The thread's worktree changed. Try again when it is idle.".into(),
            ));
            return Vec::new();
        }
        let updated = ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: prev_ws.root.clone(),
            worktree_path: Some(new_path_str.clone()),
            branch: Some(new_branch_clone.clone()),
            base_ref: prev_ws.base_ref.clone(),
            managed: true,
            preparation: Some(WorktreePreparation::Ready),
            // A snapshot stays one: its next session is told to leave the source alone.
            note: (prev_ws.note.clone())
                .filter(|_| goat2_host_worktree::prepare::is_snapshot(prev_ws)),
            repository: prev_ws.repository.clone(),
            same_repository: Some(true),
        };
        vec![workspace_changed(updated)]
    });
    drop(_fence);

    if let Some((kind, detail)) = rebind_refusal {
        return Err(kept_note(kind, detail));
    }
    match appended {
        Ok(Some(_)) => {}
        Ok(None) => {
            return Err(kept_note(
                RestoreErrorKind::GitFailed,
                "Couldn't switch the thread to the new worktree.".into(),
            ));
        }
        Err(e) => {
            return Err(kept_note(
                RestoreErrorKind::GitFailed,
                format!("Couldn't switch the thread to the new worktree: {e}"),
            ));
        }
    }

    let head_sha = head_of(&git, &new_path).await;
    // As Restore does once the thread uses the restored checkout.
    if let Some(row) = &snapshot
        && let Err(e) = host
            .forge_state()
            .worktree_snapshots()
            .mark_restored(&row.snapshot_ref)
    {
        tracing::warn!(snapshot_ref = %row.snapshot_ref, error = %e, "fresh worktree made, but snapshot ledger update failed");
    }
    drop(new_lease);
    drop(_prev_lease);
    if let Some((script, file_source)) = async_setup {
        let stop_on_settle = loaded
            .project_scripts
            .iter()
            .find(|s| s.id.as_str() == script.id)
            .and_then(|s| s.stop_on_settle)
            .unwrap_or(false);
        setup_status = spawn_async_setup(
            host.clone(),
            since,
            thread_id.clone(),
            data_dir.clone(),
            script,
            stop_on_settle,
            file_source,
            loaded.project_root.clone(),
            new_path.clone(),
        )
        .await;
    }

    Ok(ThreadWorkspaceRestoreResult {
        thread_id: thread_id.clone(),
        worktree_path: cleanup_path(&new_path)?,
        branch: cleanup_text(new_branch)?,
        head_sha: cleanup_text(head_sha)?,
        // The thread notice then says what came back and what did not (ignored files never do).
        restored_from: if snapshot.is_some() {
            WorkspaceRestoredFrom::Snapshot
        } else {
            WorkspaceRestoredFrom::Fresh
        },
        setup_script: setup_status,
        started_from: Some(started_from),
    })
}
