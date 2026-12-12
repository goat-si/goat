//! Service handles, setters and accessors on [Host] (desk, devices, forge, SSH, fleet, ACP registry,
//! secrets, inbox, memory, diagnostics) and the memory/stray background loops; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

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
                    .map(Arc::new)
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
        Ok(())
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

    pub(super) fn start_memory_v2_subsystems(&self) {
        struct HostDreamProviderPool(Arc<crate::providers::Providers>);
        impl crate::memory::dream::DreamProviderPool for HostDreamProviderPool {
            fn list_candidates(&self) -> Vec<crate::memory::dream::DreamProviderCandidate> {
                let Some(entries) = self.0.current() else {
                    return Vec::new();
                };
                let price = crate::providers::model_price_and_context;
                crate::memory::dream::dream_candidates_with_metadata(&entries, price)
                    .into_iter()
                    .filter(|c| self.0.factory_for_start(&c.provider_instance_id).is_ok())
                    .collect()
            }
        }
        struct HostDreamSemanticConsolidator {
            providers: Arc<crate::providers::Providers>,
        }
        #[async_trait::async_trait]
        impl crate::memory::dream::DreamSemanticConsolidator for HostDreamSemanticConsolidator {
            async fn propose(
                &self,
                req: crate::memory::dream::DreamSemanticRequest,
            ) -> Result<
                crate::memory::dream::DreamSemanticProposal,
                crate::memory::dream::DreamSemanticError,
            > {
                let (provider_instance_id, model_id) = match &req.tier {
                    crate::memory::dream::DreamExecutionTier::Tier1AutoProvider {
                        provider_instance_id,
                        model_id,
                        ..
                    }
                    | crate::memory::dream::DreamExecutionTier::Tier2PinnedOverride {
                        provider_instance_id,
                        model_id,
                    } => (provider_instance_id.as_str(), model_id.clone()),
                    crate::memory::dream::DreamExecutionTier::Tier0Deterministic => {
                        return Ok(crate::memory::dream::DreamSemanticProposal::default());
                    }
                };
                let (factory, target, _) =
                    self.providers
                        .factory_for_start(provider_instance_id)
                        .map_err(|_| crate::memory::dream::DreamSemanticError::ModelFailure {
                            reason: "provider_not_startable".to_owned(),
                        })?;
                // Never pass live memory_root or a workspace repo as cwd: create a fresh empty
                // private temp dir owned strictly for this one-shot call and removed on drop.
                struct EmptyScratchDir(std::path::PathBuf);
                impl Drop for EmptyScratchDir {
                    fn drop(&mut self) {
                        let _ = std::fs::remove_dir_all(&self.0);
                    }
                }
                let scratch_path = std::env::temp_dir().join(format!(
                    "goat2-dream-scratch-{}-{}",
                    std::process::id(),
                    uuid::Uuid::new_v4()
                ));
                std::fs::create_dir(&scratch_path).map_err(|_| {
                    crate::memory::dream::DreamSemanticError::ModelFailure {
                        reason: "semantic_scratch_dir_unavailable".to_owned(),
                    }
                })?;
                let empty_cwd = EmptyScratchDir(scratch_path);
                let schema = crate::memory::dream::dream_semantic_output_schema();
                let timeout = req.bounds.timeout.max(Duration::from_secs(1));
                let text_req = goat2_engine_api::TextGenerationRequest {
                    thread_id: None,
                    model: model_id,
                    reasoning_effort: None,
                    prompt: crate::memory::dream::build_dream_semantic_prompt(&req),
                    output_schema: schema.clone(),
                    cwd: empty_cwd.0.clone(),
                    timeout,
                };
                let answer =
                    tokio::time::timeout(timeout, factory.generate_text(&target, text_req))
                        .await
                        .map_err(|_| crate::memory::dream::DreamSemanticError::ModelFailure {
                            reason: "semantic_generation_timeout".to_owned(),
                        })?
                        .map_err(|_| crate::memory::dream::DreamSemanticError::ModelFailure {
                            reason: "semantic_generation_failed".to_owned(),
                        })?;
                if !jsonschema::validator_for(&schema)
                    .is_ok_and(|validator| validator.is_valid(&answer))
                {
                    return Err(crate::memory::dream::DreamSemanticError::PolicyViolation {
                        reason: "semantic_output_schema_mismatch".to_owned(),
                    });
                }
                crate::memory::dream::parse_dream_semantic_response(&answer)
            }
        }
        let memory = self.inner.secrets.memory().clone();
        memory
            .dream_engine()
            .set_provider_pool(Arc::new(HostDreamProviderPool(Arc::clone(
                &self.inner.providers,
            ))));
        memory
            .dream_engine()
            .set_semantic_consolidator(Arc::new(HostDreamSemanticConsolidator {
                providers: Arc::clone(&self.inner.providers),
            }));
        let control_plane = self.control_plane();
        let pen_links = self.inner.mesh.pen_links_slot().clone();

        // Boot crash recovery + Home-leader oracle + hourly transactional dreaming scheduler.
        let mem_for_boot = memory.clone();
        let boot_task = tokio::spawn(async move {
            let device_id = mem_for_boot
                .device_id()
                .await
                .unwrap_or_else(|_| "local".to_owned());
            let oracle = Arc::new(crate::memory::HostDreamLeaderOracle::new(
                device_id,
                Arc::downgrade(&mem_for_boot),
                control_plane,
                pen_links,
            ));
            mem_for_boot.dream_engine().set_leader_oracle(oracle);
            if let Err(err) = mem_for_boot.recover_incomplete_dreams().await {
                tracing::warn!(%err, "startup memory dream crash recovery failed");
            }
            let _ = mem_for_boot.start_transactional_dream_scheduler(Duration::from_secs(3_600));
        });
        self.track(&boot_task);

        // Start 750ms-debounced recursive filesystem watcher on `<dataDir>/memory/`.
        if let Err(err) = memory.start_watcher(crate::memory::MemoryWatcherConfig::default()) {
            tracing::warn!(%err, "failed to start memory filesystem watcher");
        }
    }

    pub(super) fn spawn_memory_sync_trigger_loop(&self) {
        let memory = self.inner.secrets.memory().clone();
        let pen_links = self.inner.mesh.pen_links_slot().clone();
        let mut rx = memory.subscribe_sync_triggers();
        let task = tokio::spawn(async move {
            loop {
                let target = match rx.recv().await {
                    Ok(crate::memory::service::SyncTrigger::SyncNow { device_id }) => device_id,
                    Ok(crate::memory::service::SyncTrigger::LocalWrite) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if !memory.is_sync_enabled() {
                    continue;
                }
                let links = pen_links.lock().unwrap_or_else(|p| p.into_inner()).clone();
                if let Some(links) = links {
                    links.sync_memory_all(&memory, target.as_deref()).await;
                }
            }
        });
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
                "checkedAt": "2026-12-09T00:00:00Z"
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

        // Wire production memory v2 subsystems (called by `Host::start()` in production).
        host.start_memory_v2_subsystems();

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

        // 1. Default fail-closed: without explicit consent in `.dream/model_policy.json`,
        //    Dreaming runs Tier0Deterministic and NEVER calls `generate_text`.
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
        assert_eq!(r0.report.status, MemoryDreamStatus::Completed);
        assert_eq!(
            r0.executed_tier,
            crate::memory::dream::DreamExecutionTier::Tier0Deterministic
        );
        assert!(factory.requests.lock().unwrap().is_empty());

        // 1b. Authorizing ONLY `codex` stays fail-closed (Tier 0) because codex text_generation
        //     keeps built-in read tools enabled and is NOT in the tool-disabled allowlist.
        let mut codex_only = crate::memory::dream::DreamModelConsentConfig::default();
        codex_only.authorized_providers.insert("codex".to_owned());
        memory
            .dream_engine()
            .model_consent_store()
            .save(&codex_only)
            .unwrap();
        std::fs::write(
            ep_dir.join("dev1b.md"),
            "# Episodic Log — 2026-12-09 (device: dev)\n\n\
             ## 10:02 UTC · thread:t1b\n\
             <!-- e:01JHOSTDREAM0000000000001b src:user observed:2026-12-09 scope:shared -->\n\
             - Always keep lockfiles committed on release branches.\n",
        )
        .unwrap();
        let r0b = memory
            .dream_engine()
            .run_transactional_dream(&memory, chrono::Utc::now(), &dream_opts)
            .await
            .unwrap();
        assert_eq!(
            r0b.executed_tier,
            crate::memory::dream::DreamExecutionTier::Tier0Deterministic,
            "codex driver must stay fail-closed until true tool-disabled isolation exists"
        );
        assert!(codex_factory.requests.lock().unwrap().is_empty());

        // 2. Grant explicit consent for `claudeAgent` (verified tool-disabled) and seed another
        //    episodic entry: HostDreamProviderPool + HostDreamSemanticConsolidator run Tier 1
        //    via `generate_text` inside an empty private temp cwd (never `memory_root`).
        let mut consent = crate::memory::dream::DreamModelConsentConfig::default();
        consent
            .authorized_providers
            .insert("claudeAgent".to_owned());
        memory
            .dream_engine()
            .model_consent_store()
            .save(&consent)
            .unwrap();

        std::fs::write(
            ep_dir.join("dev2.md"),
            "# Episodic Log — 2026-12-09 (device: dev)\n\n\
             ## 10:05 UTC · thread:t2\n\
             <!-- e:01JHOSTDREAM00000000000002 src:user observed:2026-12-09 scope:shared -->\n\
             - Prefer pnpm over npm for workspace packages.\n",
        )
        .unwrap();
        let r1 = memory
            .dream_engine()
            .run_transactional_dream(&memory, chrono::Utc::now(), &dream_opts)
            .await
            .unwrap();
        assert_eq!(r1.report.status, MemoryDreamStatus::Completed);
        assert!(
            matches!(
                r1.executed_tier,
                crate::memory::dream::DreamExecutionTier::Tier1AutoProvider {
                    ref provider_instance_id,
                    ref model_id,
                    ..
                } if provider_instance_id == "claudeAgent" && model_id == "claude-haiku-4-5"
            ),
            "expected Tier1AutoProvider with claudeAgent/claude-haiku-4-5, got {:?} (fallback={:?})",
            r1.executed_tier,
            r1.fallback_reason
        );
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

        // 3. When `generate_text` fails, Dreaming seamlessly falls back to Tier0Deterministic.
        factory.fail.store(true, Ordering::Relaxed);
        std::fs::write(
            ep_dir.join("dev3.md"),
            "# Episodic Log — 2026-12-09 (device: dev)\n\n\
             ## 10:10 UTC · thread:t3\n\
             <!-- e:01JHOSTDREAM00000000000003 src:user observed:2026-12-09 scope:shared -->\n\
             - Always keep release builds reproducible with locked deps.\n",
        )
        .unwrap();
        let r2 = memory
            .dream_engine()
            .run_transactional_dream(&memory, chrono::Utc::now(), &dream_opts)
            .await
            .unwrap();
        assert_eq!(r2.report.status, MemoryDreamStatus::Completed);
        assert_eq!(
            r2.executed_tier,
            crate::memory::dream::DreamExecutionTier::Tier0Deterministic
        );
        assert!(
            r2.fallback_reason
                .as_deref()
                .is_some_and(|r| r.contains("model_failure:")),
            "expected model_failure fallback reason, got {:?}",
            r2.fallback_reason
        );

        host.shutdown().await;
    }
}
