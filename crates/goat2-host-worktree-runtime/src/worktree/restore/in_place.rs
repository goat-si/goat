//! Restore in place: the thread's worktree folder comes back at its old path (v1
//! `ThreadWorkspaceService.restoreInPlace`).

use super::*;

/// GOAT 1 #3690: a folder a restore sets aside takes the shells of the terminals inside it along
/// under its old name, so their commands would edit the moved files with nothing on screen saying
/// so. Right before the move (the caller holds the folder's exclusive lease, so no GOAT terminal
/// opens there meanwhile: `TerminalService` open guard) this host's terminals of the restoring thread
/// inside it are closed. Any other live terminal there (another thread's, another GOAT server's, the
/// person's own) refuses the move instead of being killed, and so does a list that fails or does not
/// answer in 5 s, or a close that fails: in doubt the folder stays where it is.
pub(super) async fn close_terminals_before_set_aside(
    host: &crate::core::Host,
    thread_id: &ThreadId,
    folder: &Path,
) -> Result<(), String> {
    let service = host.files_state().terminals();
    let unchecked = || {
        format!(
            "GOAT couldn't check the terminals open in {}, so it was left where it is. Try again.",
            folder.display()
        )
    };
    let under = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        service.terminals_under_path(folder),
    )
    .await
    {
        Ok(Ok(under)) => under,
        Ok(Err(err)) => {
            tracing::warn!(path = %folder.display(), error = %err, "could not list terminals in a folder a restore sets aside");
            return Err(unchecked());
        }
        Err(_) => {
            tracing::warn!(path = %folder.display(), "listing terminals in a folder a restore sets aside timed out");
            return Err(unchecked());
        }
    };
    let others = under.others_live
        + under
            .own
            .iter()
            .filter(|t| t.live && t.thread_id != thread_id.as_str())
            .count();
    if others > 0 {
        return Err(format!(
            "A terminal that is not this thread's is open in {}. Close it, then try again.",
            folder.display()
        ));
    }
    for terminal in under
        .own
        .iter()
        .filter(|t| t.thread_id == thread_id.as_str())
    {
        if let Err(err) = service.close(&terminal.address).await {
            tracing::warn!(path = %folder.display(), error = %err, "could not close a terminal in a folder a restore sets aside");
            return Err(format!(
                "GOAT couldn't close this thread's terminal in {}, so it was left where it is. Close it, then try again.",
                folder.display()
            ));
        }
    }
    Ok(())
}

pub(super) async fn restore_in_place(
    host: &crate::core::Host,
    thread_id: &ThreadId,
    for_start: bool,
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
    if !for_start && card_is_busy(host, &loaded.card) {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "The thread is running or has pending work. Try again when it is idle.",
        ));
    }
    if for_start {
        if is_symlink(Path::new(&loaded.raw_worktree_path)) {
            return Err(RestoreError::passing(
                RestoreErrorKind::NotAWorktreeThread,
                format!(
                    "{} is a symbolic link; GOAT does not recreate a worktree through one.",
                    loaded.raw_worktree_path
                ),
            ));
        }
        if inspect_folder_contents(&loaded.worktree_path) == FolderContents::Files {
            return Err(RestoreError::passing(
                RestoreErrorKind::NotAWorktreeThread,
                format!(
                    "A folder with other files is at {}; GOAT does not recreate a worktree over it.",
                    loaded.worktree_path.display()
                ),
            ));
        }
    }
    let roots = managed_roots(host);
    if !is_recreatable_worktree_path(&loaded.raw_worktree_path, &roots) {
        return Err(RestoreError::passing(
            RestoreErrorKind::NotAWorktreeThread,
            format!(
                "GOAT only restores worktrees in its worktrees folder, and {} is not in it.",
                loaded.raw_worktree_path
            ),
        ));
    }
    let Some(lease) = crate::worktree::lease::try_lease(&loaded.worktree_path) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "Another task is using this worktree. Try again in a moment.",
        ));
    };

    // Re-check card state under the exclusive lease so no run slipped in before the lease.
    if is_fenced(host, thread_id) {
        return Err(RestoreError::passing(
            RestoreErrorKind::RestartRequired,
            "the thread log failed to write; restart the host before restoring its workspace",
        ));
    }
    let Some(current) = host.store().card(thread_id) else {
        return Err(RestoreError::passing(
            RestoreErrorKind::ThreadNotFound,
            "thread not found",
        ));
    };
    crate::mcp::remote_dispatch::check_peer_workspace_binding(&current)
        .map_err(|e| RestoreError::passing(RestoreErrorKind::Busy, e.message))?;
    if (!for_start && card_is_busy(host, &current))
        || current
            .workspace
            .as_ref()
            .and_then(|w| w.worktree_path.as_deref())
            != Some(loaded.raw_worktree_path.as_str())
        || current.workspace.as_ref().and_then(|w| w.branch.as_deref())
            != Some(loaded.branch.as_str())
    {
        return Err(RestoreError::passing(
            RestoreErrorKind::Busy,
            "The thread is running or its worktree changed. Try again when it is idle.",
        ));
    }

    let data_dir = host.options().data_dir.clone();
    let git = goat2_host_worktree::managed_repo::git_for_verified_root(
        &Git::default(),
        &data_dir,
        &loaded.project_root,
    );

    if is_present(&git, &data_dir, &loaded.worktree_path, &loaded.project_root).await {
        let head_sha = head_of(&git, &loaded.worktree_path).await;
        drop(lease);
        return Ok(ThreadWorkspaceRestoreResult {
            thread_id: thread_id.clone(),
            worktree_path: cleanup_path(&loaded.worktree_path)?,
            branch: cleanup_text(loaded.branch)?,
            head_sha: cleanup_text(head_sha)?,
            restored_from: WorkspaceRestoredFrom::Present,
            setup_script: WorkspaceSetupScript::None,
            started_from: None,
        });
    }

    // Stop any warm idle engine session before mutating/recreating the worktree folder so the
    // next turn spawns fresh in the restored directory rather than a deleted inode.
    // The thread's own start stops its session itself (the actor waits for this restore).
    if !for_start {
        stop_idle_session(host, thread_id).await?;
    }

    // Set aside leftover directories (node_modules / .next) if present without .git.
    let mut aside_path: Option<PathBuf> = None;
    let mut archived_path: Option<PathBuf> = None;
    if inspect_folder_contents(&loaded.worktree_path) == FolderContents::Leftovers {
        close_terminals_before_set_aside(host, thread_id, &loaded.worktree_path)
            .await
            .map_err(|detail| RestoreError::passing(RestoreErrorKind::Busy, detail))?;
        aside_path = Some(
            move_leftovers_aside(&loaded.worktree_path)
                .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?,
        );
    }

    let outcome = restore_folder(
        host,
        &git,
        &data_dir,
        thread_id,
        &loaded,
        &lease,
        &mut archived_path,
    )
    .await;

    let (restored_from, head_sha, async_setup, mut setup_status) = match outcome {
        Ok(ok) => ok,
        Err(mut err) => {
            if let Some(aside) = aside_path.as_deref()
                && put_back_set_aside(&loaded.worktree_path, aside)
            {
                aside_path = None;
            }
            let notes: Vec<String> = [aside_path.as_deref(), archived_path.as_deref()]
                .into_iter()
                .flatten()
                .map(set_aside_sentence)
                .collect();
            if !notes.is_empty() {
                err.message = format!("{} {}", err.message, notes.join(" "));
            }
            return Err(err);
        }
    };

    drop(lease);
    // GOAT made this checkout again: record it as GOAT's (H2 ownership, worktree/managed_record.rs),
    // replacing a record of the removed folder whose identity no longer matches.
    if let Err(error) = crate::worktree::managed_record::insert(
        &data_dir,
        &loaded.worktree_path,
        &loaded.project_root,
        thread_id.as_str(),
    ) {
        tracing::warn!(thread = %thread_id, %error, "could not record the restored worktree's ownership");
    }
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
            host.options().data_dir.clone(),
            script,
            stop_on_settle,
            file_source,
            loaded.project_root.clone(),
            loaded.worktree_path.clone(),
        )
        .await;
    }

    Ok(ThreadWorkspaceRestoreResult {
        thread_id: thread_id.clone(),
        worktree_path: cleanup_path(&loaded.worktree_path)?,
        branch: cleanup_text(loaded.branch)?,
        head_sha: cleanup_text(head_sha)?,
        restored_from,
        setup_script: setup_status,
        started_from: None,
    })
}

pub(super) async fn restore_folder(
    host: &crate::core::Host,
    git: &Git,
    data_dir: &Path,
    thread_id: &ThreadId,
    loaded: &LoadedThread,
    lease: &crate::worktree::lease::WorkspaceLease,
    archived_path: &mut Option<PathBuf>,
) -> Result<
    (
        WorkspaceRestoredFrom,
        String,
        Option<(ProjectScriptSpec, bool)>,
        WorkspaceSetupScript,
    ),
    RestoreError,
> {
    let saved = if pending_marked(
        git,
        data_dir,
        &loaded.worktree_path,
        Some(&loaded.project_root),
    )
    .await
    {
        match read_pending_strict(
            git,
            data_dir,
            &loaded.worktree_path,
            Some(&loaded.project_root),
        )
        .await
        {
            Ok(Some(state)) => Some(state),
            _ => {
                return Err(RestoreError::failed(
                    RestoreErrorKind::VerifyFailed,
                    "GOAT couldn't read where the earlier restore stopped.",
                ));
            }
        }
    } else {
        None
    };

    // An earlier restore that only has its checks left is resumed; any other saved state is redone.
    let (resumed, saved) = match saved {
        Some(s)
            if loaded.worktree_path.join(".git").exists()
                && (s.applied == Some(true)
                    || (s.applied.is_none() && s.snapshot_sha.is_none())) =>
        {
            (Some(s), None)
        }
        other => (None, other),
    };
    let lenient = resumed.is_some();

    if let Some(state) = resumed.as_ref() {
        verify_interrupted_restore(
            git,
            &loaded.project_root,
            &loaded.worktree_path,
            &loaded.branch,
            state,
        )
        .await
        .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
    }

    let mut recovered_from_trash = false;
    let state: RestorePendingState = if let Some(state) = resumed {
        state
    } else {
        if let Some(prev) = saved.as_ref() {
            match archive_incomplete(
                git,
                &loaded.project_root,
                &loaded.worktree_path,
                &loaded.branch,
                prev,
                async || {
                    close_terminals_before_set_aside(host, thread_id, &loaded.worktree_path).await
                },
            )
            .await
            {
                Ok(archived) => *archived_path = archived,
                Err(detail) => {
                    return Err(RestoreError::failed(
                        RestoreErrorKind::GitFailed,
                        format!(
                            "Could not set aside the unfinished checkout at {}: {detail}",
                            loaded.worktree_path.display()
                        ),
                    ));
                }
            }
        }

        let snapshot_row = if saved.is_none() {
            host.forge_state()
                .worktree_snapshots()
                .latest_for_thread(git, thread_id.as_str())
                .await
        } else {
            None
        };

        // Check for an interrupted rename-to-trash folder whose git admin entry still links here.
        let trash_head = if saved.is_none() {
            try_recover_from_trash(
                git,
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                &loaded.branch,
            )
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::GitFailed, e))?
        } else {
            None
        };

        if let Some(head_sha) = trash_head {
            recovered_from_trash = true;
            let (restored_from, snapshot_sha, snapshot_ref) = match snapshot_row {
                Some(row) if row.head_sha == head_sha => (
                    PendingRestoredFrom::Snapshot,
                    Some(row.snapshot_sha),
                    Some(row.snapshot_ref),
                ),
                _ => (PendingRestoredFrom::Branch, None, None),
            };
            let applied = RestorePendingState {
                restored_from,
                head_sha,
                snapshot_sha,
                snapshot_ref,
                applied: Some(true),
            };
            write_pending(
                git,
                data_dir,
                &loaded.worktree_path,
                Some(&loaded.project_root),
                &applied,
            )
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
            applied
        } else {
            let had_existing_pending = saved.is_some();
            let target = match saved.as_ref() {
                Some(prev) => prev.snapshot_sha.as_ref().map(|sha| SnapshotTarget {
                    snapshot_sha: sha.clone(),
                    head_sha: prev.head_sha.clone(),
                    snapshot_ref: prev.snapshot_ref.clone(),
                }),
                None => snapshot_row.map(|row| SnapshotTarget {
                    snapshot_sha: row.snapshot_sha,
                    head_sha: row.head_sha,
                    snapshot_ref: Some(row.snapshot_ref),
                }),
            };
            let (restored_from, head_sha) = recreate_missing_worktree(
                git,
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                &loaded.branch,
                target.as_ref(),
                had_existing_pending,
                !loaded.is_snapshot(),
                lease,
            )
            .await?;
            let applied = RestorePendingState {
                restored_from,
                head_sha,
                snapshot_sha: target.as_ref().map(|t| t.snapshot_sha.clone()),
                snapshot_ref: target.and_then(|t| t.snapshot_ref),
                applied: Some(true),
            };
            write_pending(
                git,
                data_dir,
                &loaded.worktree_path,
                Some(&loaded.project_root),
                &applied,
            )
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
            applied
        }
    };

    if !lenient {
        verify_worktree_registration(git, &loaded.project_root, &loaded.worktree_path)
            .await
            .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;
    }

    let setup_script = match resolve_project_setup_with_source(
        data_dir,
        &loaded.project_root,
        &loaded.worktree_path,
    ) {
        Ok(script) => script,
        Err(e) => {
            if !lenient {
                handle_post_apply_failure(
                    git,
                    data_dir,
                    &loaded.project_root,
                    &loaded.worktree_path,
                    &loaded.branch,
                    &state,
                    archived_path,
                )
                .await;
            }
            return Err(RestoreError::failed(
                RestoreErrorKind::SetupFailed,
                format!("Could not resolve setup script: {e}"),
            ));
        }
    };
    let mut async_setup: Option<(ProjectScriptSpec, bool)> = None;
    let setup_status = match &setup_script {
        None => WorkspaceSetupScript::None,
        Some((script, file_source)) if script.is_async() => {
            if let Err(msg) = verify_restore_setup_script(
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                script,
            ) {
                if !lenient {
                    handle_post_apply_failure(
                        git,
                        data_dir,
                        &loaded.project_root,
                        &loaded.worktree_path,
                        &loaded.branch,
                        &state,
                        archived_path,
                    )
                    .await;
                }
                return Err(RestoreError::failed(RestoreErrorKind::SetupFailed, msg));
            }
            async_setup = Some((script.clone(), *file_source));
            WorkspaceSetupScript::Started
        }
        Some((script, file_source)) => {
            let setup_err = match verify_restore_setup_script(
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                script,
            ) {
                Err(msg) => Some(msg),
                Ok(()) => {
                    let shell = default_shell();
                    let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|_| {});
                    let run_result = run_restore_setup(
                        data_dir,
                        &shell,
                        script,
                        *file_source,
                        &loaded.project_root,
                        &loaded.worktree_path,
                        on_line,
                        None,
                    )
                    .await;
                    match run_result {
                        Ok(done) if done.exit_code == Some(0) => None,
                        Ok(done) => {
                            let code = done
                                .exit_code
                                .map_or_else(|| "no exit code".to_string(), |c| c.to_string());
                            Some(format!(
                                "Setup script \"{}\" exited with {code}.",
                                script.name
                            ))
                        }
                        Err(e) => Some(format!(
                            "Setup script \"{}\" did not start: {e}",
                            script.name
                        )),
                    }
                }
            };
            if let Some(msg) = setup_err {
                if !lenient {
                    handle_post_apply_failure(
                        git,
                        data_dir,
                        &loaded.project_root,
                        &loaded.worktree_path,
                        &loaded.branch,
                        &state,
                        archived_path,
                    )
                    .await;
                }
                return Err(RestoreError::failed(RestoreErrorKind::SetupFailed, msg));
            }
            WorkspaceSetupScript::Started
        }
    };

    // Final verification before clearing the pending marker.
    let verify_res = if lenient {
        verify_interrupted_restore(
            git,
            &loaded.project_root,
            &loaded.worktree_path,
            &loaded.branch,
            &state,
        )
        .await
    } else {
        // When recovered directly from trash (preserving live post-snapshot edits), verify HEAD,
        // branch and path without requiring the working tree to still equal the older snapshot.
        let verify_snap = if recovered_from_trash {
            None
        } else {
            state.snapshot_sha.as_deref()
        };
        verify_restored_worktree(
            git,
            &loaded.worktree_path,
            &loaded.worktree_path,
            &loaded.branch,
            Some(&state.head_sha),
            verify_snap,
        )
        .await
    };
    if let Err(detail) = verify_res {
        if !lenient {
            handle_post_apply_failure(
                git,
                data_dir,
                &loaded.project_root,
                &loaded.worktree_path,
                &loaded.branch,
                &state,
                archived_path,
            )
            .await;
        }
        return Err(RestoreError::failed(RestoreErrorKind::VerifyFailed, detail));
    }

    clear_pending(
        git,
        data_dir,
        &loaded.worktree_path,
        Some(&loaded.project_root),
    )
    .await
    .map_err(|e| RestoreError::failed(RestoreErrorKind::VerifyFailed, e))?;

    if let Some(snapshot_ref) = &state.snapshot_ref
        && let Err(e) = host
            .forge_state()
            .worktree_snapshots()
            .mark_restored(snapshot_ref)
    {
        tracing::warn!(snapshot_ref, error = %e, "worktree restored, but snapshot ledger update failed");
    }
    let storage = host.forge_state().storage_cleanup();
    crate::worktree::cleanup_core::retire_preview_path_async(
        data_dir,
        storage,
        &loaded.worktree_path,
    )
    .await;

    Ok((
        state.restored_from.into(),
        state.head_sha,
        async_setup,
        setup_status,
    ))
}
