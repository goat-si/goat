//! A run's end: sealing the turn checkpoint and recording its file list.

use super::*;

impl CheckpointService {
    /// When a run that reached the engine ends: reserve its turn number in the thread's index
    /// (a `pending` entry, written before this returns: the number and the run's identity survive
    /// a restart, review r4), then seal the folder as that turn on its own task and return (the
    /// actor, the run permit and a child's report never wait for git or a folder lock; review r1).
    /// The seal (private index, tree, commit, create-only ref) is followed by the file lists.
    pub fn after_run(self: &Arc<Self>, thread: &ThreadId, cwd: &str, run_id: &RunId) {
        // A host that is shutting down starts no seal: its reservation (if any) stays `pending`,
        // which the next host reads like the end of a host that died mid-run.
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
        // A run without a reservation (none was written at its start) has no known start.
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
        // The seal waits until both its pending entry and its shutdown-tracking entry are in place
        // (review r6 + R2: if shutdown won the race, `registered_tx` is dropped and the seal exits
        // without touching any lock, ref or file).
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
            // If shutdown aborts this follow-up task directly (after SEAL_STOP_WAIT), abort the
            // inner seal too instead of detaching it.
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
            // A cancelled seal is finished by before_run, which marks its reservation.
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
            // Shutdown won the race between the entry check and registration: drop `registered_tx`
            // so `seal` never starts, abort both handles, and clear our `pending` entry.
            drop(registered_tx);
            if let Some(task) = follow_up {
                task.abort();
            }
            seal_abort.abort();
            self.finish_seal(thread, run_id);
        }
    }

    /// Whether the folder is a git work tree, remembered for after_run. Only git's own answer is
    /// remembered: a git that failed to run says nothing about the folder (final review r5).
    pub(super) async fn note_work_tree(&self, cwd: &Path) -> bool {
        self.work_tree_answer(cwd).await.unwrap_or(false)
    }

    /// Git's answer to whether the folder is a work tree, remembered; 'None' when git did not
    /// answer (nothing is remembered then).
    pub(super) async fn work_tree_answer(&self, cwd: &Path) -> Option<bool> {
        let mut repo = capture::work_tree_answer(cwd).await?;
        if repo {
            // A folder that became a repository is checkpointed in it from now on.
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

    /// The seal: the folder as the reserved turn with a create-only ref; if another run's ref
    /// holds that number (an index older than the refs), the next free number is reserved instead.
    pub(super) async fn seal_turn_end(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        run_id: &RunId,
        reserved: u32,
        start: Option<u32>,
    ) -> Option<Sealed> {
        // Every side effect below (work tree capture, ref publish or delete, index writes) is
        // fenced: a seal whose host shut down or lost its store stops here (R1 P1).
        if self.fenced() {
            return None;
        }
        match self.work_tree_answer(cwd).await {
            Some(true) => {}
            // Git's own answer: the folder is no repository, so the run has no turn.
            Some(false) => {
                self.update_index(thread, |index| {
                    index
                        .turns
                        .retain(|t| !(t.run_id.as_ref() == Some(run_id) && t.status == "pending"))
                });
                return None;
            }
            // Git did not answer: the run keeps its turn, which reads unavailable (review r6).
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
        // Persist the refs into the file and take a number past every turn another run holds, before
        // anything is captured: an index older than the refs (a host that died between a ref and its
        // file write) never puts this run below or beside an older one (review r5).
        let merged = self.index(thread, cwd).await;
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
            // Entries written to the file since the merge (none while this seal holds the thread
            // lock and the run order holds) are kept.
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
        // The turn is compared with the folder it started from, wherever its number moves.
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
            self.last_restored
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(thread);
            restore::delete_undo_ref(cwd, &restored_ref(thread.as_str())).await;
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
        // A pull or rebase can change thousands of files the turn did not write. Both whitespace
        // settings are kept, so the default list (whitespace ignored) needs no diff. A turn whose
        // start is unknown keeps no list.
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
