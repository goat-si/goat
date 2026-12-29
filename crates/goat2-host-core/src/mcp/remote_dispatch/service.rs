//! `RemoteDispatchService` setup, cancel queue, local wait bookkeeping, watchers and persistence.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 6); items keep their `remote_dispatch::` paths.

use super::*;
use crate::api::{Reason, Refusal};

impl RemoteDispatchService {
    /// Installs the question asked before a thread's text goes to another machine.
    pub(crate) fn set_workspace_data(&self, holds: HoldsWorkspaceData) {
        let _ = self.workspace_data.set(holds);
    }

    /// The answer to that question, as a peer client gets it.
    #[cfg(test)]
    pub(crate) fn keeps_text_here(&self, thread: &ThreadId) -> bool {
        self.workspace_data.get().is_none_or(|holds| holds(thread))
    }

    pub fn open(data_dir: Option<&Path>, default_dialer: Option<Arc<dyn PeerDialer>>) -> Arc<Self> {
        let state_path = data_dir.map(|d| d.join("remote-dispatch").join("state.json"));
        // An unparsable file is moved aside (state.json.unreadable-<unix secs>) so nothing is lost and the next
        // write starts clean; UI starts stay refused for this process only (their keyed receipts are gone, so a
        // replay could start a thread twice). A file that cannot be read or moved is never overwritten.
        let (mut persisted, ui_receipt_store_unreadable, persist_blocked) =
            match state_path.as_ref().map(|p| (p, std::fs::read(p))) {
                Some((_, Ok(bytes))) => match serde_json::from_slice::<PersistedState>(&bytes) {
                    Ok(state) => (state, false, false),
                    Err(_) => {
                        let path = state_path.as_ref().expect("state path");
                        let secs = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs());
                        let aside = path.with_file_name(format!("state.json.unreadable-{secs}"));
                        let moved = std::fs::rename(path, &aside).is_ok();
                        tracing::warn!(moved, "remote dispatch state did not parse; moved aside");
                        (PersistedState::default(), true, !moved)
                    }
                },
                Some((_, Err(error))) if error.kind() != std::io::ErrorKind::NotFound => {
                    (PersistedState::default(), true, true)
                }
                _ => (PersistedState::default(), false, false),
            };
        persisted.prune_unwatched();
        Arc::new(Self {
            state_path,
            ui_receipt_store_unreadable,
            persist_blocked,
            dialer: Mutex::new(default_dialer),
            rpc_timeout: Mutex::new(DEFAULT_PEER_RPC_TIMEOUT),
            state: Mutex::new(DispatchState {
                persisted,
                watchers: HashMap::new(),
                in_flight_launches: HashMap::new(),
                vouched_sends: Default::default(),
                in_flight_organize: HashSet::new(),
                local_run_wait_delivered: HashMap::new(),
                local_run_wait_resolvers: HashMap::new(),
                viewed_threads: HashMap::new(),
                remote_views: HashMap::new(),
                next_remote_view: 0,
            }),
            attachments: Default::default(),
            lines: Default::default(),
            artifacts: Default::default(),
            legacy_cancel_for_tests: std::sync::atomic::AtomicBool::new(false),
            child_refresh: Mutex::new(()),
            wake_admission: Mutex::new(HashMap::new()),
            #[cfg(any(test, feature = "test-support"))]
            pauses: Mutex::new(HashMap::new()),
            workspace_data: Default::default(),
        })
    }

    /// The lock that orders unwatching against `launcher`'s completed run-end wakes: an unwatch
    /// holds it across its write, and such a wake across its last check and its send to the
    /// launcher's mailbox (never across the actor's answer), so a completed wake is either in the
    /// launcher's mailbox before an unwatch answers or never sent, and a busy launcher actor never
    /// holds up an unwatch.
    pub fn wake_admission(&self, launcher: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .wake_admission
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(lock) = locks.get(launcher).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(launcher.clone(), Arc::downgrade(&lock));
        lock
    }

    /// Tests only: the next pass through `point` signals the returned receiver, then waits until
    /// the returned sender is used or dropped.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pause_at(&self, point: &str) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (reached_tx, reached_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        self.pauses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(point.to_owned(), (reached_tx, release_rx));
        (reached_rx, release_tx)
    }

    /// A point a test can hold with [Self::pause_at]; does nothing outside tests.
    pub async fn pause_point(&self, point: &str) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = self
                .pauses
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(point);
            if let Some((reached, release)) = pause {
                let _ = reached.send(());
                let _ = release.await;
            }
        }
        #[cfg(not(test))]
        let _ = point;
    }

    /// The artifact read and put sessions other machines hold here.
    pub fn artifact_sessions(&self) -> &artifact_transfer::Sessions {
        &self.artifacts
    }

    /// Whether the receipts of UI launches could not be read at start: a peer's UI launch is refused then.
    pub fn ui_receipts_unreadable(&self) -> bool {
        self.ui_receipt_store_unreadable
    }

    /// Whether a peer organize key can be reserved on disk before its change runs.
    pub fn organize_receipts_writable(&self) -> bool {
        !self.persist_blocked && self.state_path.is_some()
    }

    /// The receiving side of a person's attachments sent from another machine.
    pub fn attachment_receiver(&self) -> &crate::mcp::remote_attachments::Receiver {
        &self.attachments
    }

    /// The peer RPC round-trip timeout.
    pub fn rpc_timeout(&self) -> Duration {
        self.timeout()
    }

    /// Replace the peer dialer (used by tests to inject an in-process/loopback WS dialer).
    pub fn set_dialer(&self, dialer: Arc<dyn PeerDialer>) {
        *self.dialer.lock().unwrap_or_else(|p| p.into_inner()) = Some(dialer);
    }

    /// Override the peer RPC timeout (tests).
    pub fn set_rpc_timeout(&self, timeout: Duration) {
        *self.rpc_timeout.lock().unwrap_or_else(|p| p.into_inner()) = timeout;
    }

    pub fn current_dialer(&self) -> Option<Arc<dyn PeerDialer>> {
        self.dialer
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn timeout(&self) -> Duration {
        *self.rpc_timeout.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether `thread_id` was locally launched by `caller_thread_id`.
    pub fn is_local_launch_of(&self, caller_thread_id: &ThreadId, thread_id: &ThreadId) -> bool {
        self.local_launcher_of(thread_id).as_ref() == Some(caller_thread_id)
    }

    pub fn local_launcher_of(&self, thread_id: &ThreadId) -> Option<ThreadId> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let binding = guard.persisted.local_launches.get(thread_id.as_str())?;
        Some(binding.launcher_thread_id.clone())
    }

    /// Runs `change` with `thread`'s local launch out of the saved ledger, and puts the launch back
    /// when it fails. The ledger goes first: a binding that outlived the card's link would link
    /// the thread again at the next start ([Self::restore_watchers]).
    pub(crate) fn cut_local_launch<T>(
        &self,
        thread: &ThreadId,
        seq: u64,
        change: impl FnOnce() -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let edit = |edit: &mut dyn FnMut(&mut PersistedState) -> bool| {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            match edit(&mut guard.persisted) {
                true => self.persist_checked(&guard.persisted),
                false => Ok(()),
            }
        };
        let mut cut = None;
        let saved = edit(&mut |state| {
            cut = state.cut_local_launch(thread.as_str(), seq);
            cut.is_some()
        });
        let result = saved
            .map_err(|e| Refusal::new(Reason::Internal, format!("could not save the detach: {e}")))
            .and_then(|()| change());
        if result.is_ok() {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(watcher) = guard.watchers.remove(thread) {
                watcher.abort();
            }
            // A launch call repeated meanwhile read the old card and bound the thread again.
            if (guard.persisted.local_launches.remove(thread.as_str())).is_some() {
                self.persist_locked(&guard.persisted);
            }
        } else if let Some(cut) = cut.take() {
            let mut cut = Some(cut);
            let restored = edit(&mut |state| {
                cut.take().is_some_and(|cut| {
                    state.restore_local_launch(cut);
                    true
                })
            });
            let _ = restored.inspect_err(|e| tracing::warn!(%thread, %e, "launch not restored"));
        }
        result
    }

    /// Whether a wake of `thread_id` no longer goes to its launcher: a completed run end it
    /// unwatched, or anything from a thread detached since (#7242).
    pub(crate) fn local_wake_dropped(&self, thread_id: &ThreadId, completed: bool) -> bool {
        self.local_launch(thread_id)
            .is_none_or(|b| completed && !b.notify_on_completion)
    }

    /// The launch of `thread_id` by a thread on this machine, while they are linked.
    pub fn local_launch(&self, thread_id: &ThreadId) -> Option<LocalLaunchBinding> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        (guard.persisted.local_launches.get(thread_id.as_str())).cloned()
    }

    /// Whether the launcher of `thread_id` (launched on this machine) turned its completion wakes
    /// off after the launch (`thread.unwatch`): its watcher then drops completed run ends.
    pub(crate) fn local_launch_unwatched(&self, thread_id: &ThreadId) -> bool {
        self.local_launch(thread_id)
            .is_some_and(|b| !b.notify_on_completion)
    }

    pub fn completion_wake_covered(
        &self,
        caller: &ThreadId,
        target: &ThreadId,
        peer: Option<&str>,
    ) -> bool {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(peer) = peer {
            guard.persisted.dispatched.values().any(|d| {
                &d.origin_thread_id == caller
                    && d.remote_thread_id.as_ref() == Some(target)
                    && (d.remote_peer_node_id == peer
                        || d.remote_peer_name == peer
                        || d.remote_device_id.as_deref() == Some(peer))
                    && d.notify_on_completion
                    && d.report_delivery == ReportDeliveryMode::Wake
            })
        } else {
            guard
                .persisted
                .local_launches
                .get(target.as_str())
                .is_some_and(|b| {
                    &b.launcher_thread_id == caller
                        && b.notify_on_completion
                        && b.report_delivery == ReportDeliveryMode::Wake
                        && guard
                            .watchers
                            .get(target)
                            .is_some_and(|watcher| !watcher.is_finished())
                })
        }
    }

    /// Threads on other machines that `origins` (threads of this host) started there, a launch
    /// still in flight (no remote thread id yet) included.
    #[cfg(test)]
    pub(crate) fn dispatched_from(
        &self,
        origins: &std::collections::HashSet<ThreadId>,
    ) -> Vec<DispatchedThread> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .persisted
            .dispatched
            .values()
            .filter(|d| origins.contains(&d.origin_thread_id))
            .cloned()
            .collect()
    }

    pub fn has_pending_cancel(&self, correlation_id: &str) -> bool {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.persisted.pending_cancels.contains_key(correlation_id)
    }

    /// Queue a cancel of every thread `origins` dispatched to another machine (launches in flight
    /// included), in one step under the state lock so a correlation id the peer replaces meanwhile
    /// moves with it. A cancel queued already keeps its attempts. False when it could not be
    /// written down (it is still tried while this host runs).
    pub(crate) fn queue_cancels_from(
        &self,
        origins: &std::collections::HashSet<ThreadId>,
        reason: &str,
        stopped_by: Option<goat2_contracts::StoppedBy>,
    ) -> (usize, bool) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let ids: Vec<String> = guard
            .persisted
            .dispatched
            .values()
            .filter(|d| origins.contains(&d.origin_thread_id))
            .map(|d| d.correlation_id.clone())
            .collect();
        for id in &ids {
            guard
                .persisted
                .pending_cancels
                .entry(id.clone())
                .or_insert_with(|| PendingCancel {
                    reason: reason.to_owned(),
                    stopped_by: stopped_by.clone(),
                    attempts: 0,
                    next_attempt_at_ms: 0,
                });
        }
        if ids.is_empty() {
            return (0, true);
        }
        let saved = match self.persist_ui_locked(&guard.persisted) {
            Ok(()) => true,
            Err(error) => {
                tracing::error!(%error, "remote cancels not written down; they are tried while this host runs");
                false
            }
        };
        (ids.len(), saved)
    }

    /// Tests only: behave as if every peer were too old for remote cancels.
    #[doc(hidden)]
    pub fn set_legacy_cancel_for_tests(&self, on: bool) {
        self.legacy_cancel_for_tests
            .store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// Tests only: forget every dispatched thread's remote id, as when the launch's answer was
    /// lost.
    #[doc(hidden)]
    pub fn forget_remote_ids_for_tests(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        for d in guard.persisted.dispatched.values_mut() {
            d.remote_thread_id = None;
        }
    }

    /// Queue a cancel of the dispatched thread `correlation_id` (kept, with its attempts, when
    /// one is queued already) and write it down.
    pub fn queue_cancel(
        &self,
        correlation_id: &str,
        reason: &str,
        stopped_by: Option<goat2_contracts::StoppedBy>,
    ) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if guard.persisted.pending_cancels.contains_key(correlation_id) {
            return;
        }
        guard.persisted.pending_cancels.insert(
            correlation_id.to_owned(),
            PendingCancel {
                reason: reason.to_owned(),
                stopped_by,
                attempts: 0,
                next_attempt_at_ms: 0,
            },
        );
        self.persist_locked(&guard.persisted);
    }

    /// The queued cancels due at `now_ms` with their dispatch (None: the dispatch is gone).
    pub(super) fn due_cancels(
        &self,
        now_ms: i64,
        force: bool,
    ) -> Vec<(String, PendingCancel, Option<DispatchedThread>)> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .persisted
            .pending_cancels
            .iter()
            .filter(|(_, c)| force || c.next_attempt_at_ms <= now_ms)
            .map(|(id, c)| {
                (
                    id.clone(),
                    c.clone(),
                    guard.persisted.dispatched.get(id).cloned(),
                )
            })
            .collect()
    }

    /// A queued cancel reached its machine (or has nothing left to cancel).
    pub(super) fn cancel_done(&self, correlation_id: &str) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if guard
            .persisted
            .pending_cancels
            .remove(correlation_id)
            .is_some()
        {
            self.persist_locked(&guard.persisted);
        }
    }

    /// A queued cancel did not reach its machine: try again later.
    pub(super) fn cancel_failed(&self, correlation_id: &str, now_ms: i64) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(c) = guard.persisted.pending_cancels.get_mut(correlation_id) {
            c.attempts = c.attempts.saturating_add(1);
            c.next_attempt_at_ms = cancel_retry_at(now_ms, c.attempts);
            self.persist_locked(&guard.persisted);
        }
    }

    /// The cancels still waiting (tests and diagnostics).
    pub fn pending_cancels(&self) -> Vec<(String, PendingCancel)> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .persisted
            .pending_cancels
            .iter()
            .map(|(id, c)| (id.clone(), c.clone()))
            .collect()
    }

    /// Record whether `after_run` delivered `(thread_id, run_id)` to a live `thread.wait` caller
    /// and wake any local completion watcher waiting on that decision.
    pub(crate) fn record_local_run_wait_delivered(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        delivered: bool,
    ) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let key = (thread_id.clone(), run_id.clone());
        if guard.local_run_wait_delivered.len() >= 1024 {
            guard.local_run_wait_delivered.clear();
        }
        guard
            .local_run_wait_delivered
            .insert(key.clone(), delivered);
        if let Some(waiters) = guard.local_run_wait_resolvers.remove(&key) {
            for tx in waiters {
                let _ = tx.send(delivered);
            }
        }
    }

    /// Determine whether `(thread_id, run_id)` was delivered to a live `thread.wait` caller.
    /// Race-free regardless of whether `actor::after_run` or `deliver_local_run_completion` runs
    /// first: if `after_run` has already recorded its outcome we return immediately; otherwise if a
    /// live waiter exists we await `after_run`'s resolution before deciding whether to emit a wake.
    pub(super) async fn was_local_run_wait_delivered(
        &self,
        host: &Host,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> bool {
        let rx = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let key = (thread_id.clone(), run_id.clone());
            if let Some(delivered) = guard.local_run_wait_delivered.remove(&key) {
                return delivered;
            }
            if !host.has_live_waiter(thread_id) {
                return false;
            }
            let (tx, rx) = oneshot::channel();
            guard
                .local_run_wait_resolvers
                .entry(key)
                .or_default()
                .push(tx);
            rx
        };
        let delivered = tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false);
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let key = (thread_id.clone(), run_id.clone());
        guard.local_run_wait_delivered.remove(&key);
        guard.local_run_wait_resolvers.remove(&key);
        delivered
    }

    /// Re-attach completion watchers for persisted remote/local launches after host startup (P1-5)
    /// and backfill `launched_by` onto legacy top-level cards missing it.
    ///
    /// Note: Backfilled `launched_by` is persisted in the card cache (`card.json` + SQLite index)
    /// without mutating `goat.jsonl` so log sequence numbers stay deterministic; if the card cache
    /// is ever rebuilt from logs, startup re-applies the backfill from the unpruned persisted
    /// `origin_bindings` and `local_launches` ledgers.
    pub fn restore_watchers(&self, host: &Host) {
        let (remote_bindings, local_bindings) = {
            let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let remotes: Vec<RemoteOriginBinding> =
                guard.persisted.origin_bindings.values().cloned().collect();
            let locals: Vec<LocalLaunchBinding> =
                guard.persisted.local_launches.values().cloned().collect();
            (remotes, locals)
        };
        for binding in remote_bindings {
            let Some(card) = host.inner.store.card(&binding.thread_id) else {
                continue;
            };
            if card.parent.is_none()
                && card.launched_by.is_none()
                && let Ok(thread_id) = ProjectText::parse(binding.origin_thread_id.as_str())
            {
                let lineage = LaunchLineage {
                    kind: LaunchLineageKind::Launch,
                    thread_id,
                    environment_id: bound_origin_environment_id(
                        host.inner.mesh.pen_links_slot(),
                        &binding.origin_peer_node_id,
                    )
                    .or_else(|| ProjectText::parse(&binding.origin_peer_node_id).ok()),
                    environment_label: (!binding.origin_peer_name.is_empty())
                        .then(|| binding.origin_peer_name.clone()),
                    thread_title: binding
                        .origin_thread_title
                        .as_deref()
                        .and_then(normalized_launcher_title),
                    via: Some(match binding.work_kind {
                        RemoteWorkKind::Launch => LaunchLineageVia::ThreadLaunch,
                        RemoteWorkKind::Task => LaunchLineageVia::DelegateTask,
                    }),
                    work_kind: None,
                    run_id: None,
                };
                if let Err(e) = host
                    .inner
                    .store
                    .backfill_launched_by(&binding.thread_id, lineage)
                {
                    tracing::warn!(
                        thread = %binding.thread_id,
                        error = %e,
                        "failed to backfill remote launched_by"
                    );
                }
            }
            // Every launch is watched: one that turned completion wakes off is still woken by
            // failures, questions and failed preparations (Defect C of #4182). Such a binding
            // saved before it was watched has no position and starts at the log's end, so its
            // old run ends are not replayed.
            let mut binding = binding;
            if binding.completion_seq.is_none()
                && completion_delivered(binding.notify_on_completion, binding.report_delivery)
            {
                binding.completion_seq = legacy_resume_seq(host, &binding.thread_id);
            }
            spawn_remote_completion_watcher(host.clone(), binding);
        }
        for binding in local_bindings {
            let Some(card) = host.inner.store.card(&binding.thread_id) else {
                continue;
            };
            let launcher_card = host.inner.store.card(&binding.launcher_thread_id);
            if card.parent.is_none()
                && card.launched_by.is_none()
                && let Ok(thread_id) = ProjectText::parse(binding.launcher_thread_id.as_str())
            {
                let lineage = LaunchLineage {
                    kind: LaunchLineageKind::Launch,
                    thread_id,
                    environment_id: None,
                    environment_label: None,
                    thread_title: launcher_card
                        .as_ref()
                        .and_then(|c| normalized_launcher_title(&c.title)),
                    via: Some(LaunchLineageVia::ThreadLaunch),
                    work_kind: None,
                    run_id: None,
                };
                if let Err(e) = host
                    .inner
                    .store
                    .backfill_launched_by(&binding.thread_id, lineage)
                {
                    tracing::warn!(
                        thread = %binding.thread_id,
                        error = %e,
                        "failed to backfill local launched_by"
                    );
                }
            }
            if launcher_card.is_some() {
                let wakes =
                    completion_delivered(binding.notify_on_completion, binding.report_delivery);
                // As for a remote origin: an opted-out binding with no saved position starts at
                // the log's end.
                let resume = binding.completion_seq.or_else(|| {
                    wakes
                        .then(|| legacy_resume_seq(host, &binding.thread_id))
                        .flatten()
                });
                spawn_local_completion_watcher(
                    host.clone(),
                    binding.thread_id,
                    binding.launcher_thread_id,
                    binding.correlation_id,
                    wakes,
                    resume,
                );
            }
        }
    }

    /// Abort all completion-watcher tasks on host shutdown.
    pub fn shutdown(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        for (_, handle) in guard.watchers.drain() {
            handle.abort();
        }
    }

    /// Records that question and run-end wakes through `seq` have been handled, for a thread
    /// launched from another machine or from a thread on this one.
    pub(super) fn record_completion_handled(&self, thread_id: &ThreadId, seq: u64) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let persisted = &mut guard.persisted;
        let done = if let Some(binding) = persisted.origin_bindings.get_mut(thread_id.as_str()) {
            &mut binding.completion_seq
        } else if let Some(binding) = persisted.local_launches.get_mut(thread_id.as_str()) {
            &mut binding.completion_seq
        } else {
            return;
        };
        if done.is_some_and(|done| done >= seq) {
            return;
        }
        *done = Some(seq);
        self.persist_locked(&guard.persisted);
    }

    pub fn persist_locked(&self, persisted: &PersistedState) {
        if let Err(error) = self.persist_checked(persisted) {
            tracing::warn!(%error, "could not persist remote dispatch state");
        }
    }

    /// [Self::persist_locked] that tells the caller when the state did not reach the disk (a write
    /// that must be durable before its effect: a keyed local launch's reservation).
    pub fn persist_checked(&self, persisted: &PersistedState) -> std::io::Result<()> {
        if self.persist_blocked {
            return Err(std::io::Error::other(
                "remote dispatch state is unreadable; refusing to overwrite it",
            ));
        }
        let Some(path) = &self.state_path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(persisted).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)
    }

    pub fn persist_ui_locked(&self, persisted: &PersistedState) -> std::io::Result<()> {
        let path = self
            .state_path
            .as_ref()
            .ok_or_else(|| std::io::Error::other("UI receipt store unavailable"))?;
        let parent = path
            .parent()
            .ok_or_else(|| std::io::Error::other("invalid receipt path"))?;
        std::fs::create_dir_all(parent)?;
        let bytes = serde_json::to_vec_pretty(persisted).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)?;
        // Windows cannot open a folder as a file (ERROR_ACCESS_DENIED), and NTFS journals the rename
        // (docs/design/windows-landmine-audit.md WA-1).
        #[cfg(unix)]
        std::fs::File::open(parent)?.sync_all()?;
        Ok(())
    }

    pub(super) fn register_watcher(&self, thread_id: ThreadId, handle: AbortHandle) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(prev) = guard.watchers.insert(thread_id, handle) {
            prev.abort();
        }
    }
}

impl Drop for RemoteDispatchService {
    fn drop(&mut self) {
        self.shutdown();
    }
}
