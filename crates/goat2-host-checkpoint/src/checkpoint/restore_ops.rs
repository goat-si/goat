//! Checkpoint presence, restore safety, restore and undo.

use super::*;

impl CheckpointService {
    /// Whether a recorded checkpoint exists for `(thread, turn)` in git refs or the thread index.
    pub async fn has_checkpoint(&self, thread: &ThreadId, cwd: &str, turn: u32) -> bool {
        self.wait_for_pending_seal(thread).await;
        if !cwd.trim().is_empty() {
            let path = Path::new(cwd);
            if capture::is_work_tree(path).await
                && matches!(
                    capture::resolve_commit(path, &checkpoint_ref(thread.as_str(), turn)).await,
                    Ok(Some(_))
                )
            {
                return true;
            }
        }
        self.read_index_file(thread).is_some_and(|index| {
            index
                .turns
                .iter()
                .any(|t| t.turn == turn && t.status == "ready" && t.commit.is_some())
        })
    }

    /// Whether an undo safety snapshot ref exists for `thread`.
    pub async fn has_undo(&self, thread: &ThreadId, cwd: &str) -> bool {
        if cwd.trim().is_empty() {
            return false;
        }
        let path = Path::new(cwd);
        capture::is_work_tree(path).await
            && matches!(
                capture::resolve_commit(path, &undo_ref(thread.as_str())).await,
                Ok(Some(_))
            )
    }

    /// Detect external or shared-folder working tree edits relative to the thread's latest
    /// checkpoint or restored commit, using a private temporary git index under `lock_for(cwd)`.
    pub async fn restore_safety(
        &self,
        thread: &ThreadId,
        cwd: &str,
    ) -> Result<CheckpointRestoreSafety, RestoreCheckpointError> {
        if cwd.trim().is_empty() {
            return Err(RestoreCheckpointError::NotRepository);
        }
        let cwd_path = PathBuf::from(cwd);
        if !capture::is_work_tree(&cwd_path).await {
            return Err(RestoreCheckpointError::NotRepository);
        }
        self.restore_safety_in_work_tree(thread, &cwd_path).await
    }

    pub(super) async fn restore_safety_in_work_tree(
        &self,
        thread: &ThreadId,
        cwd: &Path,
    ) -> Result<CheckpointRestoreSafety, RestoreCheckpointError> {
        #[cfg(test)]
        self.safety_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // A folder with a private checkpoint git folder shows its diffs but is never restored (shadow.rs).
        if shadow::is_shadowed(cwd) {
            return Err(RestoreCheckpointError::NotRepository);
        }
        if self.pending_run(thread).is_some() {
            return Err(RestoreCheckpointError::Busy(
                "Checkpoint capture is still in progress.".into(),
            ));
        }
        // The list that asks bounds this with the baseline budget.
        let _folder = loop {
            match self.lock_for_viewer(thread, cwd).await {
                Ok(folder) => break folder,
                Err(ahead) => ahead.ended().await,
            }
        };
        let last_restored = self
            .last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .cloned();
        let persisted_restored = match last_restored {
            Some(commit) => Some(commit),
            None => match capture::resolve_commit(cwd, &restored_ref(thread.as_str())).await? {
                Some(commit) => {
                    self.last_restored
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(thread.clone(), commit.clone());
                    Some(commit)
                }
                None => None,
            },
        };
        let baseline = match persisted_restored {
            Some(commit) => Some(commit),
            None => {
                let index = self.index(thread, cwd).await;
                match index
                    .turns
                    .iter()
                    .filter(|t| t.status == "ready" && t.commit.is_some())
                    .max_by_key(|t| t.turn)
                    .and_then(|t| t.commit.clone())
                {
                    Some(commit) => Some(commit),
                    None => capture::resolve_head(cwd).await?,
                }
            }
        };
        let Some(baseline_commit) = baseline else {
            return Ok(CheckpointRestoreSafety {
                external_edit_count: 0,
                external_edit_paths: Vec::new(),
                truncated: false,
            });
        };
        restore::compute_restore_safety(cwd, &baseline_commit).await
    }

    /// Restore `cwd` to `turn`'s recorded checkpoint, capturing the current working tree into the
    /// thread's undo ref first so the person can undo the revert cleanly.
    #[cfg(test)]
    pub async fn restore_checkpoint(
        &self,
        thread: &ThreadId,
        cwd: &str,
        turn: u32,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        self.restore_checkpoint_checked(thread, cwd, cwd, turn, || Ok(()))
            .await
    }

    /// Same as [`Self::restore_checkpoint`], re-checking `check_idle` after acquiring
    /// `(thread_lock, lock_for(cwd))` so concurrent runs or subagents cannot race the restore.
    /// `expected_dir` is the thread's resolved workspace root; `cwd` must equal it or be a
    /// canonical subfolder within it.
    pub async fn restore_checkpoint_checked(
        &self,
        thread: &ThreadId,
        cwd: &str,
        expected_dir: &str,
        turn: u32,
        check_idle: impl Fn() -> Result<(), RestoreCheckpointError>,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        let target_ref = checkpoint_ref(thread.as_str(), turn);
        let missing = || {
            RestoreCheckpointError::MissingCheckpoint(format!(
                "No checkpoint found for turn {turn}."
            ))
        };
        let change = reverts::Change::Revert { target_turn: turn };
        self.restore_ref(
            thread,
            cwd,
            expected_dir,
            &target_ref,
            missing,
            check_idle,
            change,
        )
        .await
    }

    /// Undo the previous checkpoint revert by restoring the pre-revert safety snapshot (and
    /// capturing the current state as the new undo snapshot so undo-of-undo also works).
    #[cfg(test)]
    pub async fn undo_restore(
        &self,
        thread: &ThreadId,
        cwd: &str,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        self.undo_restore_checked(thread, cwd, cwd, || Ok(())).await
    }

    /// Same as [`Self::undo_restore`], re-checking `check_idle` after acquiring locks.
    /// `expected_dir` is the thread's resolved workspace root; `cwd` must equal it or be a
    /// canonical subfolder within it.
    pub async fn undo_restore_checked(
        &self,
        thread: &ThreadId,
        cwd: &str,
        expected_dir: &str,
        check_idle: impl Fn() -> Result<(), RestoreCheckpointError>,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        let target_ref = undo_ref(thread.as_str());
        let missing = || {
            RestoreCheckpointError::MissingUndo(
                "No revert undo snapshot is available for this thread.".into(),
            )
        };
        let change = reverts::Change::Undo;
        self.restore_ref(
            thread,
            cwd,
            expected_dir,
            &target_ref,
            missing,
            check_idle,
            change,
        )
        .await
    }

    // discipline-allow: suppression-reason moved unchanged from checkpoint/mod.rs; the arguments are the call inputs.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn restore_ref(
        &self,
        thread: &ThreadId,
        cwd: &str,
        expected_dir: &str,
        target_ref: &str,
        missing: impl FnOnce() -> RestoreCheckpointError,
        check_idle: impl Fn() -> Result<(), RestoreCheckpointError>,
        change: reverts::Change,
    ) -> Result<RestoredCheckpoint, RestoreCheckpointError> {
        let cwd = PathBuf::from(cwd);
        let expected_root = PathBuf::from(expected_dir);
        // Fail closed before acquiring locks or writing refs if `cwd` is outside `expected_root`
        // or the thread's workspace directory is missing. `restore_worktree_to_commit` enforces
        // the exact same check again right before `git restore` and `git clean -fd`.
        restore::validate_restore_directory_bounded(&cwd, &expected_root).await?;
        // Wait for any pending end-of-turn seal before taking locks (lock order: thread, folder).
        self.wait_for_pending_seal(thread).await;
        let thread_lock = self.thread_lock(thread);
        let _thread_guard = thread_lock.lock().await;

        // Publish the folder-level restoring mark BEFORE `check_idle()` so mutual exclusion with
        // actor run starts (`RunStarted` -> `wait_while_restoring`) has zero race window (R2 P1-1).
        // Run starts already under way in an overlapping folder were marked under the same lock:
        // the restore waits for them (GOAT 1 #3703, v1 `checkpointRestoreReservation.ts:34-41`)
        // before it takes this folder's lock, which such a start may be holding.
        let (done_tx, done_rx) = tokio::sync::watch::channel(false);
        // A folder that stopped answering since the check above refuses (fail closed).
        let restore_key = folder_key(&cwd).await.ok_or_else(|| {
            RestoreCheckpointError::Unsupported(
                "Cannot restore files because this thread's workspace folder is not responding. Rewinding the conversation still works; only files are not restored."
                    .into(),
            )
        })?;
        let starts: Vec<tokio::sync::watch::Receiver<bool>> = {
            let mut restoring = self.restoring.lock().unwrap_or_else(|e| e.into_inner());
            restoring.insert(restore_key.clone(), done_rx);
            self.starting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|(_, folder, _)| overlaps_key(folder.as_deref(), Some(&restore_key)))
                .map(|(_, _, rx)| rx.clone())
                .collect()
        };
        let _restoring_guard = RestoringGuard {
            svc: self,
            key: restore_key,
            done: done_tx,
        };
        for mut start in starts {
            let _ = start.wait_for(|done| *done).await;
        }
        let lock = self.lock_for(&cwd).await;
        let _guard = lock.lock().await;

        // GOAT 1 #3703: the folder claim keeps runs inside this folder, removals and other
        // restores out for the whole rewrite, and refuses while one of them is there.
        let _folder_claim = match self.folder_claim.get() {
            Some(claim) => Some(claim(&cwd).map_err(RestoreCheckpointError::Busy)?),
            None => None,
        };

        // Re-check busy state under both locks to close TOCTOU races (R1 P1-2).
        check_idle()?;

        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .test_restore_pause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some((entered_tx, release_rx)) = pause {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
        }

        // A thread the store deleted (its folder renamed to trash) restores nothing: the work
        // tree is left as it is. A delete after this point still never brings the folder back
        // (the revert markers below are written without creating it).
        if !self.thread_dir(thread).is_dir() {
            return Err(RestoreCheckpointError::ThreadGone);
        }

        if shadow::is_shadowed(&cwd) || !capture::is_work_tree(&cwd).await {
            return Err(RestoreCheckpointError::NotRepository);
        }

        // Resolve the target commit OID before updating `undo_ref` so undo-of-undo works cleanly.
        let Some(target_commit) = capture::resolve_commit(&cwd, target_ref).await? else {
            return Err(missing());
        };

        // Capture the current working tree into an unpublished safety commit, then update `undo`.
        let undo_ref_name = undo_ref(thread.as_str());
        let safety = capture::capture(CaptureInput {
            cwd: &cwd,
            publish_ref: None,
            message_ref: &undo_ref_name,
            previous_checkpoint_ref: None,
            run_id: None,
            start_turn: None,
        })
        .await?;
        restore::update_undo_ref(&cwd, &undo_ref_name, &safety.commit).await?;
        let now_ms = restore::now_unix_ms();
        if let Err(err) = restore::write_rescue_ref(&cwd, &safety.commit, now_ms).await {
            tracing::warn!(
                target: "goat2_host_checkpoint::checkpoint",
                thread = %thread.as_str(),
                error = %err,
                "checkpoint revert rescue ref write failed"
            );
        }
        restore::prune_expired_rescue_refs(&cwd, now_ms).await;

        if let Err(err) =
            restore::restore_worktree_to_commit(&cwd, &expected_root, &target_commit).await
        {
            // Best-effort automatic recovery back to the safety snapshot so a halfway error does
            // not leave a broken tree.
            if let Err(recovery_err) =
                restore::restore_worktree_to_commit(&cwd, &expected_root, &safety.commit).await
            {
                tracing::warn!(
                    target: "goat2_host_checkpoint::checkpoint",
                    thread = %thread.as_str(),
                    error = %recovery_err,
                    "checkpoint restore recovery to safety snapshot also failed"
                );
            }
            return Err(err);
        }

        if let Err(err) =
            restore::update_undo_ref(&cwd, &restored_ref(thread.as_str()), &target_commit).await
        {
            tracing::warn!(
                target: "goat2_host_checkpoint::checkpoint",
                thread = %thread.as_str(),
                error = %err,
                "checkpoint restored baseline ref write failed"
            );
        }
        // A revert replaces what a checkpoint_restore record would bring back: the record goes.
        restore::delete_undo_ref(&cwd, &redo_ref(thread.as_str())).await;
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread.clone(), target_commit.clone());
        self.issued
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.restore_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        // backlog P1.md:318: the markers change in the same restore, after the files did.
        let last_turn = match change {
            reverts::Change::Revert { .. } => self
                .index(thread, &cwd)
                .await
                .turns
                .iter()
                .map(|t| t.turn)
                .max()
                .unwrap_or(0),
            reverts::Change::Undo => 0,
        };
        self.update_reverts(thread, |markers| {
            markers.apply(change, last_turn, restore::now_unix_ms());
            true
        });

        Ok(RestoredCheckpoint {
            commit: target_commit,
            undo_available: true,
        })
    }
}
