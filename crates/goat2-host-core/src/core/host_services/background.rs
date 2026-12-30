//! Background maintenance, storage reclaim, MCP telemetry, and memory v2 subsystems on [Host].

use super::*;
use crate::diagnostics::{
    self, HostLogLevel, LiveEngine, McpTelemetrySnapshot,
    mcp_telemetry::{ProcessTable, system_exe_kind},
    reclaim::{self, AreaReport, Context, Gate, ThreadUse},
};
use crate::memory::dream::{
    DreamActiveProviderHint, DreamFactoryLookup, await_memory_inventory_for, memory_inventory,
    memory_probes_current_for,
};

/// A tick of the thread compaction as the storage cleanup reports it.
pub(in crate::core) fn record_cold_tick(report: &mut AreaReport, tick: &crate::store::ColdTick) {
    let crate::store::ColdTick::Ran(totals) = tick else {
        report.consecutive_skips = report.consecutive_skips.saturating_add(1);
        return;
    };
    let sealed = totals
        .log_bytes_before
        .saturating_sub(totals.log_bytes_after);
    report.consecutive_skips = 0;
    report.bytes_before = totals.log_bytes_before + totals.loose_bytes_removed;
    // Without the packs, which hold the removed files compressed and what earlier passes packed.
    report.bytes_after = totals.log_bytes_after;
    report.bytes_reclaimed = sealed + totals.loose_bytes_removed;
    report.removed = totals.threads_compacted;
    let stuck = totals.threads_failed + totals.threads_skipped;
    report.remaining = totals.remaining + stuck;
    report.skipped = [
        ("skipped", totals.threads_skipped),
        ("failed", totals.threads_failed),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .map(|(why, n)| (why.to_owned(), n))
    .collect();
    if totals.threads_compacted > 0 {
        report.last_progress_at = report.last_pass_at;
    }
    report.consecutive_stalls = if totals.threads_compacted == 0 && report.remaining > 0 {
        report.consecutive_stalls.saturating_add(1)
    } else {
        0
    };
    // Such a thread is left alone for a day, so the ticks in between, and other threads that are
    // compacted, say nothing about it.
    if stuck > 0 {
        report.stuck_since = report.stuck_since.or(report.last_pass_at);
        report.last_stuck_at = report.last_pass_at;
    } else {
        let since = report.last_pass_at.zip(report.last_stuck_at);
        if since.is_none_or(|(now, last)| now.saturating_sub(last) > 2 * 24 * 60 * 60) {
            report.stuck_since = None;
        }
    }
}

struct HostDreamLookup(
    std::sync::Weak<Inner>,
    tokio::sync::Mutex<Option<tokio::time::Instant>>,
);

#[async_trait::async_trait]
impl DreamFactoryLookup for HostDreamLookup {
    async fn refresh_for_memory(&self) {
        let Some(inner) = self.0.upgrade() else {
            return;
        };
        let pinned_id = match inner.secrets.memory().dream_model_config() {
            goat2_contracts::MemoryDreamModelConfig {
                mode: goat2_contracts::MemoryDreamModelMode::Pinned,
                selection: Some(sel),
            } if !sel.instance_id.as_str().trim().is_empty() => {
                Some(sel.instance_id.as_str().trim().to_owned())
            }
            _ => None,
        };
        let host = Host { inner };
        let providers = &host.inner.providers;
        if providers
            .current()
            .is_some_and(|rows| memory_probes_current_for(&rows, pinned_id.as_deref()))
        {
            return;
        }
        let should_refresh = {
            let mut last = self.1.lock().await;
            if last.is_some_and(|at| at.elapsed() < Duration::from_secs(60)) {
                false
            } else {
                *last = Some(tokio::time::Instant::now());
                true
            }
        };
        if should_refresh {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            let probe = goat2_engine_api::ProbeOptions::default().with_refresh_models(true);
            if providers
                .refresh_for_command(&host, None, probe, deadline, deadline)
                .await
                .is_err()
            {
                tracing::warn!("Memory provider refresh unavailable");
            }
        }
        await_memory_inventory_for(providers.subscribe(), pinned_id.as_deref()).await;
    }

    fn list_provider_statuses(&self) -> Vec<goat2_contracts::ServerProviderEntry> {
        memory_inventory(self.0.upgrade().and_then(|h| h.providers.current()))
    }

    fn factory_for_start(
        &self,
        pid: &str,
    ) -> Option<(Arc<dyn EngineFactory>, goat2_engine_api::ProviderTarget)> {
        let (factory, target, _) = self.0.upgrade()?.providers.factory_for_start(pid).ok()?;
        Some((factory, target))
    }

    fn model_price_and_context(&self, model: &str) -> (Option<f64>, Option<u64>) {
        crate::providers::model_price_and_context(model)
    }

    fn validate_schema(&self, schema: &serde_json::Value, value: &serde_json::Value) -> bool {
        jsonschema::validator_for(schema).is_ok_and(|v| v.is_valid(value))
    }

    fn active_provider_hint(&self) -> Option<DreamActiveProviderHint> {
        let settings = self.0.upgrade()?.settings.get();
        DreamActiveProviderHint::from_selection(settings.text_generation_model_selection)
    }
}

impl Host {
    /// What only a real server starts (fake-engine test hosts do not): the pricing refresh, and this
    /// server's place in the machine's workspace lease registry (GOAT 1 #3703: every worktree lease,
    /// run hold and checkpoint restore is claimed there too, so a server of another data dir, Dev
    /// beside Nightly, stays out of the same folder). As v1 `holdWorkspaceLeaseRegistry`, a server
    /// never runs without it: no home or no registry refuses the start. Called before `start`.
    pub fn start_real_server_services(&self) -> Result<(), String> {
        let home = crate::config::home_dir().ok_or_else(|| {
            "no HOME (or USERPROFILE) for the workspace lease registry (~/.goat2/workspace-leases)"
                .to_owned()
        })?;
        crate::worktree::lease::join_registry(&crate::worktree::lease_registry::default_dir(
            &home,
        ))?;
        self.usage_ledger().start_pricing_refresh();
        let weak = self.downgrade();
        let reclaimer = self.diagnostics().map(|d| d.storage().reclaimer().clone());
        let threads = reclaimer.clone();
        self.track(&crate::store::spawn_cold_maintenance(
            move || {
                let host = weak.upgrade()?;
                let hold = crate::store::cold_tick_held_by(&host.pressure().reasons);
                (!host.is_shutting_down()).then(|| (host.inner.store.clone(), hold))
            },
            move |tick| {
                if let Some(reclaimer) = &threads {
                    reclaimer.record_threads(|report| record_cold_tick(report, &tick));
                }
            },
        ));
        if let Some(reclaimer) = reclaimer {
            let weak = self.downgrade();
            reclaimer.set_context(move || Some(weak.upgrade()?.storage_reclaim_context()));
            let weak = self.downgrade();
            self.track(&reclaim::spawn(reclaimer, move || {
                let host = weak.upgrade()?;
                if host.is_shutting_down() {
                    return None;
                }
                let context = host.storage_reclaim_context();
                let reasons = host.pressure().reasons;
                Some(Gate::of(context, &reasons))
            }));
        }
        // Periodic bounded FTS5 optimize/vacuum for `search.sqlite` (daily, rate-limited, idle-
        // and pressure-gated). Started only on real hosts (never fake-engine `start_paused` tests),
        // and reads `host.search_index()` lazily because `set_search` runs right after this call.
        {
            const SEARCH_COMPACT_INITIAL_DELAY: Duration = Duration::from_secs(10 * 60);
            const SEARCH_COMPACT_CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
            let weak = self.downgrade();
            self.track(&tokio::spawn(async move {
                let mut tick = tokio::time::interval_at(
                    tokio::time::Instant::now() + SEARCH_COMPACT_INITIAL_DELAY,
                    SEARCH_COMPACT_CHECK_EVERY,
                );
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    let Some(host) = weak.upgrade() else {
                        return;
                    };
                    if host.is_shutting_down() {
                        return;
                    }
                    let hold = crate::store::cold_tick_held_by(&host.pressure().reasons);
                    if !matches!(
                        hold,
                        crate::store::ColdHold::Clear | crate::store::ColdHold::Urgent
                    ) {
                        continue;
                    }
                    let Some(index) = host.search_index().cloned() else {
                        continue;
                    };
                    let _ = tokio::task::spawn_blocking(move || {
                        match index.maybe_compact_periodically(
                            crate::search::PERIODIC_COMPACT_INTERVAL,
                            crate::search::PERIODIC_COMPACT_IDLE_QUIET,
                            crate::search::PERIODIC_COMPACT_BUDGET,
                        ) {
                            Ok(Some(report)) => tracing::info!(
                                bytes_before = report.bytes_before,
                                bytes_after = report.bytes_after,
                                finished = report.finished,
                                budget_exhausted = report.budget_exhausted,
                                "periodic search index compaction"
                            ),
                            Ok(None) => {}
                            Err(why) => tracing::debug!(
                                %why,
                                "periodic search index compaction deferred"
                            ),
                        }
                    })
                    .await;
                }
            }));
        }
        Ok(())
    }

    /// Which provider conversations the threads run in, and which of them are in use now.
    pub(in crate::core) fn storage_reclaim_context(&self) -> Context {
        let live: HashSet<_> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .keys()
            .cloned()
            .collect();
        let conversations = self.inner.store.cards().into_iter().filter_map(|card| {
            let updated = chrono::DateTime::parse_from_rfc3339(&card.updated_at)
                .map_or_else(|_| std::time::SystemTime::now(), Into::into);
            let thread = ThreadUse {
                active: card.active_run_id.is_some() || live.contains(&card.id),
                updated,
            };
            Some((card.engine_ref?.id, thread))
        });
        // Threads can share a conversation: any one that uses it counts.
        let mut context = Context::default();
        for (id, thread) in conversations {
            let entry = context.conversations.entry(id).or_insert(thread);
            entry.active |= thread.active;
            entry.updated = entry.updated.max(thread.updated);
        }
        context
    }

    /// Per-server MCP telemetry for the live engine sessions and one process-table read (shared by
    /// concurrent callers for 2 s). Read-only.
    pub async fn mcp_telemetry_snapshot(&self) -> McpTelemetrySnapshot {
        // Copy the live sessions and release their lock before the telemetry lock or the scan.
        let live: Vec<LiveEngine> = {
            let sessions = self.inner.sessions.lock().expect("sessions");
            sessions
                .iter()
                .map(|(id, (pgen, session))| LiveEngine {
                    thread_id: id.as_str().to_owned(),
                    pgen: *pgen,
                    pgid: session
                        .process_group_id()
                        .and_then(|g| u32::try_from(g).ok())
                        .filter(|&g| g > 0),
                })
                .collect()
        };
        let telemetry = self.inner.mcp.mcp_telemetry().clone();
        let scan = {
            let (telemetry, live) = (telemetry.clone(), live.clone());
            tokio::task::spawn_blocking(move || {
                let table = telemetry.process_table();
                let now = chrono::Utc::now().timestamp_millis();
                telemetry.snapshot(&live, &table, &system_exe_kind, now)
            })
        };
        match scan.await {
            Ok(snapshot) => snapshot,
            Err(_) => telemetry.snapshot(
                &live,
                &ProcessTable::failed("process table read failed"),
                &system_exe_kind,
                chrono::Utc::now().timestamp_millis(),
            ),
        }
    }

    fn spawn_diag_loop<F, Fut>(&self, period: Duration, mut on_tick: F)
    where
        F: FnMut(crate::diagnostics::HostDiagnostics) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let Some(diag) = self.inner.diagnostics.clone() else {
            return;
        };
        let task = tokio::spawn(async move {
            let mut interval = goat2_host_kit::util::interval_after(period);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                on_tick(diag.clone()).await;
            }
        });
        self.track(&task);
    }

    pub(in crate::core) fn spawn_stray_scan_loop(&self) {
        self.spawn_diag_loop(Duration::from_secs(5 * 60), |diag| async move {
            let monitor = diag.strays().clone();
            let _ = tokio::task::spawn_blocking(move || monitor.scan()).await;
        });
    }

    /// Once an hour, one `forge_spend` host log line per GitHub credential with its GitHub API
    /// spend and top operations (RL-C1), from the running forge helper's counts. Nothing is
    /// logged while the helper is stopped or too old to count.
    pub(in crate::core) fn spawn_forge_spend_log_loop(&self) {
        let forge = self.inner.forge.host().clone();
        self.spawn_diag_loop(Duration::from_secs(3_600), move |diag| {
            let forge = forge.clone();
            async move {
                let entries =
                    diagnostics::forge_quota_diagnostics(&forge.forge_quota_with_spend().await);
                for entry in &entries {
                    if let Some(fields) = diagnostics::forge_spend_log_fields(entry) {
                        diag.host_log().record(
                            HostLogLevel::Info,
                            "forge_spend",
                            "GitHub API spend by operation",
                            Some(fields),
                        );
                    }
                }
            }
        });
    }

    pub(crate) fn start_memory_v2_subsystems(&self) {
        let memory = self.inner.secrets.memory().clone();
        let lookup = HostDreamLookup(Arc::downgrade(&self.inner), Default::default());
        crate::memory::install_memory_llm_bridge(&memory, Arc::new(lookup));
        let mem_for_providers = memory.clone();
        let mut providers_rx = self.inner.providers.subscribe();
        let provider_watch_task = tokio::spawn(async move {
            while providers_rx.changed().await.is_ok() {
                mem_for_providers.mark_status_dirty();
            }
        });
        self.track(&provider_watch_task);
        let boot_task = tokio::spawn(
            goat2_host_mesh::memory::sync::start_dream_boot_and_scheduler(
                memory.clone(),
                self.control_plane(),
                self.inner.mesh.pen_links_slot().clone(),
            ),
        );
        self.track(&boot_task);

        // Start 750ms-debounced recursive filesystem watcher on `<dataDir>/memory/`.
        if let Err(err) = memory.start_watcher(crate::memory::MemoryWatcherConfig::default()) {
            tracing::warn!(%err, "failed to start memory filesystem watcher");
        }
    }

    pub(in crate::core) fn spawn_memory_sync_trigger_loop(&self) {
        let task = tokio::spawn(goat2_host_mesh::memory::sync::run_memory_sync_trigger_loop(
            self.inner.secrets.memory().clone(),
            self.inner.mesh.pen_links_slot().clone(),
        ));
        self.track(&task);
    }
}
