//! Service handles, setters and accessors on [Host] (desk, devices, forge, SSH, fleet, ACP registry,
//! secrets, inbox, memory, diagnostics) and the memory/stray background loops; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// A tick of the thread compaction as the storage cleanup reports it.
pub(super) fn record_cold_tick(
    report: &mut crate::diagnostics::reclaim::AreaReport,
    tick: &crate::store::ColdTick,
) {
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

impl Host {
    /// The computer-use approval desk, when this host runs the real computer-use engine (C5-47).
    pub fn cua_desk(&self) -> Option<&Arc<crate::cua::desk::HostDesk>> {
        self.inner.opts.cua_desk.as_ref()
    }

    /// Host-managed simulator/emulator device service and streaming hub.
    pub fn devices(&self) -> &Arc<crate::device::DeviceService> {
        self.inner.screen.devices()
    }

    /// True when this host answers zero-prompt `list_desktop_apps` (`host_status.desktopApps`).
    pub fn serves_desktop_apps(&self) -> bool {
        self.inner.opts.serves_desktop_apps.unwrap_or_else(|| {
            crate::cua::desktop_apps::serves() || self.inner.opts.desktop_apps_provider.is_some()
        })
    }

    /// True when a person's delete keeps a 7-day recovery receipt (`host_status.softDeleteReceipts`);
    /// false when this host deletes permanently.
    pub fn soft_delete_receipts_enabled(&self) -> bool {
        self.inner
            .opts
            .soft_delete_receipts
            .unwrap_or_else(crate::thread_actions::is_soft_delete_receipts_enabled)
    }

    /// True when this host serves metadata-only managed secrets WS commands (`list_secrets`,
    /// `create_secret`, `rotate_secret`, `revoke_secret`) via `ManagedSecretsVault` under
    /// `<data_dir>/secrets` (`host_status.secrets`).
    pub fn serves_secrets(&self) -> bool {
        true
    }

    /// Server-enforced admission gate for unified multi-platform bot channels (`ClientFrame::BotChannel`,
    /// `host_status.botChannels`). Enabled by default (`GOAT2_ENABLE_BOT_CHANNELS=0` disables).
    pub fn bot_channels_enabled(&self) -> bool {
        self.inner.opts.bot_channels_enabled
    }

    /// Optional pluggable desktop-apps discovery provider (tests inject a deterministic snapshot).
    pub fn desktop_apps_provider(
        &self,
    ) -> Option<&Arc<dyn crate::cua::desktop_apps::DesktopAppsProvider>> {
        self.inner.opts.desktop_apps_provider.as_ref()
    }

    /// Called with the live engine process groups whenever they change (`host.json`).
    pub fn on_engine_groups(&self, hook: impl Fn(u64, Vec<i32>) + Send + Sync + 'static) {
        self.inner.engine_groups_hook.lock().expect("hook").hook = Some(Box::new(hook));
    }

    pub(crate) fn engine_groups_changed(&self) {
        // Capture and number the snapshot under one lock (hook lock, then sessions lock).
        let mut notifier = self.inner.engine_groups_hook.lock().expect("hook");
        let groups: Vec<i32> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .values()
            .filter_map(|(_, s)| s.process_group_id())
            .collect();
        notifier.seq += 1;
        let seq = notifier.seq;
        notifier.wake.notify_one();
        if let Some(hook) = notifier.hook.as_ref() {
            hook(seq, groups);
        }
    }

    pub fn set_mcp_url(&self, url: String) {
        let trimmed = url.trim().trim_end_matches('/');
        let base_url = trimmed.strip_suffix("/mcp").unwrap_or(trimmed);
        if base_url.starts_with("http://") || base_url.starts_with("https://") {
            self.inner
                .screen
                .devices()
                .set_local_host_base_url(base_url);
        }
        let _ = self.inner.mcp.mcp_url().set(url);
    }

    /// Whether `token` belongs to a program outside GOAT that signed in to the MCP endpoint.
    pub fn is_outside_program(&self, token: &str) -> bool {
        self.secrets_state().client_tokens().verify(token).is_some()
    }

    /// Set once, before any session starts.
    pub fn set_agent_mcp_url(&self, url: String) {
        self.inner.mcp.set_agent_mcp_url(url);
    }

    pub fn forge(&self) -> Arc<crate::forge::host::ForgeHost> {
        self.inner.forge.host().clone()
    }

    /// Configured SSH transport used by `ssh_host_prepare` / `ssh.host_prepare`.
    pub fn ssh_transport(&self) -> Arc<dyn crate::ssh::host_prepare::SshTransport> {
        self.inner.mesh.ssh_transport()
    }

    /// Overrides the SSH transport used by `ssh_host_prepare` / `ssh.host_prepare`.
    pub fn set_ssh_transport(&self, transport: Arc<dyn crate::ssh::host_prepare::SshTransport>) {
        self.inner.mesh.set_ssh_transport(transport);
    }

    /// This host's Add a machine connector.
    pub fn ssh_connector(&self) -> Arc<crate::ssh::connect::SshConnector> {
        self.inner
            .mesh
            .ssh_connector()
            .get_or_init(|| crate::ssh_connect::default_connector(&self.inner.opts.data_dir))
            .clone()
    }

    /// Installs the Add a machine connector (tests: a scripted ssh and home). First call wins.
    pub fn set_ssh_connector(&self, connector: Arc<crate::ssh::connect::SshConnector>) {
        let _ = self.inner.mesh.ssh_connector().set(connector);
    }

    /// What `identity_read` reads besides Pen: the real computer unless a test installed fakes.
    pub fn identity_probes(&self) -> Arc<dyn crate::identity::IdentityProbes> {
        self.inner
            .mesh
            .identity_probes()
            .get_or_init(|| Arc::new(crate::identity::SystemProbes))
            .clone()
    }

    /// Installs the identity probes (tests: a fixed Tailscale answer). First call wins.
    pub fn set_identity_probes(&self, probes: Arc<dyn crate::identity::IdentityProbes>) {
        let _ = self.inner.mesh.identity_probes().set(probes);
    }

    /// What `tailnet_peers_list` asks each device: Pen's direct listener unless a test installed a fake.
    pub fn goat_probe(&self) -> Arc<dyn crate::tailnet::GoatProbe> {
        self.inner
            .mesh
            .goat_probe()
            .get_or_init(|| Arc::new(crate::tailnet::HealthzProbe))
            .clone()
    }

    /// This host's code joins (both sides).
    pub fn code_join_state(&self) -> Arc<crate::code_join::CodeJoins> {
        self.inner.mesh.code_joins().clone()
    }

    /// Installs the probe behind `tailnet_peers_list` (tests: fixed answers). First call wins.
    pub fn set_goat_probe(&self, probe: Arc<dyn crate::tailnet::GoatProbe>) {
        let _ = self.inner.mesh.goat_probe().set(probe);
    }

    /// Configured fleet auto-updater coordinator.
    pub fn fleet_updater(&self) -> Arc<crate::service::fleet_updater::FleetUpdater> {
        self.inner
            .fleet_updater
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Overrides the fleet auto-updater coordinator (useful for deterministic tests). It asks OpenCodex Children
    /// for their fenced sync over this host's Pen links (P1-03.1).
    pub fn set_fleet_updater(&self, updater: Arc<crate::service::fleet_updater::FleetUpdater>) {
        updater.set_child_syncer(crate::opencodex_child_sync::PeerChildSyncer::new(self));
        updater.set_member_reader(crate::opencodex_child_sync::PeerMemberReader::new(self));
        updater.set_activity_reader(crate::auto_update::fleet_activity(self));
        *self
            .inner
            .fleet_updater
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = updater;
    }

    /// Serve ACP registry agents from `registry`: the registry commands, `acpRegistry`
    /// instances, and their sign-ins on the providers list (republished when one changes). Set
    /// once, before [Host::start].
    pub fn set_acp_registry(&self, registry: crate::engine::acp::RegistrySource) {
        self.set_acp_registry_inner(registry);
    }

    /// Install provider CLIs whose driver does not install itself with their vendor's official
    /// installer (`crate::providers::install_recipes`). Real engines only: a host with stand-in
    /// engines (tests) never runs a real installer.
    pub fn enable_provider_install_recipes(&self) {
        self.inner.providers.enable_install_recipes();
    }

    fn set_acp_registry_inner(&self, registry: crate::engine::acp::RegistrySource) {
        if self.inner.acp_registry.set(registry.clone()).is_err() {
            return;
        }
        // Before the providers see the registry: it caches the factories it builds.
        registry.set_tool_output_sink(self.tool_output_sink());
        self.inner
            .providers
            .set_registry(Arc::new(registry.clone()));
        // An env_var sign-in keeps its values as the instance's environment variables; a
        // sign-out removes them.
        registry.set_environment_store(Arc::new(SignInValues(Arc::downgrade(&self.inner))));
        registry.set_usage_sink(Arc::new(RegistryUsage(Arc::downgrade(&self.inner))));
        let host = Arc::downgrade(&self.inner);
        // A probe that waited for consent ended: show its result.
        let finished = registry.probe_changes();
        let refreshing = host.clone();
        let task = tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut finished = std::pin::pin!(finished);
            while let Some(id) = finished.next().await {
                let Some(inner) = refreshing.upgrade() else {
                    return;
                };
                let host = Host { inner };
                let _ = host.inner.providers.refresh(&host, Some(&id)).await;
            }
        });
        self.track(&task);
        let task = tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut changes = std::pin::pin!(registry.url_auth_changes());
            while changes.next().await.is_some() {
                let Some(inner) = host.upgrade() else { return };
                let host = Host { inner };
                host.inner.providers.publish(&host);
            }
        });
        self.track(&task);
    }

    /// The newest rate limits an engine reported for this provider instance, account id cleared
    /// (what the providers list carries once the wire field lands; memory only).
    pub fn provider_usage(
        &self,
        instance_id: &str,
    ) -> Option<goat2_contracts::ProviderUsageSnapshot> {
        self.inner.providers.latest_usage(instance_id)
    }

    pub fn store(&self) -> &Arc<dyn ThreadStore> {
        &self.inner.store
    }

    pub fn site_notes(&self) -> &Arc<crate::screen::site_notes::SiteNotesStore> {
        self.inner.screen.site_notes()
    }

    /// Threads with a run active or inputs queued: the work that stops when this host stops.
    pub fn busy_threads(&self) -> usize {
        self.inner
            .runtime
            .lock()
            .expect("runtime")
            .values()
            .filter(|rt| rt.busy || rt.active_run.is_some() || rt.live_subagents > 0)
            .count()
    }

    pub fn options(&self) -> &HostOptions {
        &self.inner.opts
    }

    /// Host-owned secure-input service (`<dataDir>/secrets`), initialized on `Host::start` or
    /// first access (keeping `Arc::get_mut(&mut host.inner)` valid right after `Host::open`).
    pub fn secret_requests(&self) -> Option<&Arc<crate::secrets::SecretRequests>> {
        self.inner
            .secrets
            .secret_requests()
            .get_or_init(|| {
                let secrets_dir = self.inner.opts.data_dir.join("secrets");
                let clock = self.inner.secrets.secret_clock();
                let allowed = crate::bot::capabilities::saved_items_policy(self);
                let items =
                    crate::secrets::SavedItems::new(secrets_dir.clone(), clock.clone(), allowed);
                let ledger = Arc::new(secret_ledger::HostSecretLedger::new(
                    Arc::downgrade(&self.inner),
                    self.inner.secrets.secret_clock().clone(),
                ));
                crate::secrets::FileSecretStore::open(secrets_dir)
                    .and_then(|store| {
                        crate::secrets::SecretRequests::new(
                            Arc::new(store),
                            ledger,
                            Some(self.inner.secrets.secret_reader().clone()),
                            self.inner.secrets.secret_clock().clone(),
                        )
                    })
                    .map(|requests| Arc::new(requests.with_saved_items(items)))
                    .map_err(|e| {
                        tracing::warn!(kind = e.kind(), "secret requests store is not available");
                        e.to_string()
                    })
            })
            .as_ref()
            .ok()
    }

    /// Password-manager reference reader wired into this host.
    pub fn secret_reader(&self) -> &Arc<dyn crate::secrets::ReferenceReader> {
        self.inner.secrets.secret_reader()
    }

    /// OS passkey backend wired into this host (`default_passkey_backend()` by default).
    pub fn passkey_backend(&self) -> &Arc<dyn crate::secrets::PasskeyBackend> {
        self.inner.secrets.passkey_backend()
    }

    /// Scope that secret refs minted for `thread_id` are bound to (v1 `thread.projectId`).
    pub fn secret_scope(&self, thread_id: &ThreadId) -> Option<String> {
        secret_ledger::secret_scope(self, thread_id).ok()
    }

    pub fn secret_now_ms(&self) -> i64 {
        (self.inner.secrets.secret_clock())()
    }

    pub(crate) fn notify_secret_request(&self, thread_id: &ThreadId) {
        let _ = self
            .inner
            .secrets
            .secret_events()
            .send(Some(thread_id.clone()));
    }

    pub fn subscribe_secret_events(&self) -> broadcast::Receiver<Option<ThreadId>> {
        self.inner.secrets.secret_events().subscribe()
    }

    pub(crate) fn begin_secret_answer(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> SecretAnswerGuard {
        let key = (thread_id.clone(), request_id.clone());
        self.inner.secrets.begin_answer(key.clone());
        SecretAnswerGuard {
            host: self.clone(),
            key,
        }
    }

    pub fn has_in_flight_secret_answer(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> bool {
        self.inner
            .secrets
            .has_answer_in_flight(&(thread_id.clone(), request_id.clone()))
    }

    /// How many times the inbox feed computed the inbox (tests count recomputes with it).
    #[doc(hidden)]
    pub fn inbox_recomputes(&self) -> u64 {
        self.inner.bot.inbox_feed().recomputes()
    }

    /// Tests: the inbox feed has taken in every card the store has announced, every poke and
    /// route change, and has no recompute owed, waiting or running (a milestone in place of a
    /// wall-clock wait).
    #[doc(hidden)]
    pub fn inbox_feed_settled(&self) -> bool {
        // The store's newest cardSeq, deletions included.
        let newest = self.inner.store.cards_after(None).cursor.card_seq;
        let route_gen = *self.inner.bot.state().inbox_gen.borrow();
        self.inner.bot.inbox_feed().settled(newest, route_gen)
    }

    /// Tests: the inbox feed's probes and hold ([inbox_feed::InboxFeed]).
    #[doc(hidden)]
    pub fn inbox_feed(&self) -> &inbox_feed::InboxFeed {
        self.inner.bot.inbox_feed()
    }

    pub fn memory(&self) -> &Arc<crate::memory::MemoryService> {
        self.inner.secrets.memory()
    }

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
            self.track(&crate::diagnostics::reclaim::spawn(reclaimer, move || {
                let host = weak.upgrade()?;
                if host.is_shutting_down() {
                    return None;
                }
                let hold = crate::store::cold_tick_held_by(&host.pressure().reasons);
                Some(crate::diagnostics::reclaim::Gate {
                    context: host.storage_reclaim_context(),
                    busy: hold == crate::store::ColdHold::Bounded,
                    blocked: hold == crate::store::ColdHold::Always,
                    disk_low: hold == crate::store::ColdHold::Urgent,
                })
            }));
        }
        // Periodic bounded FTS5 optimize/vacuum for `search.sqlite` (daily, rate-limited, idle-
        // and pressure-gated). Started only on real hosts (never fake-engine `start_paused` tests),
        // and reads `host.search_index()` lazily because `set_search` runs right after this call.
        {
            const SEARCH_COMPACT_INITIAL_DELAY: std::time::Duration =
                std::time::Duration::from_secs(10 * 60);
            const SEARCH_COMPACT_CHECK_EVERY: std::time::Duration =
                std::time::Duration::from_secs(60 * 60);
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
    pub(super) fn storage_reclaim_context(&self) -> crate::diagnostics::reclaim::Context {
        use crate::diagnostics::reclaim::{Context, ThreadUse};
        let live: std::collections::HashSet<_> = {
            let sessions = self.inner.sessions.lock().expect("sessions");
            sessions.keys().cloned().collect()
        };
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

    pub fn usage_ledger(&self) -> &Arc<crate::providers::usage_ledger::UsageLedgerService> {
        &self.inner.usage_ledger
    }

    /// Access this host's persistent scheduled task service.
    pub fn scheduled_tasks(&self) -> &Arc<crate::scheduled_tasks::ScheduledTaskService> {
        self.inner.bot.scheduled_tasks()
    }

    pub fn diagnostics(&self) -> Option<&crate::diagnostics::HostDiagnostics> {
        self.inner.diagnostics.as_ref()
    }

    /// Per-server MCP telemetry for the live engine sessions and one process-table read (shared by
    /// concurrent callers for 2 s). Read-only.
    pub async fn mcp_telemetry_snapshot(&self) -> crate::diagnostics::McpTelemetrySnapshot {
        use crate::diagnostics::mcp_telemetry::{ProcessTable, system_exe_kind};
        // Copy the live sessions and release their lock before the telemetry lock or the scan.
        let live: Vec<crate::diagnostics::LiveEngine> = {
            let sessions = self.inner.sessions.lock().expect("sessions");
            sessions
                .iter()
                .map(|(id, (pgen, session))| crate::diagnostics::LiveEngine {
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

    pub(super) fn spawn_stray_scan_loop(&self) {
        let Some(diag) = self.inner.diagnostics.clone() else {
            return;
        };
        let task = tokio::spawn(async move {
            const STRAY_SCAN_INTERVAL: Duration = Duration::from_secs(5 * 60);
            let mut interval = goat2_host_kit::util::interval_after(STRAY_SCAN_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let monitor = diag.strays().clone();
                let _ = tokio::task::spawn_blocking(move || monitor.scan()).await;
            }
        });
        self.track(&task);
    }

    /// Once an hour, one `forge_spend` host log line per GitHub credential with its GitHub API
    /// spend and top operations (RL-C1), from the running forge helper's counts. Nothing is
    /// logged while the helper is stopped or too old to count.
    pub(super) fn spawn_forge_spend_log_loop(&self) {
        let Some(diag) = self.inner.diagnostics.clone() else {
            return;
        };
        let forge = self.inner.forge.host().clone();
        let task = tokio::spawn(async move {
            const FORGE_SPEND_LOG_INTERVAL: Duration = Duration::from_secs(3_600);
            let mut interval = tokio::time::interval_at(
                tokio::time::Instant::now() + FORGE_SPEND_LOG_INTERVAL,
                FORGE_SPEND_LOG_INTERVAL,
            );
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let entries = crate::diagnostics::forge_quota_diagnostics(
                    &forge.forge_quota_with_spend().await,
                );
                for entry in &entries {
                    if let Some(fields) = crate::diagnostics::forge_spend_log_fields(entry) {
                        diag.host_log().record(
                            crate::diagnostics::HostLogLevel::Info,
                            "forge_spend",
                            "GitHub API spend by operation",
                            Some(fields),
                        );
                    }
                }
            }
        });
        self.track(&task);
    }

    pub(crate) fn start_memory_v2_subsystems(&self) {
        use crate::memory::dream::{
            DreamActiveProviderHint, await_memory_inventory_for, memory_inventory,
            memory_probes_current_for,
        };
        use goat2_engine_api::{ProbeOptions, ProviderTarget};
        use tokio::time::{Duration, Instant};
        struct HostDreamLookup(std::sync::Weak<Inner>, tokio::sync::Mutex<Option<Instant>>);
        #[async_trait::async_trait]
        impl crate::memory::dream::DreamFactoryLookup for HostDreamLookup {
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
                        *last = Some(Instant::now());
                        true
                    }
                };
                if should_refresh {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    let probe = ProbeOptions::default().with_refresh_models(true);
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
            ) -> Option<(Arc<dyn EngineFactory>, ProviderTarget)> {
                let (factory, target, _) =
                    self.0.upgrade()?.providers.factory_for_start(pid).ok()?;
                Some((factory, target))
            }
            fn model_price_and_context(&self, model: &str) -> (Option<f64>, Option<u64>) {
                crate::providers::model_price_and_context(model)
            }
            fn validate_schema(
                &self,
                schema: &serde_json::Value,
                value: &serde_json::Value,
            ) -> bool {
                jsonschema::validator_for(schema).is_ok_and(|v| v.is_valid(value))
            }
            fn active_provider_hint(&self) -> Option<DreamActiveProviderHint> {
                let settings = self.0.upgrade()?.settings.get();
                DreamActiveProviderHint::from_selection(settings.text_generation_model_selection)
            }
        }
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

    pub(super) fn spawn_memory_sync_trigger_loop(&self) {
        let task = tokio::spawn(goat2_host_mesh::memory::sync::run_memory_sync_trigger_loop(
            self.inner.secrets.memory().clone(),
            self.inner.mesh.pen_links_slot().clone(),
        ));
        self.track(&task);
    }
}

#[cfg(test)]
mod dream_tier_wiring_tests {
    use super::*;
    use goat2_contracts::MemoryDreamStatus;
    use goat2_engine_api::{
        EngineError, EngineFactory, EngineHandle, ProviderTarget, SessionSpec,
        TextGenerationRequest,
    };
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FakeDreamTextFactory {
        requests: Mutex<Vec<TextGenerationRequest>>,
        answer: Mutex<serde_json::Value>,
        fail: AtomicBool,
    }

    #[async_trait::async_trait]
    impl EngineFactory for FakeDreamTextFactory {
        async fn start(&self, _: SessionSpec) -> Result<EngineHandle, EngineError> {
            Err(EngineError::Unavailable("unused".into()))
        }
        fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }
        async fn probe_instance(
            &self,
            _: &ProviderTarget,
        ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
            Ok(serde_json::from_value(serde_json::json!({
                "installed": true,
                "version": null,
                "status": "ready",
                "auth": { "status": "authenticated" },
                "models": [
                    { "slug": "claude-haiku-4-5", "name": "Claude Haiku", "isCustom": false, "supportsTextGeneration": true },
                    { "slug": "claude-sonnet-4-5", "name": "Claude Sonnet", "isCustom": false, "supportsTextGeneration": true }
                ],
                "checkedAt": chrono::Utc::now().to_rfc3339()
            }))
            .unwrap())
        }
        async fn generate_text(
            &self,
            _: &ProviderTarget,
            request: TextGenerationRequest,
        ) -> Result<serde_json::Value, EngineError> {
            self.requests.lock().unwrap().push(request);
            if self.fail.load(Ordering::Relaxed) {
                return Err(EngineError::Unavailable("provider offline".into()));
            }
            Ok(self.answer.lock().unwrap().clone())
        }
    }

    #[tokio::test]
    async fn host_memory_v2_wires_provider_pool_and_tool_disabled_semantic_consolidator() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();

        let factory = Arc::new(FakeDreamTextFactory {
            requests: Mutex::new(Vec::new()),
            answer: Mutex::new(serde_json::json!({ "files": [] })),
            fail: AtomicBool::new(false),
        });
        let codex_factory = Arc::new(FakeDreamTextFactory {
            requests: Mutex::new(Vec::new()),
            answer: Mutex::new(serde_json::json!({ "files": [] })),
            fail: AtomicBool::new(false),
        });
        let factories = [
            (
                "claudeAgent".to_owned(),
                factory.clone() as Arc<dyn EngineFactory>,
            ),
            (
                "codex".to_owned(),
                codex_factory.clone() as Arc<dyn EngineFactory>,
            ),
        ]
        .into_iter()
        .collect();
        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let opts = crate::core::HostOptions::new(
            data.clone(),
            1,
            "test".into(),
            data.to_string_lossy().into_owned(),
        );
        let host = crate::core::Host::open_with_factories(
            opts,
            Arc::new(store),
            factories,
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();

        // Wire production memory v2 subsystems (called by `Host::start()` in production), then
        // explicitly disable the multi-turn agentic runner so this legacy test isolates the
        // 1-turn tool-disabled `HostDreamSemanticConsolidator` path.
        host.start_memory_v2_subsystems();
        host.inner
            .secrets
            .memory()
            .dream_engine()
            .set_agentic_runner(Arc::new(crate::memory::dream::NoopDreamAgenticRunner));

        // Populate live provider snapshot so `HostDreamProviderPool` sees `codex` with
        // verified tool-disabled text generation support.
        host.inner.providers.refresh(&host, None).await.unwrap();
        assert!(
            host.inner.providers.current().is_some(),
            "provider list must be populated after initial refresh"
        );
        let memory = host.inner.secrets.memory().clone();

        // Seed an episodic entry so Stage 2 produces a candidate plan for semantic consolidation.
        let ep_dir = memory.memory_root().join("episodic/2026-12-09");
        std::fs::create_dir_all(&ep_dir).unwrap();
        std::fs::write(
            ep_dir.join("dev.md"),
            "# Episodic Log — 2026-12-09 (device: dev)\n\n\
             ## 10:00 UTC · thread:t1\n\
             <!-- e:01JHOSTDREAM00000000000001 src:user observed:2026-12-09 scope:shared -->\n\
             - Always run cargo fmt before opening a PR.\n",
        )
        .unwrap();

        // 1. Under fail-closed Auto policy with NoopDreamAgenticRunner (and `*` revoked),
        //    Dreaming fails closed without local consolidation or calling `generate_text`.
        let mut all_revoked = crate::memory::dream::DreamModelConsentConfig::default();
        all_revoked.revoked_providers.insert("*".to_owned());
        memory
            .dream_engine()
            .model_consent_store()
            .save(&all_revoked)
            .unwrap();
        let dream_opts = crate::memory::dream::TransactionalDreamOptions {
            force: true,
            require_l1_approval: false,
            ..Default::default()
        };
        let r0 = memory
            .dream_engine()
            .run_transactional_dream(&memory, chrono::Utc::now(), &dream_opts)
            .await
            .unwrap();
        assert_eq!(r0.report.status, MemoryDreamStatus::Failed);
        assert_eq!(
            r0.executed_tier,
            crate::memory::dream::DreamExecutionTier::Tier0Deterministic
        );
        assert_eq!(
            r0.fallback_reason.as_deref(),
            Some("agentic_runner_unconfigured")
        );
        assert!(factory.requests.lock().unwrap().is_empty());

        // 1a. Explicit DeterministicOnly opt-in completes locally without calling `generate_text`.
        let det_opts = crate::memory::dream::TransactionalDreamOptions {
            force: true,
            require_l1_approval: false,
            model_policy: Some(crate::memory::dream::DreamModelPolicy::DeterministicOnly),
            ..Default::default()
        };
        let r_det = memory
            .dream_engine()
            .run_transactional_dream(&memory, chrono::Utc::now(), &det_opts)
            .await
            .unwrap();
        assert_eq!(r_det.report.status, MemoryDreamStatus::Completed);
        assert_eq!(
            r_det.executed_tier,
            crate::memory::dream::DreamExecutionTier::Tier0Deterministic
        );
        assert!(factory.requests.lock().unwrap().is_empty());
        assert!(codex_factory.requests.lock().unwrap().is_empty());

        // 1b. Authorizing ONLY `codex` (while `*` is revoked) stays fail-closed (Tier 0) in
        //     `HostDreamProviderPool` because codex text_generation is NOT in the tool-disabled allowlist.
        let candidates = memory.dream_engine().provider_pool().list_candidates();
        let mut codex_only = all_revoked;
        codex_only.authorized_providers.insert("codex".to_owned());
        let res_codex = crate::memory::dream::resolve_dream_model(
            &crate::memory::dream::DreamModelPolicy::Auto,
            &codex_only,
            &candidates,
            None,
        );
        assert_eq!(
            res_codex.tier,
            crate::memory::dream::DreamExecutionTier::Tier0Deterministic,
            "codex driver must stay fail-closed until true tool-disabled isolation exists"
        );
        assert!(codex_factory.requests.lock().unwrap().is_empty());

        // 2. Default-ON connected consent (with `claudeAgent` verified tool-disabled) resolves
        //    Tier 1 and invokes `HostDreamSemanticConsolidator` via `generate_text` inside an
        //    empty private temp cwd (never `memory_root`).
        let consent = crate::memory::dream::DreamModelConsentConfig::default();
        let res_claude = crate::memory::dream::resolve_dream_model(
            &crate::memory::dream::DreamModelPolicy::Auto,
            &consent,
            &candidates,
            None,
        );
        assert!(
            matches!(
                res_claude.tier,
                crate::memory::dream::DreamExecutionTier::Tier1AutoProvider {
                    ref provider_instance_id,
                    ref model_id,
                    ..
                } if provider_instance_id == "claudeAgent" && model_id == "claude-haiku-4-5"
            ),
            "expected Tier1AutoProvider with claudeAgent/claude-haiku-4-5, got {:?} (fallback={:?})",
            res_claude.tier,
            res_claude.fallback_reason
        );
        let semantic_req = crate::memory::dream::DreamSemanticRequest {
            tier: res_claude.tier.clone(),
            bounds: crate::memory::dream::DreamConsolidationBounds::default(),
            documents: vec![crate::memory::dream::DreamSanitizedDocument {
                path: "entities/tooling.md".to_owned(),
                is_l1: false,
                sanitized_data_block: crate::memory::dream::build_sanitized_semantic_data_block(
                    "- Prefer pnpm over npm for workspace packages.",
                    4096,
                ),
            }],
        };
        memory
            .dream_engine()
            .semantic_consolidator()
            .propose(semantic_req.clone())
            .await
            .unwrap();
        {
            let reqs = factory.requests.lock().unwrap();
            assert_eq!(reqs.len(), 1);
            assert_eq!(reqs[0].model, "claude-haiku-4-5");
            assert!(reqs[0].prompt.contains("<memory_consolidation_data>"));
            assert_ne!(
                reqs[0].cwd,
                memory.memory_root(),
                "semantic consolidator must NEVER expose memory_root as cwd"
            );
            assert_eq!(
                reqs[0].output_schema,
                crate::memory::dream::dream_semantic_output_schema()
            );
        }

        // 3. When `generate_text` fails, `HostDreamSemanticConsolidator` surfaces ModelFailure.
        factory.fail.store(true, Ordering::Relaxed);
        let err = memory
            .dream_engine()
            .semantic_consolidator()
            .propose(semantic_req)
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                crate::memory::dream::DreamSemanticError::ModelFailure { .. }
            ),
            "expected ModelFailure, got {err:?}"
        );

        host.shutdown().await;
    }
}
