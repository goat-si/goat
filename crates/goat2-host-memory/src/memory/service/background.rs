//! `MemoryService` background work: the extractor, the watcher and external changes, the dream
//! scheduler, startup tasks and shutdown.

use super::*;

/// Waits between the attempts of an index refresh that found another writer. Nothing else would repeat it
/// before the next edit.
const LOCKED_INDEX_RETRIES: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(30),
];

/// Repeats a refresh that found the index locked. `again` returns None once the retry is not needed any more.
pub(super) async fn retry_while_index_locked<F>(
    mut refreshed: Result<(), MemoryError>,
    mut again: impl FnMut() -> Option<F>,
) -> Result<(), MemoryError>
where
    F: Future<Output = Result<(), MemoryError>>,
{
    for wait in LOCKED_INDEX_RETRIES {
        if !matches!(&refreshed, Err(err) if err.is_index_locked()) {
            break;
        }
        tokio::time::sleep(wait).await;
        let Some(refresh) = again() else {
            return Ok(());
        };
        refreshed = refresh.await;
    }
    refreshed
}

/// The rest after a refresh that took `took`, before one for newer edits: it reads every file, so a tool
/// that keeps writing into the memory folder would otherwise keep it running.
pub(super) fn rest_after_refresh(took: Duration) -> Duration {
    (took * 9).min(Duration::from_secs(30))
}

/// Refreshes the indexes until no outside edit is newer than the last refresh. Only one runs, so edits that
/// arrive meanwhile share the next refresh. Their own rows of the text index are already written.
async fn run_outside_edit_worker(weak: std::sync::Weak<MemoryService>) {
    loop {
        let Some(svc) = weak.upgrade() else {
            return;
        };
        // Read before the check: a shutdown stops the work first and then counts as an edit.
        let edit = svc.outside_edits.load(Ordering::SeqCst);
        if svc.rebuild_cancel.load(Ordering::SeqCst) {
            return;
        }
        let started = Instant::now();
        let refreshed = refresh_after_outside_edit(Arc::clone(&svc)).await;
        let took = started.elapsed();
        let _ = svc.sync_triggers.send(SyncTrigger::LocalWrite);
        drop(svc);
        // The next pass refreshes every file itself, so a newer edit ends the retries.
        let refreshed = retry_while_index_locked(refreshed, || {
            weak.upgrade()
                .filter(|svc| svc.outside_edits.load(Ordering::SeqCst) == edit)
                .map(refresh_after_outside_edit)
        })
        .await;
        if let Err(err) = refreshed {
            tracing::warn!(target: "goat2_host_memory::memory::service", %err, "memory index refresh after an outside edit failed");
        }
        // Also when nothing new has come yet: the next edit would start a refresh at once.
        tokio::time::sleep(rest_after_refresh(took)).await;
        let Some(svc) = weak.upgrade() else {
            return;
        };
        if svc.outside_edits.load(Ordering::SeqCst) == edit {
            svc.outside_edit_worker.store(false, Ordering::SeqCst);
            // An edit that came just before found this worker and started none.
            if svc.outside_edits.load(Ordering::SeqCst) == edit
                || svc.outside_edit_worker.swap(true, Ordering::SeqCst)
            {
                return;
            }
        }
    }
}

async fn refresh_after_outside_edit(svc: Arc<MemoryService>) -> Result<(), MemoryError> {
    #[cfg(test)]
    svc.outside_refreshes.fetch_add(1, Ordering::SeqCst);
    if svc.is_memory_pressure_active() || !svc.is_enabled() {
        // Under memory pressure or with memory off, refresh FTS only and leave vectors stale until clear.
        svc.run_blocking(|s| s.refresh_index()).await.map(drop)
    } else {
        svc.rebuild_fts_and_vectors(true).await.map(drop)
    }
}

impl MemoryService {
    /// Starts the async post-session episodic extraction queue (idempotent).
    pub fn ensure_extractor_started(self: &Arc<Self>) {
        let mut guard = self.extractor.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_some() {
            return;
        }
        let weak = Arc::downgrade(self);
        let cb = Arc::new(move |outcome: &ExtractionOutcome, digest: &TurnDigest| {
            let Some(svc) = weak.upgrade() else {
                return;
            };
            if outcome.appended
                && let Some(ref shard_path) = outcome.shard_path
            {
                if let Ok(abs) = resolve_no_symlinks(svc.memory_root(), Path::new(shard_path))
                    && let Ok(content) = fs::read_to_string(&abs)
                    && let Some(w) = svc.watcher_handle()
                {
                    w.notify_internal_write(shard_path, &content);
                }
                let shard = shard_path.clone();
                let appended = outcome.appended_markdown.clone().unwrap_or_default();
                let added: u32 = outcome
                    .entries
                    .iter()
                    .map(|e| u32::try_from(e.bullets.len()).unwrap_or(u32::MAX))
                    .sum();
                let at = digest
                    .observed_at
                    .to_rfc3339_opts(SecondsFormat::Millis, true);
                let date = digest.observed_at.format("%Y-%m-%d").to_string();
                let device_id = svc.device_id.clone();
                let page_id = sanitize_slug(&shard);
                let unified_diff: String = appended
                    .lines()
                    .filter(|l| !l.is_empty())
                    .map(|l| format!("+{l}\n"))
                    .collect();
                let res = svc.with_store(move |s| {
                    s.record_local_episodic_append(&shard, &appended)?;
                    s.append_history_run(MemoryHistoryRun {
                        run_id: format!("extract-{}", Uuid::new_v4().simple()),
                        kind: MemoryHistoryRunKind::Extraction,
                        at,
                        actor: "memory-extract".to_owned(),
                        device_id,
                        summary: format!("+{added} notes appended to episodic/{date}"),
                        revertible: false,
                        reverted_by: None,
                        files: vec![MemoryHistoryRunFileDiff {
                            page_id,
                            path: shard,
                            before_revision: None,
                            after_revision: None,
                            unified_diff,
                            facts_added: added,
                            facts_moved_to_history: 0,
                            facts_removed: 0,
                        }],
                    })
                });
                if let Err(err) = res {
                    tracing::warn!(target: "goat2_host_memory::memory::service", %err, "failed to index/record extracted episodic entries");
                }
                if shard_path.starts_with("episodic/") {
                    if let Err(err) = svc.dream.cursor_store().record_completed_session() {
                        tracing::warn!(%err, "failed to record completed episodic extraction");
                    }
                    svc.dream.request_auto_check();
                }
                svc.mark_status_dirty();
                let _ = svc.sync_triggers.send(SyncTrigger::LocalWrite);
            }
        });
        let extractor = EpisodicExtractor::spawn_with_llm(
            self.memory_root.clone(),
            self.device_id.clone(),
            self.is_enabled(),
            EXTRACTOR_QUEUE_CAPACITY,
            Arc::clone(&self.episodic_llm),
            Some(cb),
        );
        *guard = Some(extractor);
    }

    /// Non-blocking post-session hook called on `RunOutcome::Completed`.
    /// Queue the digest. The completion hook counts only durable appends, after the shard exists.
    pub fn on_session_run_completed(self: &Arc<Self>, digest: TurnDigest) -> bool {
        let policy = crate::memory::access::SessionMemoryPolicy::from_ceiling(
            self.is_enabled(),
            digest.is_incognito,
            digest.access_ceiling,
        );
        if !policy.allows_extraction() {
            return false;
        }
        self.maybe_trigger_pressure_dream();
        self.ensure_extractor_started();
        let guard = self.extractor.lock().unwrap_or_else(|p| p.into_inner());
        guard.as_ref().is_some_and(|ex| ex.enqueue(digest))
    }

    /// Starts the 750ms-debounced recursive filesystem watcher on `<dataDir>/memory/` (idempotent).
    pub fn start_watcher(
        self: &Arc<Self>,
        config: MemoryWatcherConfig,
    ) -> Result<(), std::io::Error> {
        let mut guard = self.watcher.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_some() {
            return Ok(());
        }
        let weak = Arc::downgrade(self);
        // The watcher calls back on its own thread, and the refresh is a task of this runtime.
        let runtime = tokio::runtime::Handle::try_current().ok();
        let handle = spawn_memory_watcher(
            self.memory_root.clone(),
            config,
            Arc::new(move |changes| {
                let Some(svc) = weak.upgrade() else {
                    return;
                };
                let _entered = runtime.as_ref().map(tokio::runtime::Handle::enter);
                svc.handle_external_fs_changes(changes);
            }),
        )?;
        *guard = Some(Arc::new(handle));
        Ok(())
    }

    pub(super) fn handle_external_fs_changes(self: &Arc<Self>, changes: Vec<ExternalMemoryChange>) {
        if changes.is_empty() {
            return;
        }
        let mut stale_count: u32 = 0;
        let mut recorded: Vec<(String, Option<String>, bool)> = Vec::new();
        for change in changes {
            stale_count = stale_count.saturating_add(1);
            match change {
                ExternalMemoryChange::Modified {
                    path,
                    content,
                    record_history_snapshot,
                    ..
                } => {
                    recorded.push((path, Some(content), record_history_snapshot));
                }
                ExternalMemoryChange::Removed { path } => recorded.push((path, None, true)),
            }
        }
        if !recorded.is_empty() {
            let _ = self.with_store(move |s| {
                for (path, content, record_history) in &recorded {
                    if let Err(err) = s.record_external_change_with_history(
                        path,
                        content.as_deref(),
                        "external-editor",
                        *record_history,
                    ) {
                        tracing::debug!(target: "goat2_host_memory::memory::service", %path, %err, "skipped external memory change");
                    }
                }
                Ok(())
            });
        }

        let current_sem = self.model_manager.status();
        self.model_manager.update_index_counts(
            current_sem.indexed_chunks,
            current_sem.stale_files.saturating_add(stale_count),
        );

        self.outside_edits.fetch_add(1, Ordering::SeqCst);
        self.start_outside_edit_worker();
        self.mark_status_dirty();
    }

    fn start_outside_edit_worker(self: &Arc<Self>) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!(target: "goat2_host_memory::memory::service", "no async runtime for the refresh after an outside edit");
            return;
        };
        if !self.outside_edit_worker.swap(true, Ordering::SeqCst) {
            runtime.spawn(run_outside_edit_worker(Arc::downgrade(self)));
        }
    }

    /// Starts the hourly Home-leader transactional dreaming background scheduler (idempotent).
    pub fn start_transactional_dream_scheduler(
        self: &Arc<Self>,
        check_interval: Duration,
    ) -> DreamSchedulerHandle {
        let mut guard = self
            .dream_scheduler
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard.as_ref() {
            return existing.clone();
        }
        let handle = spawn_transactional_dream_scheduler(
            Arc::clone(self),
            Arc::clone(&self.dream),
            check_interval,
        );
        *guard = Some(handle.clone());
        handle
    }

    /// One pass over `.sessions` and `.receipts` ([super::super::sidecar_gc]). Blocking.
    pub(super) fn sweep_sidecars(&self) {
        use crate::memory::sidecar_gc::{SidecarRetention, sweep_sessions};
        let (keep, now) = (SidecarRetention::default(), std::time::SystemTime::now());
        for (folder, swept) in [
            (".sessions", sweep_sessions(self.memory_root(), keep, now)),
            (".receipts", self.receipts.sweep_persisted(keep, now)),
        ] {
            match swept {
                Ok(s) if s.removed > 0 => tracing::info!(
                    folder,
                    removed = s.removed,
                    removed_bytes = s.removed_bytes,
                    "memory sidecars of idle threads removed"
                ),
                Ok(_) => {}
                Err(err) => tracing::warn!(folder, %err, "memory sidecar sweep failed"),
            }
        }
    }

    /// Shuts down the background memory workers (watcher, dream scheduler, extractor) and the model,
    /// unless somebody uses that one ([BekkoModelManager::shut_down]).
    pub fn shutdown(&self) {
        if let Some(w) = self
            .watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            w.shutdown();
        }
        if let Some(s) = self
            .dream_scheduler
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            s.shutdown();
        }
        if let Some(ex) = self
            .extractor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(ex.shutdown());
            } else {
                drop(ex);
            }
        }
        self.rebuild_cancel.store(true, Ordering::SeqCst);
        self.outside_edits.fetch_add(1, Ordering::SeqCst);
        self.model_manager.shut_down();
    }

    /// Starts the 500ms-debounced status broadcaster and periodic GC background tasks.
    /// Idempotent: calling more than once is a no-op.
    pub fn start_background(self: &Arc<Self>) {
        self.background.get_or_init(|| self.spawn_background());
    }

    fn spawn_background(self: &Arc<Self>) -> tokio::task::JoinSet<()> {
        let mut workers = tokio::task::JoinSet::new();
        // Memory v3: one external folder index pass after host start.
        let weak_ext = Arc::downgrade(self);
        tokio::spawn(async move {
            if let Some(svc) = weak_ext.upgrade() {
                svc.refresh_all_external_sources().await;
            }
        });

        // Debounced status publisher (500ms coalescing window).
        let weak = Arc::downgrade(self);
        let dirty = self.status_dirty.clone();
        workers.spawn(async move {
            let debounce = Duration::from_millis(MEMORY_STATUS_DEBOUNCE_MS);
            loop {
                dirty.notified().await;
                tokio::time::sleep(debounce).await;
                let Some(svc) = weak.upgrade() else {
                    return;
                };
                let _ = svc.refresh_status_now().await;
            }
        });

        // Debounced background semantic vector sync (coalesces rapid `memory.edit` / `remember`
        // bursts into one incremental vector refresh so `semantic.staleFiles` clears automatically).
        let weak_vec = Arc::downgrade(self);
        let vec_dirty = self.vector_sync_dirty.clone();
        workers.spawn(async move {
            loop {
                vec_dirty.notified().await;
                let debounce_ms = match weak_vec.upgrade() {
                    Some(svc) => svc.vector_sync_debounce_ms.load(Ordering::Relaxed),
                    None => return,
                };
                if debounce_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(debounce_ms)).await;
                }
                let Some(svc) = weak_vec.upgrade() else {
                    return;
                };
                if !svc.is_enabled()
                    || !svc.is_semantic_enabled()
                    || svc.is_memory_pressure_active()
                    || svc.rebuild_cancel.load(Ordering::Relaxed)
                    || !svc.model_manager.is_installed_on_disk()
                    || svc.model_manager.status().stale_files == 0
                {
                    continue;
                }
                let outcome = sync_vectors_in_background(
                    Arc::clone(&svc.store),
                    Arc::clone(&svc.model_manager),
                    Arc::clone(&svc.rebuild_cancel),
                    "edit",
                )
                .await;
                if outcome == Some(VectorRebuildOutcome::Superseded) {
                    // Another edit landed while embedding; schedule one follow-up pass.
                    vec_dirty.notify_one();
                }
                svc.mark_status_dirty();
            }
        });

        // Adaptive GC + incremental vacuum task: doubles idle sleep up to the store's safe cap
        // (min of 1h idle sweep and earliest inbox TTL expiry; stays at 60s when wal_purge_pending
        // is set or compaction errors). Status updates pull a backed-off deadline earlier to
        // `last_run + 60s` without EVER postponing an active deadline (zero starvation under load).
        let weak_gc = Arc::downgrade(self);
        let mut gc_status_rx = self.status_tx.subscribe();
        workers.spawn(async move {
            let mut wait = PERIODIC_GC_INTERVAL;
            let mut last_run = tokio::time::Instant::now();
            let mut sleep_until = last_run + wait;
            loop {
                let status_changed = tokio::select! {
                    _ = tokio::time::sleep_until(sleep_until) => false,
                    changed = gc_status_rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        true
                    }
                };
                if status_changed {
                    wait = PERIODIC_GC_INTERVAL;
                    sleep_until =
                        clamp_gc_deadline_on_activity(sleep_until, last_run, PERIODIC_GC_INTERVAL);
                    continue;
                }
                let Some(svc) = weak_gc.upgrade() else {
                    return;
                };
                let outcome = svc.compact_if_needed().await;
                let cap = svc.compaction_cap_duration(PERIODIC_GC_INTERVAL).await;
                let compacted_or_err = !matches!(outcome, Ok(None));
                last_run = tokio::time::Instant::now();
                wait = next_gc_delay(PERIODIC_GC_INTERVAL, wait, compacted_or_err, cap);
                sleep_until = last_run + wait;
            }
        });

        // Disk retention of the per-thread sidecars. Its own slow timer: the task above can run
        // every minute, and this one lists two folders.
        let weak_sidecars = Arc::downgrade(self);
        workers.spawn(async move {
            let mut wait = SIDECAR_SWEEP_DELAY;
            loop {
                tokio::time::sleep(wait).await;
                wait = SIDECAR_SWEEP_INTERVAL;
                let Some(svc) = weak_sidecars.upgrade() else {
                    return;
                };
                let _ = tokio::task::spawn_blocking(move || svc.sweep_sidecars()).await;
            }
        });

        // Live dream stage subscriber: pushes stage transitions immediately into `status_tx`
        // (without waiting for the 500ms debounce) and triggers a full refresh when a run ends.
        let weak_stage = Arc::downgrade(self);
        let mut stage_rx = self.dream.watch_stage();
        workers.spawn(async move {
            while stage_rx.changed().await.is_ok() {
                let stage = *stage_rx.borrow_and_update();
                let Some(svc) = weak_stage.upgrade() else {
                    return;
                };
                svc.status_tx.send_modify(|snap| {
                    snap.dream_stage = stage.map(|s| s.as_str().to_owned());
                });
                if stage.is_none() {
                    svc.mark_status_dirty();
                }
            }
        });

        // Live Bekko semantic status subscriber: reflects download progress & warm/unloaded transitions.
        let weak_sem = Arc::downgrade(self);
        let mut sem_rx = self.model_manager.watch_status();
        workers.spawn(async move {
            while sem_rx.changed().await.is_ok() {
                let sem = sem_rx.borrow_and_update().clone();
                let Some(svc) = weak_sem.upgrade() else {
                    return;
                };
                svc.status_tx.send_modify(|snap| {
                    snap.semantic = sem;
                });
                svc.mark_status_dirty();
            }
        });

        // Bekko `a8m` idle auto-unload reaper.
        drop(
            self.model_manager
                .start_idle_reaper(BEKKO_IDLE_REAPER_INTERVAL),
        );

        // Startup lazy vector sync / non-blocking auto-download for local semantic search.
        // Only spawns `--memory-embed-worker` if missing or stale chunks actually require
        // embedding; an up-to-date idle host stays at 0 MiB worker RSS.
        if self.is_enabled() && self.is_semantic_enabled() {
            if self.model_manager.is_installed_on_disk() {
                if !self.is_memory_pressure_active() {
                    self.spawn_startup_vector_sync();
                }
            } else if self.auto_download_on_startup.load(Ordering::SeqCst) {
                let _ = self.spawn_background_download(false);
            }
        }
        workers
    }
}

/// Computes the next adaptive background GC delay: resets to `base` whenever compaction ran or
/// errored (or `cap <= base`, e.g. `wal_purge_pending`), otherwise doubles up to `cap`.
pub(super) fn next_gc_delay(
    base: Duration,
    current: Duration,
    compacted_or_err: bool,
    cap: Duration,
) -> Duration {
    let ceiling = cap.max(base);
    if compacted_or_err {
        return base;
    }
    current.saturating_mul(2).clamp(base, ceiling)
}

/// Pulls a backed-off GC deadline earlier to `last_run + base` on activity without ever pushing
/// an already-imminent deadline later (preventing GC starvation under continuous writes).
pub(super) fn clamp_gc_deadline_on_activity(
    current_deadline: tokio::time::Instant,
    last_run: tokio::time::Instant,
    base: Duration,
) -> tokio::time::Instant {
    current_deadline.min(last_run + base)
}

#[cfg(test)]
mod adaptive_gc_tests {
    use super::*;

    #[tokio::test]
    async fn dropping_memory_releases_idle_notification_workers() {
        let dir = tempfile::tempdir().unwrap();
        let svc = MemoryService::open(dir.path().to_owned(), "test", false, false).unwrap();
        let status = Arc::downgrade(&svc.status_dirty);
        let vectors = Arc::downgrade(&svc.vector_sync_dirty);
        svc.start_background();
        drop(svc);
        tokio::time::timeout(Duration::from_secs(5), async {
            while status.strong_count() != 0 || vectors.strong_count() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("idle notification workers survived their service");
    }

    #[test]
    fn adaptive_gc_delay_backs_off_to_cap_and_honors_wal_purge_and_inbox_cap() {
        let base = Duration::from_secs(60);
        let hour = Duration::from_secs(3_600);
        let d1 = next_gc_delay(base, base, false, hour);
        assert_eq!(d1, Duration::from_secs(120));
        let d2 = next_gc_delay(base, d1, false, hour);
        assert_eq!(d2, Duration::from_secs(240));
        // Inbox expiry cap (e.g. 180s) bounds backoff immediately.
        let inbox_capped = next_gc_delay(base, d2, false, Duration::from_secs(180));
        assert_eq!(inbox_capped, Duration::from_secs(180));
        // Pending WAL purge (cap == base) or error/compaction snaps immediately to 60s.
        assert_eq!(next_gc_delay(base, d2, false, base), base);
        assert_eq!(next_gc_delay(base, d2, true, hour), base);
    }

    #[tokio::test(start_paused = true)]
    async fn continuous_status_activity_never_starves_gc_deadline() {
        let base = Duration::from_secs(60);
        let last_run = tokio::time::Instant::now();
        // When backed off to 1h, activity pulls deadline back to last_run + 60s.
        let backed_off = last_run + Duration::from_secs(3_600);
        let clamped = clamp_gc_deadline_on_activity(backed_off, last_run, base);
        assert_eq!(clamped, last_run + base);

        // Repeated status changes every 10s NEVER push the deadline past last_run + 60s.
        let mut deadline = last_run + base;
        for _ in 0..5 {
            tokio::time::advance(Duration::from_secs(10)).await;
            deadline = clamp_gc_deadline_on_activity(deadline, last_run, base);
            assert_eq!(deadline, last_run + base);
        }
    }
}
