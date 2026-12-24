//! A run's start: the baseline checkpoint and its reservation.

use super::*;

impl CheckpointService {
    /// Before a run starts. First this thread's previous end capture is sealed or, past v1's 5 s
    /// budget, cancelled: the seal task is aborted and its reservation marked 'cancelled' (a file
    /// write, no git) before the run starts, so a checkpoint never holds this run's edits (reviews
    /// r2-r4). Then, within what is left of the same budget, the folder this run starts from: the
    /// previous run's own checkpoint when it has one, else a baseline taken now (turn 0 before the
    /// first run); two timeouts in a row on a folder skip this optional baseline (v1
    /// 'captureRunBaseline', CheckpointService.ts:340-377). The run's reservation records that start;
    /// without one its turn has no list. Never fails the run.
    ///
    /// Tests: a run log beside the thread's data (it survives a restart, as the thread log does)
    /// gives the previous run.
    #[cfg(test)]
    pub async fn before_run(&self, thread: &ThreadId, cwd: &str, run_id: &RunId) {
        let log = self.thread_dir(thread).join("test-runs.log");
        let runs = std::fs::read_to_string(&log).unwrap_or_default();
        let previous = runs
            .lines()
            .last()
            .map_or(PreviousRun::None, |id| PreviousRun::Run(RunId::new(id)));
        std::fs::write(&log, format!("{runs}{}\n", run_id.as_str())).expect("test run log");
        self.before_run_with(thread, cwd, run_id, previous).await;
    }

    /// 'previous': the run before this one by the thread's durable log (the actor reads it before
    /// it writes this run's 'run.started'). Only the previous run's own sealed checkpoint, or a
    /// baseline taken at this start, is this run's start: an index that is missing, older than the
    /// refs, or never got the previous run (a host that stopped, a folder misread as no repository)
    /// can never make another run's checkpoint stand in for it (final reviews r3-r5). Only before
    /// the first run may the folder be taken as turn 0, the base of the Thread scope (final
    /// review r2).
    pub async fn before_run_with(
        &self,
        thread: &ThreadId,
        cwd: &str,
        run_id: &RunId,
        previous: PreviousRun,
    ) {
        // Never allow a turn to start concurrently with an in-flight checkpoint restore on the
        // same folder, one inside it or one around it, even if the restore runs longer than the 5 s
        // baseline budget (R2 P1-1); a restore that begins meanwhile waits for this start (#3703).
        let _starting = self.enter_start(cwd).await;
        self.before_run_marked(thread, cwd, run_id, previous).await;
    }

    /// [Self::before_run_with] on its own task, tracked with the end-of-run seals: host shutdown
    /// waits for it (bounded), then stops it at its next await, so none runs after
    /// [Self::shutdown] returns. The start is marked under way in its folder first
    /// ([StartTask::marked]); then `after`, the checkpoint of an earlier start of the same thread
    /// that is still running, is waited for, so one thread's checkpoints run in order.
    pub fn spawn_before_run(
        self: &Arc<Self>,
        thread: &ThreadId,
        cwd: &str,
        run_id: &RunId,
        previous: PreviousRun,
        after: Option<StartTask>,
    ) -> StartTask {
        let (marked_tx, marked) = tokio::sync::oneshot::channel::<()>();
        let (done_tx, done) = tokio::sync::oneshot::channel::<()>();
        let (registered_tx, registered) = tokio::sync::oneshot::channel::<()>();
        let this = Arc::clone(self);
        let (thread, cwd, run_id) = (thread.clone(), cwd.to_owned(), run_id.clone());
        let mut stop_rx = self.stopped.subscribe();
        let task = tokio::spawn(async move {
            // Dropped when the task ends, however it ends: [StartTask::finished] returns then.
            let _done = done_tx;
            if registered.await.is_err() {
                return;
            }
            tokio::select! {
                () = async {
                    let _starting = this.enter_start(&cwd).await;
                    let _ = marked_tx.send(());
                    if let Some(mut earlier) = after {
                        earlier.finished().await;
                    }
                    this.before_run_marked(&thread, &cwd, &run_id, previous).await;
                } => {}
                () = until_stopped(&mut stop_rx) => {}
            }
        });
        let mut task = Some(task);
        {
            let mut state = self.seal_tasks.lock().unwrap_or_else(|e| e.into_inner());
            if !state.closing && !self.fenced() {
                state.tasks.retain(|task| !task.is_finished());
                state.tasks.extend(task.take());
            }
        }
        match task {
            // Shutdown came first: the task never starts (`registered_tx` is dropped).
            Some(task) => task.abort(),
            None => {
                let _ = registered_tx.send(());
            }
        }
        StartTask {
            marked: Some(marked),
            done: Some(done),
        }
    }

    /// The pre-run checkpoint once the start is marked under way in its folder.
    pub(super) async fn before_run_marked(
        &self,
        thread: &ThreadId,
        cwd: &str,
        run_id: &RunId,
        previous: PreviousRun,
    ) {
        self.start_pause_point().await;
        // A stopped service (its host shut down) touches no ref or index of the next host.
        if self.fenced() {
            return;
        }
        // A new run start: an Undo can no longer re-apply a revert it took back (its undo ref goes).
        self.update_reverts(thread, reverts::Reverts::run_started);
        // Preserve any prior rollback undo snapshot into a 30-day rescue ref before deleting the
        // active undo ref so active Undo expires on new turns while the pre-revert tree is never
        // orphaned for git GC.
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        if !cwd.trim().is_empty() {
            let path = Path::new(cwd);
            restore::archive_and_delete_undo_ref(path, &undo_ref(thread.as_str())).await;
            restore::delete_undo_ref(path, &restored_ref(thread.as_str())).await;
            // A checkpoint restore's redo record cannot bring back files over the new turn's edits.
            restore::delete_undo_ref(path, &redo_ref(thread.as_str())).await;
        }
        let start = self.settle_and_baseline(thread, cwd, &previous).await;
        // The run's turn is reserved as it starts (a file write, no git): a run that never reaches
        // its end capture (a host restart settles it, the engine refuses its start) still owns its
        // turn and reads unavailable, never an earlier run's (final review r1).
        if self
            .not_repositories
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(Path::new(cwd))
        {
            return;
        }
        self.update_index(thread, |index| {
            if index
                .turns
                .iter()
                .any(|t| t.run_id.as_ref() == Some(run_id))
            {
                return;
            }
            let turn = index.last_turn().map_or(1, |t| t + 1);
            index.upsert(IndexTurn {
                reserved_at: Some(now()),
                start,
                ..IndexTurn::unavailable(turn, run_id, "running")
            });
        });
    }

    /// Settles the previous seal, then finds or takes this run's start; its turn number, if any.
    pub(super) async fn settle_and_baseline(
        &self,
        thread: &ThreadId,
        cwd: &str,
        previous: &PreviousRun,
    ) -> Option<u32> {
        let cwd = PathBuf::from(cwd);
        let budget = *self
            .baseline_budget
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let deadline = tokio::time::Instant::now() + budget;
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .map(|p| (p.run_id.clone(), p.sealed.subscribe(), p.abort.clone()));
        if let Some((run_id, mut sealed, abort)) = pending
            && tokio::time::timeout_at(deadline, sealed.wait_for(|d| *d))
                .await
                .is_err()
        {
            tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), "checkpoint capture still running at the next run's start; cancelled");
            abort.abort();
            self.update_index(thread, |index| {
                for entry in &mut index.turns {
                    if entry.run_id.as_ref() == Some(&run_id) && entry.status == "pending" {
                        entry.status = "cancelled".into();
                    }
                }
            });
            self.finish_seal(thread, &run_id);
            self.count_baseline_timeout(&cwd, true);
            return None;
        }
        let timeouts = *self
            .baseline_timeouts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cwd)
            .unwrap_or(&0);
        // Repeated timeouts skip only a new baseline capture; the previous run's own checkpoint is
        // still found and reused (v1 looks for the existing checkpoint before its skip check,
        // CheckpointService.ts:304-321; final review r6).
        let fresh = timeouts < BASELINE_TIMEOUTS_BEFORE_SKIP;
        let (captured, start) = match tokio::time::timeout_at(
            deadline,
            self.baseline(thread, &cwd, previous, fresh),
        )
        .await
        {
            Err(_) => {
                tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), "checkpoint baseline timed out; starting without a baseline");
                (Some(true), None)
            }
            Ok(done) => done,
        };
        if let Some(timed_out) = captured {
            self.count_baseline_timeout(&cwd, timed_out);
        }
        start
    }

    pub(super) fn count_baseline_timeout(&self, cwd: &Path, timed_out: bool) {
        let mut map = self
            .baseline_timeouts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if timed_out {
            *map.entry(cwd.to_path_buf()).or_default() += 1;
        } else {
            map.remove(cwd);
        }
    }

    /// The seal of 'run_id' is over in this host: readers stop waiting for it, and a list read it
    /// crossed reads again. What it left (a ref, or a reservation marked as not taken) is on disk
    /// before this runs.
    pub(super) fn finish_seal(&self, thread: &ThreadId, run_id: &RunId) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = pending.get(thread).filter(|p| p.run_id == *run_id) {
            p.sealed.send_replace(true);
            pending.remove(thread);
        }
        let mut ended = self.seals_ended.lock().unwrap_or_else(|e| e.into_inner());
        *ended.entry(thread.clone()).or_default() += 1;
    }

    /// The start of the coming run: (whether a capture ran and git timed out in it, the start's
    /// turn number). 'fresh': whether a new baseline may be captured.
    pub(super) async fn baseline(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        previous: &PreviousRun,
        fresh: bool,
    ) -> (Option<bool>, Option<u32>) {
        if !self.note_work_tree(cwd).await {
            return (None, None);
        }
        let thread_lock = self.thread_lock(thread);
        let _thread_guard = thread_lock.lock().await;
        let lock = self.lock_for(cwd).await;
        let _guard = lock.lock().await;
        // Starting a new run invalidates any prior rollback undo snapshot so clicking Undo later
        // cannot silently overwrite the new turn's edits, while keeping the commit in a rescue ref.
        restore::archive_and_delete_undo_ref(cwd, &undo_ref(thread.as_str())).await;
        restore::delete_undo_ref(cwd, &restored_ref(thread.as_str())).await;
        restore::delete_undo_ref(cwd, &redo_ref(thread.as_str())).await;
        self.live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        // The refs are written into the file first (under the thread lock, as the seal does), so the
        // reservation this run takes next comes after every turn another run holds: a stale index
        // never gives a new run a number an older run's ref already has (final review r3).
        let index = self.index(thread, cwd).await;
        self.persist_merged(thread, &index);
        let reusable = match previous {
            // The previous run's own checkpoint (found by its run trailer, so also after the index
            // was lost) is the folder it left; a run without one (cancelled, failed, stopped, never
            // reserved) leaves the folder unknown and a baseline is taken now.
            PreviousRun::Run(prev) => index
                .turns
                .iter()
                .find(|t| t.run_id.as_ref() == Some(prev) && t.commit.is_some())
                .map(|t| t.turn),
            // Before the first run: the thread's own turn 0, when an earlier start already took it.
            PreviousRun::None => index
                .turns
                .iter()
                .find(|t| t.turn == 0 && t.run_id.is_none() && t.commit.is_some())
                .map(|t| t.turn),
            PreviousRun::Unreadable => None,
        };
        if let Some(turn) = reusable
            && matches!(
                capture::resolve_commit(cwd, &checkpoint_ref(thread.as_str(), turn)).await,
                Ok(Some(_))
            )
        {
            return (None, Some(turn));
        }
        if !fresh {
            tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), "checkpoint baseline skipped after repeated capture timeouts");
            return (None, None);
        }
        // A fresh number past every turn (a reserved turn is never filled in later; a ref already
        // there is another start). Turn 0 is the folder before the thread's first run only; a later
        // run's baseline in a thread that has none (its folder became a repository later, or the
        // first baseline failed) takes a later number, so the Thread scope stays unavailable instead
        // of starting late.
        let first = *previous == PreviousRun::None;
        let target = match index.last_turn() {
            None if first => 0,
            None => 1,
            Some(last) => last + 1,
        };
        let name = checkpoint_ref(thread.as_str(), target);
        let captured = capture::capture(CaptureInput {
            cwd,
            publish_ref: Some(&name),
            message_ref: &name,
            previous_checkpoint_ref: None,
            run_id: None,
            start_turn: None,
        })
        .await;
        let timed_out = matches!(&captured, Err(e) if e.is_timeout());
        let (status, commit, error_reason) = match captured {
            Ok(c) => ("ready", Some(c.commit), None),
            Err(CaptureError::Unsupported(_)) => ("missing", None, Some("unsupported".to_owned())),
            Err(e) => {
                let reason = if timed_out {
                    "timeout"
                } else {
                    classify_checkpoint_error(&e.to_string())
                };
                tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), reason = %reason, error = %e, "checkpoint baseline capture failed; starting without a baseline");
                ("error", None, Some(reason.to_owned()))
            }
        };
        let start = commit.is_some().then_some(target);
        self.update_index(thread, |file| {
            // Never over a run's reservation: the baseline only fills a number no run holds.
            if file
                .turns
                .iter()
                .any(|t| t.turn == target && t.run_id.is_some())
            {
                return;
            }
            file.upsert(IndexTurn {
                turn: target,
                run_id: None,
                status: status.into(),
                commit,
                captured_at: now(),
                reserved_at: None,
                start: None,
                files: None,
                files_ws: None,
                binary_stats: false,
                local_commits: None,
                totals: None,
                error_reason,
            })
        });
        (Some(timed_out), start)
    }
}
