//! Service construction, host wiring, shutdown, test pause points and the per-folder locks.

use super::*;

impl CheckpointService {
    pub fn new(data_dir: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            data_dir: data_dir.into(),
            locks: Mutex::new(HashMap::new()),
            thread_locks: Mutex::new(HashMap::new()),
            baseline_timeouts: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            seal_seq: std::sync::atomic::AtomicU64::new(0),
            index_locks: Mutex::new(HashMap::new()),
            not_repositories: Mutex::new(std::collections::HashSet::new()),
            issued: Mutex::new(HashMap::new()),
            patch_permits: tokio::sync::Semaphore::new(4),
            baseline_budget: std::sync::Mutex::new(INITIAL_BASELINE_BUDGET),
            live_snapshots: Mutex::new(HashMap::new()),
            live_inflight: Mutex::new(HashMap::new()),
            run_lists: Coalescer::default(),
            run_list_places: Arc::new(tokio::sync::Semaphore::new(RUN_LISTS_AT_ONCE)),
            viewer_turns: Mutex::new(HashMap::new()),
            last_restored: Mutex::new(HashMap::new()),
            restoring: Mutex::new(HashMap::new()),
            starting: Mutex::new(Vec::new()),
            next_start: std::sync::atomic::AtomicU64::new(1),
            reverts_warned: Mutex::new(std::collections::HashSet::new()),
            folder_claim: std::sync::OnceLock::new(),
            linked_pull_requests: std::sync::OnceLock::new(),
            thread_gate: std::sync::OnceLock::new(),
            host_alive: std::sync::OnceLock::new(),
            seal_tasks: Mutex::new(SealTasks::default()),
            closing: std::sync::atomic::AtomicBool::new(false),
            stopped: tokio::sync::watch::Sender::new(false),
            seal_shutdown_wait: Mutex::new(SEAL_SHUTDOWN_WAIT),
            #[cfg(any(test, feature = "test-support"))]
            test_seal_pause: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            test_mark_pause: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            test_start_pause: Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            test_restore_pause: Mutex::new(None),
            #[cfg(test)]
            live_capture_count: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            live_waiter_count: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            safety_count: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            write_hook: Mutex::new(None),
        })
    }

    /// Sets the claim file restores take (once, at host start).
    pub fn set_folder_claim(&self, claim: FolderClaim) {
        let _ = self.folder_claim.set(claim);
    }

    /// Sets where the `pr` scope reads a thread's linked pull requests (once, at host start).
    pub fn set_linked_pull_requests(&self, linked: LinkedPullRequests) {
        let _ = self.linked_pull_requests.set(linked);
    }

    /// Sets the thread store's write gate (once, at host start).
    pub fn set_thread_write_gate(&self, gate: ThreadWriteGate) {
        let _ = self.thread_gate.set(gate);
    }

    /// Sets the host's store probe (once, at host start); see [HostAlive].
    pub fn set_host_alive(&self, alive: HostAlive) {
        let _ = self.host_alive.set(alive);
    }

    /// Whether this service must not touch a work tree, ref or thread folder any more: its
    /// shutdown stopped it, or its host's store is gone.
    pub(super) fn fenced(&self) -> bool {
        *self.stopped.borrow() || self.host_alive.get().is_some_and(|alive| !alive())
    }

    /// Host shutdown (GOAT 1 EffectWorkerDaemon interrupts its scoped effects on shutdown): no new
    /// end-of-run seal or spawned pre-run checkpoint ([Self::spawn_before_run]) starts; the ones in
    /// flight get [SEAL_SHUTDOWN_WAIT] to finish, then are
    /// stopped (fenced before their next side effect and cancelled) and awaited. When this
    /// returns no seal of this service runs any more, so the host may let its store go and the
    /// next host owns the folders, refs and index files alone.
    pub async fn shutdown(&self) {
        let wait = *self
            .seal_shutdown_wait
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let mut batch = {
                let mut state = self.seal_tasks.lock().unwrap_or_else(|e| e.into_inner());
                state.closing = true;
                self.closing
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                std::mem::take(&mut state.tasks)
            };
            if batch.is_empty() {
                break;
            }
            while let Some(mut task) = batch.pop() {
                if !*self.stopped.borrow() {
                    if tokio::time::timeout_at(deadline, &mut task).await.is_ok() {
                        continue;
                    }
                    tracing::warn!(
                        target: "goat2_host_checkpoint::checkpoint",
                        "end-of-run checkpoint seals still running at shutdown; stopping them"
                    );
                    self.stopped.send_replace(true);
                }
                // Stopped: the task ends at its next await (its seal is cancelled and awaited).
                if tokio::time::timeout(SEAL_STOP_WAIT, &mut task)
                    .await
                    .is_err()
                {
                    task.abort();
                    tracing::warn!(target: "goat2_host_checkpoint::checkpoint", "a stopped checkpoint seal did not end in time; aborted");
                }
            }
        }
        self.stopped.send_replace(true);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_seal_shutdown_wait_for_test(&self, wait: Duration) {
        *self
            .seal_shutdown_wait
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = wait;
    }

    /// Holds the next seal after it took its locks, before any side effect: answers (entered,
    /// release).
    #[cfg(any(test, feature = "test-support"))]
    pub fn arm_seal_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .test_seal_pause
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    pub(super) async fn seal_pause_point(&self) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .test_seal_pause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some((entered, release)) = pause {
                let _ = entered.send(());
                let _ = release.await;
            }
        }
    }

    /// Holds the next run start right after it marked the start under way, before the revert Undo
    /// is invalidated and the undo refs are archived: answers (entered, release).
    #[cfg(any(test, feature = "test-support"))]
    pub fn arm_start_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .test_start_pause
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    /// Holds the next run start before it marks the start under way in its folder: answers
    /// (entered, release).
    #[cfg(any(test, feature = "test-support"))]
    pub fn arm_mark_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .test_mark_pause
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    pub(super) async fn mark_pause_point(&self) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .test_mark_pause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some((entered, release)) = pause {
                let _ = entered.send(());
                let _ = release.await;
            }
        }
    }

    pub(super) async fn start_pause_point(&self) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .test_start_pause
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some((entered, release)) = pause {
                let _ = entered.send(());
                let _ = release.await;
            }
        }
    }

    /// Run `write` under the thread store's write gate; false when it refused (nothing ran).
    /// Lock rule: `write` must not call the thread store for this thread.
    pub(super) fn gated(&self, thread: &ThreadId, write: impl FnOnce()) -> bool {
        if self.fenced() {
            return false;
        }
        let mut write = Some(write);
        match self.thread_gate.get() {
            Some(gate) => gate(thread, &mut || {
                if let Some(write) = write.take() {
                    write();
                }
            }),
            None => {
                if let Some(write) = write.take() {
                    write();
                }
                true
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_baseline_budget_for_test(&self, budget: Duration) {
        self.set_baseline_budget(budget);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn arm_restore_pause(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .test_restore_pause
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    /// Waits with no timeout budget while a `revert_checkpoint` restore is mutating `cwd`, so
    /// neither the same thread nor another thread in the same folder starts an engine concurrently
    /// with `git restore` / `git clean -fd`.
    pub async fn wait_while_restoring(&self, cwd: &str) {
        if cwd.trim().is_empty() {
            return;
        }
        let key = folder_key(Path::new(cwd)).await;
        loop {
            let rx = self.overlapping_restore(key.as_deref());
            let Some(mut rx) = rx else {
                return;
            };
            let _ = rx.wait_for(|done| *done).await;
        }
    }

    /// A restore in progress over `key`, a folder inside it or one around it (GOAT 1 #3703: a run
    /// starting in any of them waits, as v1 `reserveTurnStart`).
    pub(super) fn overlapping_restore(
        &self,
        key: Option<&Path>,
    ) -> Option<tokio::sync::watch::Receiver<bool>> {
        self.restoring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(held, _)| overlaps_key(Some(held), key))
            .map(|(_, rx)| rx.clone())
    }

    /// Waits out every overlapping restore, then marks a run start under way in `cwd` until the
    /// guard drops; checked and marked under the `restoring` lock, so a restore either sees the mark
    /// and waits for it, or was there first and this start waited for it.
    pub(super) async fn enter_start(&self, cwd: &str) -> Option<StartingGuard<'_>> {
        self.mark_pause_point().await;
        if cwd.trim().is_empty() {
            return None;
        }
        let key = folder_key(Path::new(cwd)).await;
        loop {
            let waiting = {
                let restoring = self.restoring.lock().unwrap_or_else(|e| e.into_inner());
                match restoring
                    .iter()
                    .find(|(held, _)| overlaps_key(Some(held), key.as_deref()))
                {
                    Some((_, rx)) => rx.clone(),
                    None => {
                        let id = self
                            .next_start
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let (done, rx) = tokio::sync::watch::channel(false);
                        self.starting
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((id, key.clone(), rx));
                        return Some(StartingGuard {
                            svc: self,
                            id,
                            done,
                        });
                    }
                }
            };
            let mut waiting = waiting;
            let _ = waiting.wait_for(|done| *done).await;
        }
    }

    #[cfg(test)]
    pub(super) fn with_baseline_budget(
        data_dir: impl Into<PathBuf>,
        budget: Duration,
    ) -> Arc<Self> {
        let svc = Self::new(data_dir);
        svc.set_baseline_budget(budget);
        svc
    }

    /// Tests: a start the test holds up (a held lock) times out after 'budget'; a start that must
    /// succeed keeps the long test budget (INITIAL_BASELINE_BUDGET), so load never times it out.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_baseline_budget(&self, budget: Duration) {
        *self
            .baseline_budget
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = budget;
    }

    /// Waits until this thread's queued end capture is done (does not acquire `thread_lock`).
    pub(super) async fn wait_for_pending_seal(&self, thread: &ThreadId) {
        let done = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .map(|p| p.sealed.subscribe());
        if let Some(mut done) = done {
            let _ = done.wait_for(|d| *d).await;
        }
    }

    /// Waits until this thread's queued end capture is done (tests).
    #[cfg(test)]
    pub(super) async fn settled(&self, thread: &ThreadId) {
        self.wait_for_pending_seal(thread).await;
        // The file lists follow the seal under the thread lock.
        let lock = self.thread_lock(thread);
        drop(lock.lock().await);
    }

    /// One capture at a time per working folder (v1 `withWorkspaceLock`).
    /// The key is worked out (bounded, off the workers) before the map's lock is taken; a folder
    /// that does not answer is keyed by its path as written (its git work then times out).
    pub(super) async fn lock_for(&self, cwd: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let key = folder_key(cwd).await.unwrap_or_else(|| cwd.to_path_buf());
        lock_in(&self.locks, key)
    }

    /// The folder's lock for a read that a viewer asked for. `None` when a seal or a run start wants
    /// the folder by the time the read has it: a run start gives both only [BASELINE_CAPTURE_BUDGET],
    /// and a viewer can ask again. Viewers queue among themselves first, so at most one of them is
    /// ever in the folder's own queue.
    pub(super) async fn lock_for_viewer(
        &self,
        thread: &ThreadId,
        cwd: &Path,
    ) -> Option<ViewerLock> {
        let key = folder_key(cwd).await.unwrap_or_else(|| cwd.to_path_buf());
        let turn = lock_in(&self.viewer_turns, key.clone()).lock_owned().await;
        let folder = lock_in(&self.locks, key.clone()).lock_owned().await;
        let sealing = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|(of, seal)| !*seal.sealed.borrow() && (of == thread || seal.cwd == cwd));
        let starting = self
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|(_, folder, _)| folder.as_deref() == Some(key.as_path()));
        (!sealing && !starting).then_some(ViewerLock {
            _folder: folder,
            _turn: turn,
        })
    }

    pub(super) fn thread_lock(&self, thread: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.thread_locks.lock().unwrap_or_else(|e| e.into_inner());
        locks.entry(thread.clone()).or_default().clone()
    }
}

type FolderLocks = Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>;

fn lock_in(locks: &FolderLocks, key: PathBuf) -> Arc<tokio::sync::Mutex<()>> {
    let mut locks = locks.lock().unwrap_or_else(|e| e.into_inner());
    locks.entry(key).or_default().clone()
}

/// Held by a viewer's read of a folder; the folder is released before the next viewer's turn.
pub(super) struct ViewerLock {
    _folder: tokio::sync::OwnedMutexGuard<()>,
    _turn: tokio::sync::OwnedMutexGuard<()>,
}
