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

    /// Read `previous` from the durable log before `run.started`. Only that run's sealed
    /// checkpoint or a fresh baseline can anchor this run. Reserve turn zero for the first.
    pub async fn before_run_with(
        &self,
        thread: &ThreadId,
        cwd: &str,
        run_id: &RunId,
        previous: PreviousRun,
    ) {
        // Overlapping starts and restores exclude each other even beyond the baseline budget.
        let _starting = self.enter_start(cwd).await;
        self.before_run_marked(thread, cwd, run_id, previous).await;
    }

    /// Mark the start before waiting for earlier starts in this thread. Shutdown tracks
    /// and drains these tasks alongside seals.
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
        self.update_reverts(thread, reverts::Reverts::run_started);
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        let start = self.settle_and_baseline(thread, cwd, &previous).await;
        // Reserve now so even an interrupted run owns its turn and cannot show an older one.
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
            if !cwd.as_os_str().is_empty()
                && !self
                    .not_repositories
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&cwd)
            {
                restore::cleanup_thread_revert_refs(
                    &cwd,
                    &undo_ref(thread.as_str()),
                    &restored_ref(thread.as_str()),
                    &redo_ref(thread.as_str()),
                )
                .await;
            }
            return None;
        }
        let timeouts = *self
            .baseline_timeouts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cwd)
            .unwrap_or(&0);
        // Repeated timeouts skip fresh captures only. Reuse a sealed predecessor if possible.
        let fresh = timeouts < BASELINE_TIMEOUTS_BEFORE_SKIP;
        let (captured, start) = match tokio::time::timeout_at(
            deadline,
            self.baseline(thread, &cwd, previous, fresh),
        )
        .await
        {
            Err(_) => {
                tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), "checkpoint baseline timed out; starting without a baseline");
                if !cwd.as_os_str().is_empty()
                    && !self
                        .not_repositories
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .contains(&cwd)
                {
                    restore::cleanup_thread_revert_refs(
                        &cwd,
                        &undo_ref(thread.as_str()),
                        &restored_ref(thread.as_str()),
                        &redo_ref(thread.as_str()),
                    )
                    .await;
                }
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

    /// Signal readers only after persisting the ref or reservation status. Retry overlapping reads.
    pub(super) fn finish_seal(&self, thread: &ThreadId, run_id: &RunId) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = pending.get(thread).filter(|p| p.run_id == *run_id) {
            p.sealed.send_replace(true);
            pending.remove(thread);
        }
        let mut ended = self.seals_ended.lock().unwrap_or_else(|e| e.into_inner());
        *ended.entry(thread.clone()).or_default() += 1;
    }

    /// Returns the Git timeout flag and start turn. `fresh` permits a new capture.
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
        self.live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.last_restored
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        // Merge refs and any undo/restored/redo refs in a single `for-each-ref` call.
        let (index, reverts, ref_turns) = self.index_with_reverts(thread, cwd).await;
        if !reverts.is_empty() {
            let u = undo_ref(thread.as_str());
            let r = restored_ref(thread.as_str());
            let d = redo_ref(thread.as_str());
            restore::cleanup_present_revert_refs(
                cwd,
                &u,
                reverts.undo.as_deref(),
                reverts.restored.then_some(r.as_str()),
                reverts.redo.then_some(d.as_str()),
            )
            .await;
        }
        self.persist_merged(thread, &index);
        let reusable = match previous {
            // Match the run trailer even after index loss. Otherwise capture a fresh baseline.
            PreviousRun::Run(prev) => index
                .turns
                .iter()
                .find(|t| t.run_id.as_ref() == Some(prev) && t.commit.is_some())
                .map(|t| t.turn),
            PreviousRun::None => index
                .turns
                .iter()
                .find(|t| t.turn == 0 && t.run_id.is_none() && t.commit.is_some())
                .map(|t| t.turn),
            PreviousRun::Unreadable => None,
        };
        if let Some(turn) = reusable
            && ref_turns.contains(&turn)
        {
            return (None, Some(turn));
        }
        if !fresh {
            tracing::warn!(target: "goat2_host_checkpoint::checkpoint", thread = %thread.as_str(), "checkpoint baseline skipped after repeated capture timeouts");
            return (None, None);
        }
        // Never fill a reserved turn. A late baseline must leave turn zero missing so the
        // Thread scope cannot silently omit earlier changes.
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

#[cfg(test)]
mod before_run_perf_tests {
    use super::*;
    use crate::checkpoint::tests::{Fixture, write};

    #[tokio::test]
    async fn before_run_eliminates_duplicate_and_unnecessary_undo_git_spawns() {
        let fx = Fixture::new();

        let before_t0 = git_probe::started(&fx.repo).len();
        fx.svc
            .before_run(&fx.thread, fx.cwd(), &RunId::new("run-1"))
            .await;
        let t0_spawns = &git_probe::started(&fx.repo)[before_t0..];
        assert!(
            !t0_spawns.iter().any(|s| s.contains("update-ref -d")),
            "clean Turn 0 must not spawn unconditional undo/restored/redo deletes: {t0_spawns:?}"
        );
        assert!(
            t0_spawns.len() <= 10,
            "clean Turn 0 spawned too many git processes ({}): {t0_spawns:?}",
            t0_spawns.len()
        );
        write(&fx.repo, "a.txt", "turn1\n");
        fx.svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-1"));
        fx.settle().await;

        let before_t2 = git_probe::started(&fx.repo).len();
        fx.svc
            .before_run(&fx.thread, fx.cwd(), &RunId::new("run-2"))
            .await;
        let t2_spawns = &git_probe::started(&fx.repo)[before_t2..];
        assert!(
            !t2_spawns.iter().any(|s| s.contains("update-ref -d")),
            "Turn 2 without revert must not spawn undo/restored/redo deletes: {t2_spawns:?}"
        );
        assert!(
            t2_spawns.len() <= 2,
            "Turn 2 with reusable checkpoint must use at most 2 git spawns (got {}): {t2_spawns:?}",
            t2_spawns.len()
        );

        write(&fx.repo, "a.txt", "turn2\n");
        fx.svc.after_run(&fx.thread, fx.cwd(), &RunId::new("run-2"));
        fx.settle().await;
        let restored = fx
            .svc
            .restore_checkpoint(&fx.thread, fx.cwd(), 0)
            .await
            .expect("restore turn 0");
        assert!(restored.undo_available);
        assert_eq!(
            std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
            "one\ntwo\nthree\n"
        );
    }
}
