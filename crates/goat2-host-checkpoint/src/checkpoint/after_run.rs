//! A run's end: sealing the turn checkpoint and recording its file list.

use super::*;

impl CheckpointService {
    /// Persist the pending turn before returning. Seal and list files off the actor so Git
    /// and folder locks never delay permit release or a child's report.
    pub fn after_run(self: &Arc<Self>, thread: &ThreadId, cwd: &str, run_id: &RunId) {
        // Shutdown leaves the reservation pending for restart recovery.
        if self.closing.load(std::sync::atomic::Ordering::SeqCst) || self.fenced() {
            tracing::info!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), "run ended during shutdown; no checkpoint seal");
            return;
        }
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        if self
            .not_repositories
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(Path::new(cwd))
        {
            return;
        }
        let (turn, start) = self.update_index(thread, |index| {
            if let Some(entry) = index
                .turns
                .iter_mut()
                .find(|t| t.run_id.as_ref() == Some(run_id) && t.commit.is_none())
            {
                entry.status = "pending".into();
                return (entry.turn, entry.start);
            }
            let turn = index.last_turn().map_or(1, |t| t + 1);
            index.upsert(IndexTurn {
                reserved_at: Some(now()),
                ..IndexTurn::unavailable(turn, run_id, "pending")
            });
            (turn, None)
        });
        let (sealed_tx, _) = tokio::sync::watch::channel(false);
        let cwd = PathBuf::from(cwd);
        // Wait for shutdown tracking and the pending entry. A dropped sender cancels the seal.
        let (registered_tx, registered) = tokio::sync::oneshot::channel::<()>();
        let seal = {
            let this = self.clone();
            let (thread, cwd, run_id) = (thread.clone(), cwd.clone(), run_id.clone());
            tokio::spawn(async move {
                if registered.await.is_err() {
                    return None;
                }
                // Viewers look for this seal by the folder's resolved path, whatever path names it.
                if let Some(key) = folder_key(&cwd).await {
                    let mut pending = this.pending.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(seal) = pending.get_mut(&thread).filter(|p| p.run_id == run_id) {
                        seal.folder = key;
                    }
                }
                let thread_lock = this.thread_lock(&thread);
                let _thread_guard = thread_lock.lock().await;
                let lock = this.lock_for(&cwd).await;
                let _guard = lock.lock().await;
                this.seal_pause_point().await;
                this.seal_turn_end(&thread, &cwd, &run_id, turn, start)
                    .await
            })
        };
        let seal_abort = seal.abort_handle();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                thread.clone(),
                Pending {
                    run_id: run_id.clone(),
                    folder: cwd.clone(),
                    sealed: sealed_tx,
                    abort: seal_abort.clone(),
                },
            );
        let this = self.clone();
        let (follow_thread, follow_run_id) = (thread.clone(), run_id.clone());
        let mut stop_rx = self.stopped.subscribe();
        let follow_up = tokio::spawn(async move {
            // Aborting the follow-up must also abort its seal.
            let _abort_seal = AbortOnDrop(seal.abort_handle());
            let mut seal = seal;
            let sealed = tokio::select! {
                sealed = &mut seal => sealed,
                () = until_stopped(&mut stop_rx) => {
                    // Host shutdown ran out of time: the seal is cancelled and awaited here, so
                    // shutdown knows it is over once this task ends.
                    seal.abort();
                    let _ = seal.await;
                    return;
                }
            };
            // The next start marks a cancelled seal's reservation.
            if matches!(&sealed, Err(e) if e.is_cancelled()) {
                return;
            }
            if sealed.is_err() {
                this.mark_reservation(&follow_thread, &follow_run_id, "error");
            }
            this.finish_seal(&follow_thread, &follow_run_id);
            if let Ok(Some(sealed)) = sealed {
                if this.fenced() {
                    return;
                }
                tokio::select! {
                    () = async {
                        let thread_lock = this.thread_lock(&follow_thread);
                        let _thread_guard = thread_lock.lock().await;
                        this.list_turn_files(&follow_thread, &cwd, &follow_run_id, sealed).await;
                    } => {}
                    () = until_stopped(&mut stop_rx) => {}
                }
            }
        });
        let mut follow_up = Some(follow_up);
        let registered = {
            let mut state = self.seal_tasks.lock().unwrap_or_else(|e| e.into_inner());
            if state.closing || self.fenced() {
                false
            } else {
                state.tasks.retain(|task| !task.is_finished());
                if let Some(task) = follow_up.take() {
                    state.tasks.push(task);
                }
                true
            }
        };
        if registered {
            let _ = registered_tx.send(());
        } else {
            drop(registered_tx);
            if let Some(task) = follow_up {
                task.abort();
            }
            seal_abort.abort();
            self.finish_seal(thread, run_id);
        }
    }

    /// Cache only definitive worktree answers from Git.
    pub(super) async fn note_work_tree(&self, cwd: &Path) -> bool {
        self.work_tree_answer(cwd).await.unwrap_or(false)
    }

    /// Return `None` on probe failure without caching it.
    pub(super) async fn work_tree_answer(&self, cwd: &Path) -> Option<bool> {
        let mut repo = capture::work_tree_answer(cwd).await?;
        if repo {
            shadow::detach(cwd);
        } else {
            repo = shadow::ensure(&self.data_dir, cwd).await;
        }
        let mut set = self
            .not_repositories
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if repo {
            set.remove(cwd);
        } else {
            set.insert(cwd.to_path_buf());
        }
        Some(repo)
    }

    pub(super) fn mark_reservation(&self, thread: &ThreadId, run_id: &RunId, status: &str) {
        self.mark_reservation_with_reason(thread, run_id, status, None);
    }

    pub(super) fn mark_reservation_with_reason(
        &self,
        thread: &ThreadId,
        run_id: &RunId,
        status: &str,
        error_reason: Option<&str>,
    ) {
        self.update_index(thread, |index| {
            for entry in &mut index.turns {
                if entry.run_id.as_ref() == Some(run_id) && entry.status == "pending" {
                    entry.status = status.into();
                    if let Some(reason) = error_reason {
                        entry.error_reason = Some(reason.into());
                    }
                }
            }
        });
    }

    /// Publish create-only, reserving a new number if another run already owns the ref.
    pub(super) async fn seal_turn_end(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        run_id: &RunId,
        reserved: u32,
        start: Option<u32>,
    ) -> Option<Sealed> {
        // Fence all side effects against shutdown or loss of the host store.
        if self.fenced() {
            return None;
        }
        match self.work_tree_answer(cwd).await {
            Some(true) => {}
            Some(false) => {
                self.update_index(thread, |index| {
                    index
                        .turns
                        .retain(|t| !(t.run_id.as_ref() == Some(run_id) && t.status == "pending"))
                });
                return None;
            }
            // A failed probe leaves the turn unavailable.
            None => {
                tracing::warn!(
                    target: "goat2_host_checkpoint::checkpoint",
                    thread = %thread.as_str(),
                    run_id = %run_id.as_str(),
                    reason = "timeout",
                    "checkpoint seal could not inspect git work tree (git did not answer)"
                );
                self.mark_reservation_with_reason(thread, run_id, "error", Some("timeout"));
                return None;
            }
        }
        if self.fenced() {
            return None;
        }
        // Reconcile refs before capture so a stale index cannot reuse an older turn number.
        let (merged, reverts, _) = self.index_with_reverts(thread, cwd).await;
        let highest_other = merged
            .turns
            .iter()
            .filter(|t| t.run_id.as_ref() != Some(run_id))
            .map(|t| t.turn)
            .max()
            .unwrap_or(0);
        let mut turn = reserved.max(highest_other + 1);
        self.update_index(thread, |index| {
            let reserved_at = index
                .turns
                .iter()
                .find(|t| t.run_id.as_ref() == Some(run_id))
                .and_then(|t| t.reserved_at.clone())
                .or_else(|| Some(now()));
            let mut turns: Vec<IndexTurn> = merged
                .turns
                .iter()
                .filter(|t| t.run_id.as_ref() != Some(run_id))
                .cloned()
                .collect();
            for entry in &index.turns {
                if entry.run_id.as_ref() != Some(run_id)
                    && !turns
                        .iter()
                        .any(|t| t.turn == entry.turn && t.run_id == entry.run_id)
                {
                    turns.push(entry.clone());
                }
            }
            turns.push(IndexTurn {
                reserved_at,
                start,
                ..IndexTurn::unavailable(turn, run_id, "pending")
            });
            turns.sort_by_key(|t| t.turn);
            index.turns = turns;
        });
        let mut captured = None;
        let previous = start.map(|s| checkpoint_ref(thread.as_str(), s));
        for _ in 0..3 {
            if self.fenced() {
                return None;
            }
            let name = checkpoint_ref(thread.as_str(), turn);
            let result = capture::capture(CaptureInput {
                cwd,
                publish_ref: Some(&name),
                message_ref: &name,
                previous_checkpoint_ref: previous.as_deref(),
                run_id: Some(run_id.as_str()),
                start_turn: start,
            })
            .await;
            if let Err(CaptureError::RefExists(..)) = &result
                && matches!(capture::resolve_commit(cwd, &name).await, Ok(Some(_)))
            {
                let merged = self.index(thread, cwd).await;
                let next = merged
                    .turns
                    .iter()
                    .filter(|t| t.run_id.as_ref() != Some(run_id))
                    .map(|t| t.turn)
                    .max()
                    .map_or(1, |t| t + 1)
                    .max(turn + 1);
                self.update_index(thread, |index| {
                    let reserved_at = index
                        .turns
                        .iter()
                        .find(|t| t.run_id.as_ref() == Some(run_id))
                        .and_then(|t| t.reserved_at.clone());
                    index.turns.retain(|t| t.run_id.as_ref() != Some(run_id));
                    index.upsert(IndexTurn {
                        reserved_at,
                        start,
                        ..IndexTurn::unavailable(next, run_id, "pending")
                    });
                });
                turn = next;
                continue;
            }
            captured = Some(result);
            break;
        }
        let (status, error_reason, sealed) = match captured {
            Some(Ok(c)) => (
                "ready",
                None,
                Some(Sealed {
                    commit: c.commit,
                    start,
                }),
            ),
            Some(Err(CaptureError::Unsupported(_))) => {
                ("missing", Some("unsupported".to_owned()), None)
            }
            Some(Err(e)) => {
                let reason = classify_checkpoint_error(&e.to_string()).to_owned();
                tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), reason = %reason, error = %e, "checkpoint capture failed");
                ("error", Some(reason), None)
            }
            None => {
                tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), "checkpoint refs kept moving; capture given up");
                ("error", Some("capture_failed".to_owned()), None)
            }
        };
        if sealed.is_some() {
            if self.fenced() {
                return None;
            }
            self.count_baseline_timeout(cwd, false);
            let had_restored = self
                .last_restored
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(thread)
                .is_some();
            if had_restored || reverts.restored {
                restore::delete_undo_ref(cwd, &restored_ref(thread.as_str())).await;
            }
        }
        let commit = sealed.as_ref().map(|s| s.commit.clone());
        self.update_index(thread, |index| {
            let reserved_at = index
                .turns
                .iter()
                .find(|t| t.run_id.as_ref() == Some(run_id))
                .and_then(|t| t.reserved_at.clone());
            index.turns.retain(|t| t.run_id.as_ref() != Some(run_id));
            index.upsert(IndexTurn {
                commit,
                reserved_at,
                start,
                error_reason: error_reason.clone(),
                ..IndexTurn::unavailable(turn, run_id, status)
            });
        });
        sealed
    }

    /// The sealed turn's file lists (both whitespace settings) into the index.
    pub(super) async fn list_turn_files(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        run_id: &RunId,
        sealed: Sealed,
    ) {
        let mut files = None;
        let mut files_ws = None;
        let mut totals_all = None;
        let mut local_commits = None;
        // Exclude imports and cache both whitespace modes only for known starts.
        if let Some(start) = sealed.start
            && let previous = checkpoint_ref(thread.as_str(), start)
            && let Ok(Some(from)) = capture::resolve_commit(cwd, &previous).await
        {
            match commit_cache::TurnCommits::read(cwd, &from, &sealed.commit).await {
                Ok(commits) => local_commits = Some(commits),
                Err(e) => {
                    tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), error = %e, "turn commit list capture failed")
                }
            }
            for ignore_whitespace in [false, true] {
                match turn_files(cwd, &previous, &sealed.commit, ignore_whitespace).await {
                    Ok(list) => {
                        if !ignore_whitespace {
                            totals_all = Some(totals(&list));
                        }
                        if list.len() <= INDEX_FILES_MAX {
                            if ignore_whitespace {
                                files_ws = Some(list);
                            } else {
                                files = Some(list);
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), error = %e, "checkpoint file list failed")
                    }
                }
            }
        }
        self.update_index(thread, |index| {
            if let Some(entry) = index.turns.iter_mut().find(|t| {
                t.run_id.as_ref() == Some(run_id) && t.commit.as_deref() == Some(&sealed.commit)
            }) {
                entry.files = files;
                entry.files_ws = files_ws;
                entry.binary_stats = true;
                if local_commits.is_some() {
                    entry.local_commits = local_commits;
                }
                entry.totals = totals_all;
            }
        });
    }
}
