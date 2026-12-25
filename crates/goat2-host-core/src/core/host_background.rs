//! The host's background loops (flushers, sweeps, monitors and samplers): [Host] methods moved out of `core/mod.rs` unchanged (PART_HOT W3 slice 8).

use super::*;

impl Host {
    /// Lane A batches in-run card writes until `flush`. P4-B: the flusher sleeps until the store
    /// has something to write (0 Hz idle), then gives it 500 ms to batch.
    pub(super) fn spawn_flusher(&self) {
        let host = self.clone();
        let wake = Arc::new(tokio::sync::Notify::new());
        let waker = wake.clone();
        let parks = self
            .inner
            .store
            .set_flush_waker(Arc::new(move || waker.notify_one()));
        let task = tokio::spawn(async move {
            loop {
                if parks {
                    wake.notified().await;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                let store = host.inner.store.clone();
                if let Ok(Err(err)) = tokio::task::spawn_blocking(move || store.flush()).await {
                    tracing::warn!(target: "goat2_host_core::core", %err, "card flush failed");
                }
            }
        });
        self.track(&task);
    }

    /// The attachment uploads (C5-36).
    pub fn attachment_uploads(&self) -> Arc<crate::assets::uploads::AttachmentUploads> {
        self.inner.files.uploads().clone()
    }

    /// One pending upload sweep now (the periodic task runs the same): first the draft bindings
    /// an hour old that no input here is making, settled from their thread logs, then the sweep.
    pub async fn sweep_attachment_uploads(&self) -> crate::assets::uploads::SweepReport {
        self.sweep_attachment_uploads_settling(Some(
            crate::assets::uploads::PARTIAL_UPLOAD_MAX_AGE_MS,
        ))
        .await
    }

    pub(super) async fn sweep_attachment_uploads_settling(
        &self,
        older_than_ms: Option<u64>,
    ) -> crate::assets::uploads::SweepReport {
        commands::settle_tentative_bindings(self, older_than_ms).await;
        let uploads = self.inner.files.uploads().clone();
        tokio::task::spawn_blocking(move || uploads.sweep())
            .await
            .unwrap_or_default()
    }

    /// Sweep at startup, then every 15 minutes while busy or every hour after two idle passes.
    /// An abandoned partial becomes eligible after an hour and is removed within one idle period.
    pub(super) fn spawn_upload_sweep(&self) {
        let host = self.clone();
        let task = tokio::spawn(async move {
            let mut scan = goat2_host_kit::scan_loop::AdaptiveScanLoop::new(
                goat2_host_kit::scan_loop::ScanCadence {
                    active: crate::assets::uploads::SWEEP_INTERVAL,
                    idle: Duration::from_millis(crate::assets::uploads::PARTIAL_UPLOAD_MAX_AGE_MS),
                    idle_streak: 2,
                },
                Arc::new(tokio::sync::Notify::new()),
            );
            // At startup every draft binding left by the last run is settled, whatever its age
            // (nothing of this process is binding yet).
            let mut older_than_ms = None;
            loop {
                scan.next_pass().await;
                let swept = host.sweep_attachment_uploads_settling(older_than_ms).await;
                older_than_ms = Some(crate::assets::uploads::PARTIAL_UPLOAD_MAX_AGE_MS);
                let busy = swept != crate::assets::uploads::SweepReport::default()
                    || host.attachment_uploads().uploads_in_progress() > 0
                    || *host.inner.sched.watch_active().borrow() > 0;
                scan.record(busy);
                if swept != crate::assets::uploads::SweepReport::default() {
                    tracing::info!(
                        target: "goat2_host_core::core",
                        uploads = swept.uploads,
                        parts = swept.parts,
                        "pending attachment uploads removed"
                    );
                }
            }
        });
        self.track(&task);
    }

    /// Hourly sweep of expired one-use secret refs and shell secret files (v1
    /// `SecretRequests.ts:644-648`). Startup already runs one sweep inside `SecretRequests::new`.
    pub(super) fn spawn_secret_sweep(&self) {
        const INTERVAL: Duration = Duration::from_secs(60 * 60);
        let host = self.clone();
        let task = tokio::spawn(async move {
            let mut tick =
                tokio::time::interval_at(tokio::time::Instant::now() + INTERVAL, INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                if let Some(secrets) = host.secret_requests() {
                    let secrets = secrets.clone();
                    let _ = tokio::task::spawn_blocking(move || secrets.sweep()).await;
                }
            }
        });
        self.track(&task);
    }

    /// P1:281 (GOAT 1 #3236 / P0-01.4): keeps every project's repository identity filled from its configured
    /// git remote, without credentials ([crate::projects::repository_identity]).
    pub(super) fn spawn_repository_identity_sync(&self) {
        let Ok(projects) = self.inner.forge.projects() else {
            return;
        };
        let task = tokio::spawn(
            crate::projects::repository_identity::sync_repository_identities(
                Arc::downgrade(projects),
                projects.subscribe(),
            ),
        );
        self.track(&task);
    }

    /// Keeps the repository key of every card folder known, for cards served to other machines
    /// ([repository_keys]).
    pub(super) fn spawn_repository_keys(&self) {
        let task = tokio::spawn(repository_keys::sync(Arc::downgrade(&self.inner)));
        self.track(&task);
    }

    /// Startup, reactive (project update), and periodic fast-forward-only `auto_pull` sweep for
    /// projects with `auto_pull == Some(true)`. Projects without `auto_pull == Some(true)` are
    /// skipped without invoking git.
    pub(super) fn spawn_auto_pull_sweep(&self) {
        let Some(every) = self.inner.opts.auto_pull_sweep else {
            return;
        };
        let Ok(projects) = self.inner.forge.projects() else {
            return;
        };
        let mut projects_rx = projects.subscribe();
        let weak = Arc::downgrade(&self.inner);
        let task = tokio::spawn(async move {
            let mut known_enabled: HashSet<goat2_contracts::ProjectId> = projects_rx
                .borrow()
                .iter()
                .filter(|p| p.auto_pull == Some(true) && p.archived_at.is_none())
                .map(|p| p.id.clone())
                .collect();

            // Initial startup sweep for projects already configured with `auto_pull == Some(true)`.
            if !known_enabled.is_empty()
                && let Some(inner) = weak.upgrade()
            {
                let host = Host { inner };
                let _ = crate::projects::auto_pull::sweep_auto_pull(&host).await;
            }

            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        let Some(inner) = weak.upgrade() else { return };
                        let host = Host { inner };
                        if host.is_shutting_down() {
                            return;
                        }
                        let _ = crate::projects::auto_pull::sweep_auto_pull(&host).await;
                    }
                    changed = projects_rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        let current_enabled: HashSet<goat2_contracts::ProjectId> = projects_rx
                            .borrow()
                            .iter()
                            .filter(|p| p.auto_pull == Some(true) && p.archived_at.is_none())
                            .map(|p| p.id.clone())
                            .collect();
                        let newly_enabled: Vec<goat2_contracts::ProjectId> = current_enabled
                            .difference(&known_enabled)
                            .cloned()
                            .collect();
                        known_enabled = current_enabled;
                        if newly_enabled.is_empty() {
                            continue;
                        }
                        let Some(inner) = weak.upgrade() else { return };
                        let host = Host { inner };
                        if host.is_shutting_down() {
                            return;
                        }
                        for project_id in newly_enabled {
                            let _ = crate::projects::auto_pull::run_auto_pull_for_project_id(
                                &host,
                                &project_id,
                            )
                            .await;
                        }
                    }
                }
            }
        });
        self.track(&task);
    }

    /// The agent cursor's frame flusher: sleeps until a held snapshot is due (no timer at rest).
    pub(super) fn spawn_cursor_flusher(&self) {
        let task = tokio::spawn(self.inner.screen.cursor().clone().run());
        self.track(&task);
    }

    /// TTL sweep after 10 minutes, then every 10 minutes while busy or 30 minutes after two idle passes.
    /// Holds only a `Weak<Inner>` and is registered via `self.track(&task)` so it stops cleanly
    /// when `Host` shuts down or drops.
    pub(super) fn spawn_external_mailbox_sweeper(&self) {
        let weak = Arc::downgrade(&self.inner);
        let task = tokio::spawn(async move {
            let active = Duration::from_secs(10 * 60);
            let mut scan = goat2_host_kit::scan_loop::AdaptiveScanLoop::new(
                goat2_host_kit::scan_loop::ScanCadence {
                    active,
                    idle: Duration::from_secs(30 * 60),
                    idle_streak: 2,
                },
                Arc::new(tokio::sync::Notify::new()),
            )
            .with_first_pass_after(active);
            loop {
                scan.next_pass().await;
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                let busy = match inner
                    .mcp
                    .external_mailboxes()
                    .sweep_expired(external_mailbox::now_unix_ms())
                {
                    Ok(count) => count > 0,
                    Err(err) => {
                        tracing::warn!(target: "goat2_host_core::core", error = ?err, "periodic external mailbox TTL sweep failed");
                        true
                    }
                };
                scan.record(busy);
            }
        });
        self.track(&task);
    }

    /// The host-owned agent cursor phases (`screen_run` P3-S and computer use P3-U report host calls,
    /// points and ends here; the bot's `screen.cursor.*` cell API reads and toggles it).
    pub fn cursor_phases(&self) -> crate::cursor::ScreenCursorPhases {
        self.inner.screen.cursor_phases().clone()
    }

    /// Toggles agent-requested native cursor visibility (`screen.cursor.setEnabled`) on both the
    /// cursor phase tracker and the configured desktop app engine.
    pub async fn set_agent_cursor_enabled(&self, run_id: &str, enabled: bool) -> bool {
        self.inner
            .screen
            .cursor_phases()
            .set_enabled(run_id, enabled);
        let overlay_enabled = self.inner.screen.cursor_phases().native_overlay_enabled();
        self.inner
            .screen
            .supervisor()
            .set_agent_cursor_enabled(overlay_enabled)
            .await
    }

    /// Clears per-run cursor state synchronously when a run finishes and asynchronously restores
    /// native cursor visibility if no other active run has disabled it (without blocking run-end
    /// publication or the thread fence lock).
    pub fn finish_cursor_run(&self, run_id: &str) {
        self.inner.screen.cursor_phases().finish_run(run_id);
        self.inner.screen.supervisor().finish_cursor_run(run_id);
        let host = self.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                // Re-read the live multi-run overlay state inside the task so a delayed run-end
                // cleanup cannot clobber a newer `setEnabled(false)` from another active run.
                let overlay_enabled = host.inner.screen.cursor_phases().native_overlay_enabled();
                let _ = host
                    .inner
                    .screen
                    .supervisor()
                    .set_agent_cursor_enabled(overlay_enabled)
                    .await;
            });
        }
    }

    pub(super) fn spawn_memory_sampler(&self) {
        struct CancelOnDrop(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for CancelOnDrop {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::Release);
            }
        }
        let host = self.clone();
        let wake = self
            .inner
            .engine_groups_hook
            .lock()
            .expect("hook")
            .wake
            .clone();
        let task = tokio::spawn(async move {
            // P4-B 0 Hz idle: parked (no timer) while no engine session is registered; the first
            // sample comes one period after a session registers (engine_groups_changed wakes it).
            let mut tick =
                goat2_host_kit::util::GatedInterval::new(host.inner.opts.memory_sample, wake);
            let has_sessions = || !host.inner.sessions.lock().expect("sessions").is_empty();
            // Run on the blocking pool so `/bin/ps` never stalls a Tokio async worker thread,
            // and never start a second sample while a slow one is still running.
            let mut stuck: Option<tokio::task::JoinHandle<()>> = None;
            loop {
                tick.tick(has_sessions).await;
                if stuck.as_ref().is_some_and(|handle| !handle.is_finished()) {
                    continue;
                }
                let sampler = host.clone();
                let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let guard = CancelOnDrop(cancelled.clone());
                let sample_cancelled = cancelled.clone();
                let mut read = tokio::task::spawn_blocking(move || {
                    sampler
                        .sample_memory_inner(read_os_group_rss_snapshot, Some(&sample_cancelled));
                });
                match tokio::time::timeout(Duration::from_secs(10), &mut read).await {
                    Ok(_) => {
                        drop(guard);
                        stuck = None;
                    }
                    Err(_) => {
                        // Drop guard marks `cancelled = true` so the late blocking read cannot
                        // act on >10 s old RSS data once it finishes.
                        drop(guard);
                        stuck = Some(read);
                    }
                }
            }
        });
        self.track(&task);
    }

    /// Read this machine every pressure interval (v1 HostPressureMonitor: 30 s) and hand the
    /// level to run admission. The first reading is taken at once; a level only rises after
    /// the sustain time, so a fresh host admits runs as before.
    /// Keep the fleet's work counters (R-E slice F): seeded from the stored cards, then updated per card change; a
    /// Start the code-mode sandbox probe off the request path. Code mode stays off while it runs
    /// (gate reason `windows_sandbox_probe_pending`); its outcome is logged to the host log and the
    /// providers list is republished, so a failure shows as the Auto code-mode note.
    pub(super) fn spawn_sandbox_probe(&self) {
        let runner = self
            .inner
            .opts
            .sandbox_probe_runner
            .clone()
            .or_else(platform_sandbox_probe);
        let Some(runner) = runner else {
            return;
        };
        let state = self.inner.screen.sandbox_probe().clone();
        state.mark_pending();
        let probe = runner(
            state,
            self.inner.screen.supervisor().helper_path().to_path_buf(),
        );
        let weak = Arc::downgrade(&self.inner);
        let task = tokio::spawn(async move {
            let result = probe.await;
            let Some(inner) = weak.upgrade() else { return };
            let host = Host { inner };
            host.note_sandbox_probe(result);
        });
        self.track(&task);
    }

    pub(super) fn note_sandbox_probe(&self, result: Result<(), String>) {
        let tag = crate::screen::win_sandbox::sandbox_tag();
        match &result {
            Ok(()) => {
                tracing::info!(target: "goat2_host_core::core", sandbox = tag, "code mode sandbox probe passed")
            }
            Err(reason) => tracing::warn!(
                target: "goat2_host_core::core",
                sandbox = tag,
                %reason,
                "code mode is off: the sandbox probe failed"
            ),
        }
        if let Some(diag) = self.inner.diagnostics.as_ref() {
            let (level, message, reason) = match &result {
                Ok(()) => (
                    crate::diagnostics::HostLogLevel::Info,
                    "code mode sandbox probe passed",
                    None,
                ),
                Err(reason) => (
                    crate::diagnostics::HostLogLevel::Warn,
                    "code mode is off: the sandbox probe failed",
                    Some(reason.clone()),
                ),
            };
            diag.host_log().record(
                level,
                "sandbox",
                message,
                Some(serde_json::json!({ "sandbox": tag, "reason": reason })),
            );
        }
        self.inner.providers.publish(self);
    }

    /// Keep the fleet's work counters (R-E slice F) and the authoritative thread counters (P1): seeded from the
    /// stored cards under the store's index epoch, then updated per card change; a lagged or reset card feed, and a
    /// periodic reconcile ([FLEET_COUNTERS_RECONCILE]), rebuild from the store (counterSeq steps only on drift).
    /// Cards are counted as served (fence and `unread` overlaid). Fleet subscribers wake only when a count changes.
    pub(super) fn spawn_fleet_work(&self) {
        let weak = Arc::downgrade(&self.inner);
        let data_dir = self.inner.opts.data_dir.clone();
        let task = tokio::spawn(async move {
            let store_epoch =
                tokio::task::spawn_blocking(move || live_heads_store_epoch(&data_dir))
                    .await
                    .ok()
                    .flatten();
            let mut rx = {
                let Some(inner) = weak.upgrade() else { return };
                // Subscribe before reading the index: no change falls between the two.
                let rx = inner.cards_tx.subscribe();
                let mut counter =
                    goat2_fleet::work::WorkCounter::with_store_epoch(inner.store.index_epoch());
                let cards = served_store_cards(inner).await;
                counter.reset(cards.iter());
                // The tracker's node id is filled in when served (the machine id is read later, beside the first
                // pressure reading); the content hash does not cover it.
                let heads = store_epoch.map(|store_epoch| {
                    let mut heads = goat2_mesh::live_heads::LiveHeadTracker::new(
                        String::new(),
                        store_epoch,
                        goat2_mesh::live_heads::DEFAULT_LIVE_HEADS_PER_MACHINE,
                    );
                    heads.reset(live_cards(&cards));
                    heads
                });
                let Some(inner) = weak.upgrade() else { return };
                inner.mesh.with_fleet_work(|work| *work = Some(counter));
                inner.mesh.with_live_heads(|live| *live = heads);
                inner.sched.touch();
                rx
            };
            let mut reconcile = tokio::time::interval_at(
                tokio::time::Instant::now() + FLEET_COUNTERS_RECONCILE,
                FLEET_COUNTERS_RECONCILE,
            );
            reconcile.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                let msg = tokio::select! {
                    msg = rx.recv() => Some(msg),
                    _ = reconcile.tick() => None,
                };
                let Some(inner) = weak.upgrade() else { return };
                let Some(msg) = msg else {
                    // Periodic reconcile: counters can never drift from the store for long.
                    let cards = served_store_cards(inner.clone()).await;
                    let epoch = inner.store.index_epoch();
                    reset_live_heads(&inner, &cards);
                    let Some(changed) = inner.mesh.with_fleet_work(|guard| {
                        let counter = guard.as_mut()?;
                        let epoch_changed = counter.set_store_epoch(epoch);
                        Some(counter.reset(cards.iter()) || epoch_changed)
                    }) else {
                        return;
                    };
                    if changed {
                        tracing::warn!(target: "goat2_host_core::core", "fleet thread counters drifted from the store: rebuilt");
                        inner.sched.touch();
                    }
                    continue;
                };
                // Cards are counted as clients see them, so a fenced thread (C5-3) counts as
                // stopped and an unread finished one as unread. Both are read before the counter's
                // lock, never under it.
                let served = match &msg {
                    Ok(update) if !update.cards().is_empty() => {
                        serve_counted(inner.clone(), update.cards().to_vec()).await
                    }
                    _ => Vec::new(),
                };
                let reread = if matches!(
                    msg,
                    Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_))
                ) {
                    Some(served_store_cards(inner.clone()).await)
                } else {
                    None
                };
                // Live heads move with the counters (token streaming inside a 30 s bucket changes nothing).
                inner.mesh.with_live_heads(|guard| {
                    if let Some(heads) = guard.as_mut() {
                        match &msg {
                            Ok(update) if !update.cards().is_empty() => {
                                for card in &served {
                                    if card.archived_at.is_some() {
                                        heads.card_removed(&card.id);
                                    } else {
                                        heads.card_changed(card);
                                    }
                                }
                            }
                            Ok(CardUpdate::Removed { thread_id, .. }) => {
                                heads.card_removed(thread_id);
                            }
                            _ => {
                                if let Some(cards) = reread.as_ref() {
                                    heads.reset(live_cards(cards));
                                }
                            }
                        }
                    }
                });
                let Some(changed) = inner.mesh.with_fleet_work(|guard| {
                    let counter = guard.as_mut()?;
                    Some(match msg {
                        Ok(update) if !update.cards().is_empty() => {
                            // Every card is counted, so this does not stop at the first change.
                            let mut any = false;
                            for card in &served {
                                any |= counter.update(card);
                            }
                            any
                        }
                        Ok(CardUpdate::Removed {
                            thread_id,
                            card_seq,
                        }) => counter.remove(thread_id.as_str(), card_seq),
                        // Cards were missed (this receiver or the host's card relay fell
                        // behind): count again from the store.
                        Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                            counter.reset(reread.iter().flatten())
                        }
                        Ok(_) => false,
                        Err(broadcast::error::RecvError::Closed) => return None,
                    })
                }) else {
                    return;
                };
                if changed {
                    inner.sched.touch();
                }
            }
        });
        self.track(&task);
    }

    /// This machine's work counters as lane C's FleetMachineWork; None until they are seeded.
    pub fn fleet_work(&self) -> Option<goat2_contracts::FleetMachineWork> {
        self.inner
            .mesh
            .with_fleet_work(|work| work.as_ref().map(|c| c.work()))
    }

    /// This machine's live heads announcement (Plane ①) under its machine id; None until the heads are seeded and
    /// the machine id is known.
    pub fn live_heads_poke(&self) -> Option<goat2_mesh::live_heads::LiveHeadPoke> {
        let node_id = self
            .inner
            .mesh
            .machine()
            .get()?
            .as_ref()
            .ok()?
            .node_id
            .clone();
        let mut poke = self
            .inner
            .mesh
            .with_live_heads(|heads| heads.as_ref().map(|heads| heads.poke()))?;
        poke.node_id = node_id;
        Some(poke)
    }

    /// This machine's whole live heads digest under its machine id (see [Self::live_heads_poke]).
    pub fn live_heads_digest(&self) -> Option<goat2_mesh::live_heads::LiveHeadDigest> {
        let node_id = self
            .inner
            .mesh
            .machine()
            .get()?
            .as_ref()
            .ok()?
            .node_id
            .clone();
        let mut digest = self
            .inner
            .mesh
            .with_live_heads(|heads| heads.as_ref().map(|heads| heads.digest()))?;
        digest.node_id = node_id;
        Some(digest)
    }

    /// This machine's live heads deltas after `(store_epoch, digest_seq)` under its machine id, when the tracker
    /// still keeps them all (see [goat2_mesh::live_heads::LiveHeadTracker::deltas_since]).
    pub fn live_heads_deltas_since(
        &self,
        store_epoch: u64,
        digest_seq: u64,
    ) -> Option<Vec<goat2_mesh::live_heads::LiveHeadDelta>> {
        let node_id = self
            .inner
            .mesh
            .machine()
            .get()?
            .as_ref()
            .ok()?
            .node_id
            .clone();
        let mut deltas = self.inner.mesh.with_live_heads(|heads| {
            heads
                .as_ref()
                .and_then(|heads| heads.deltas_since(store_epoch, digest_seq))
        })?;
        for delta in &mut deltas {
            delta.node_id.clone_from(&node_id);
        }
        Some(deltas)
    }

    pub(super) fn spawn_pressure_monitor(&self) {
        // This machine's id and name for the fleet feed, read once beside the first pressure
        // reading: the persisted device id (v1 environment-id, made once into the data dir) and
        // v1's environment label (the probe runs scutil or hostnamectl, up to 5 s). Fleet
        // subscribers wake when it lands; without an id the fleet feed stays off.
        let named = self.clone();
        let data_dir = self.inner.opts.data_dir.clone();
        let label = tokio::spawn(async move {
            let pen_dir = data_dir.clone();
            let read = tokio::task::spawn_blocking(move || {
                let id = goat2_fleet::identity::device_id(&data_dir, || {
                    uuid::Uuid::new_v4().to_string()
                });
                id.map(|id| goat2_fleet::machine_ref(&id, &goat2_fleet::label::machine_label()))
            });
            let machine = match read.await {
                Ok(Ok(Some(machine))) => Ok(machine),
                Ok(Ok(None)) => Err("this machine's device id (environment-id in the data folder) is not a valid machine id".to_owned()),
                Ok(Err(error)) => Err(format!("this machine's device id cannot be read: {error}")),
                Err(error) => Err(format!("this machine's device id was not read: {error}")),
            };
            if let Err(reason) = &machine {
                tracing::warn!(target: "goat2_host_core::core", %reason, "fleet feed off");
            }
            let _ = named.inner.mesh.machine().set(machine);
            named.inner.sched.touch();
            // The machine name chosen in Pen names the fleet row from the start (#5795).
            let ticket = named.inner.mesh.machine_name().ticket();
            let chosen = crate::identity::confirmed_machine_name_once_up(
                &pen_dir,
                crate::identity::STARTUP_PEN_WAITS,
            )
            .await;
            named.note_machine_identity(ticket, chosen);
        });
        self.track(&label);
        let host = self.clone();
        let sampler: Arc<dyn crate::pressure::Sampler> = match &self.inner.opts.pressure_sampler {
            Some(sampler) => sampler.clone(),
            None => Arc::new(crate::pressure::SystemSampler::new(
                self.inner.opts.data_dir.clone(),
                Some(self.inner.stall.clone()),
            )),
        };
        let configured = self.inner.opts.pressure_interval;
        let disk_split = self.disk_preflight_enabled();
        let adaptive = self.adaptive_resource_sampling_enabled();
        let clock_origin = tokio::time::Instant::now();
        if disk_split {
            self.spawn_disk_monitor(clock_origin);
        }
        let events = self.inner.pressure.refresh_events();
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        if adaptive {
            let events = events.clone();
            let watcher = tokio::spawn(goat2_host_kit::pressure_events::watch(events));
            self.track(&watcher);
        }
        let task = tokio::spawn(async move {
            let mut schedule =
                pressure_schedule::Schedule::new(clock_origin, (!adaptive).then_some(configured));
            let mut active = host.inner.sched.watch_active();
            let mut was_active = *active.borrow_and_update() > 0;
            // At most one blocking read, including one that has timed out.
            let mut stuck = None;
            let mut last_start: Option<tokio::time::Instant> = None;
            loop {
                if !pressure_schedule::wait_for_sample(
                    &mut schedule,
                    &mut active,
                    &mut was_active,
                    &events,
                    adaptive,
                    last_start,
                    &mut stuck,
                )
                .await
                {
                    return;
                }
                last_start = Some(tokio::time::Instant::now());
                let sampler = sampler.clone();
                let expected = schedule.interval();
                let sample =
                    pressure_schedule::read_once(&mut stuck, Duration::from_secs(10), move || {
                        let sample = if disk_split {
                            sampler.sample_resources()
                        } else {
                            sampler.sample()
                        };
                        let battery = if adaptive {
                            goat2_host_kit::power::on_battery()
                        } else {
                            None
                        };
                        (sample, battery)
                    })
                    .await;
                if let Some((sample, battery)) = sample {
                    if disk_split {
                        host.pressure_resources_at_interval(&sample, expected);
                    } else {
                        host.pressure_reading_at_interval(&sample, expected);
                    }
                    let pending = adaptive
                        && (crate::pressure::classify(
                            &sample,
                            &host.inner.opts.pressure_settings,
                            1.0,
                        )
                        .0 != crate::pressure::Level::Ok
                            || host.pressure().level != crate::pressure::Level::Ok
                            || host
                                .inner
                                .pressure
                                .monitor()
                                .has_pending_stalls(std::time::SystemTime::now()));
                    was_active = *active.borrow_and_update() > 0;
                    schedule.sampled(tokio::time::Instant::now(), was_active, pending, battery);
                    if host.new_run_pressure_held() {
                        schedule.cap_hard_hold(tokio::time::Instant::now());
                    }
                } else {
                    schedule.defer(tokio::time::Instant::now(), host.new_run_pressure_held());
                }
            }
        });
        self.track(&task);
    }
}

/// How often the fleet's thread counters are rebuilt from the store to repair any drift (P1); a rebuild that finds
/// none sends nothing.
const FLEET_COUNTERS_RECONCILE: Duration = Duration::from_secs(300);

/// A card as the fleet counters count it: fence overlaid and `unread` served. A finished thread whose newest
/// news is not cached yet is served with its log read (bounded, off the runtime, then cached); any other from memory.
fn serve_counted_blocking(
    host: &Host,
    card: goat2_contracts::ThreadCard,
) -> goat2_contracts::ThreadCard {
    let card = host.inner.with_fence(card);
    let (served, unknown) = crate::bot::attention::serve_snapshot(host, card.clone());
    if unknown && goat2_fleet::work::thread_tally(&served).completed {
        crate::bot::attention::serve(host, card)
    } else {
        served
    }
}

async fn serve_counted(
    inner: Arc<Inner>,
    cards: Vec<Arc<goat2_contracts::ThreadCard>>,
) -> Vec<goat2_contracts::ThreadCard> {
    let host = Host { inner };
    let serve = move |card: Arc<_>| serve_counted_blocking(&host, Arc::unwrap_or_clone(card));
    match tokio::task::spawn_blocking(move || cards.into_iter().map(serve).collect()).await {
        Ok(cards) => cards,
        Err(err) => {
            tracing::warn!(target: "goat2_host_core::core", %err, "serving cards for the fleet counters failed");
            std::panic::resume_unwind(err.into_panic())
        }
    }
}

/// Every stored card as [serve_counted] serves it (startup, a missed card, the periodic reconcile).
async fn served_store_cards(inner: Arc<Inner>) -> Vec<goat2_contracts::ThreadCard> {
    let read = tokio::task::spawn_blocking(move || {
        let host = Host { inner };
        host.inner
            .store
            .cards()
            .into_iter()
            .map(|card| serve_counted_blocking(&host, card))
            .collect::<Vec<_>>()
    })
    .await;
    match read {
        Ok(cards) => cards,
        Err(err) => std::panic::resume_unwind(err.into_panic()),
    }
}

/// The cards that may have a live head: archived threads never show as running in the fleet.
fn live_cards(
    cards: &[goat2_contracts::ThreadCard],
) -> impl Iterator<Item = &goat2_contracts::ThreadCard> {
    cards.iter().filter(|card| card.archived_at.is_none())
}

fn reset_live_heads(inner: &Inner, cards: &[goat2_contracts::ThreadCard]) {
    inner.mesh.with_live_heads(|heads| {
        if let Some(heads) = heads.as_mut() {
            heads.reset(live_cards(cards));
        }
    });
}

/// The live heads file holding the last store epoch this host announced.
const LIVE_HEADS_EPOCH_FILE: &str = "live-heads-epoch";

/// Largest epoch the fleet contract carries exactly (`MAX_SAFE_WIRE_INTEGER`).
const MAX_LIVE_HEADS_EPOCH: u64 = (1 << 53) - 1;

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .min(MAX_LIVE_HEADS_EPOCH)
}

/// The live heads store epoch for this start: the start time in ms, kept above the last one this data dir used so a
/// clock that stepped back never makes a hub read the new heads as stale (`LiveHeadTracker::new`). The new epoch is
/// written to a temporary file, synced and renamed over the old one before it is used, so a crash leaves either the
/// old or the new value. None when that cannot be done (the file is unreadable or holds no number, or the write
/// fails): this host then announces no live heads rather than an epoch that might go backwards.
pub(crate) fn live_heads_store_epoch(data_dir: &std::path::Path) -> Option<u64> {
    let path = data_dir.join(LIVE_HEADS_EPOCH_FILE);
    let last = match std::fs::read_to_string(&path) {
        Ok(text) => text.trim().parse::<u64>().ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(0),
        Err(_) => None,
    };
    let Some(last) = last else {
        tracing::warn!(target: "goat2_host_core::core", file = LIVE_HEADS_EPOCH_FILE, "live heads epoch file unreadable: live heads are off");
        return None;
    };
    if last >= MAX_LIVE_HEADS_EPOCH {
        tracing::warn!(target: "goat2_host_core::core", "live heads epoch exhausted: live heads are off");
        return None;
    }
    let epoch = now_epoch_ms().max(last + 1);
    let write = || -> std::io::Result<()> {
        use std::io::Write as _;
        let tmp = data_dir.join(format!("{LIVE_HEADS_EPOCH_FILE}.tmp"));
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(epoch.to_string().as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, &path)?;
        #[cfg(unix)]
        std::fs::File::open(data_dir)?.sync_all()?;
        Ok(())
    };
    if write().is_err() {
        tracing::warn!(target: "goat2_host_core::core", file = LIVE_HEADS_EPOCH_FILE, "live heads epoch not saved: live heads are off");
        return None;
    }
    Some(epoch)
}

#[cfg(test)]
mod live_heads_epoch_tests {
    #[test]
    fn the_store_epoch_grows_on_every_start_even_when_the_clock_steps_back() {
        let dir = tempfile::tempdir().unwrap();
        let first = super::live_heads_store_epoch(dir.path()).unwrap();
        let second = super::live_heads_store_epoch(dir.path()).unwrap();
        assert!(second > first);
        // a clock far behind the last epoch used: the epoch still grows
        let ahead = super::now_epoch_ms() + 3_600_000;
        std::fs::write(
            dir.path().join(super::LIVE_HEADS_EPOCH_FILE),
            ahead.to_string(),
        )
        .unwrap();
        assert_eq!(super::live_heads_store_epoch(dir.path()), Some(ahead + 1));
        assert!(
            !dir.path()
                .join(format!("{}.tmp", super::LIVE_HEADS_EPOCH_FILE))
                .exists()
        );
    }

    #[test]
    fn an_unreadable_or_unwritable_epoch_turns_live_heads_off() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(super::LIVE_HEADS_EPOCH_FILE);
        std::fs::write(&file, "garbage").unwrap();
        assert_eq!(super::live_heads_store_epoch(dir.path()), None);
        // the file is left as it was: nothing guesses a lower epoch over it
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "garbage");
        assert_eq!(
            super::live_heads_store_epoch(&dir.path().join("missing-dir")),
            None
        );
    }
}
