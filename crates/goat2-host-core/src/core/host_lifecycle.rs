//! Startup ([Host::start]), engine start admission and [Host::shutdown]; [Host] methods moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// How long [Host::shutdown] waits for the Pen service to stop its `goat2-pen` (the supervisor's 5 s
/// SIGTERM grace and the reap) before it aborts the task. Runs in parallel with engine, screen,
/// merge and preparation shutdown so worst-case host quit stays well inside desktop's 10 s timeout.
const PEN_STOP_BUDGET: std::time::Duration = std::time::Duration::from_millis(5500);

impl Host {
    /// Settle runs, wake parents, load bots (creating GOAT on first start), resume queues, start
    /// the memory sampler. Must run inside a tokio runtime.
    /// `settled`: threads whose runs the store settled when it opened (`StartupReport.settled`).
    pub async fn start(&self, settled: &[ThreadId]) -> StoreResult<()> {
        // MEM-V25-P1: Settings > Memory shows project names, thread titles and bot names for
        // `projects/<id>.md`, `threads/<id>.md` and `bots/<id>/...` (display only). Here, not in
        // open: its weak reference to the host would end Arc::get_mut(&mut host.inner) right after Host::open.
        self.inner
            .secrets
            .memory()
            .set_label_resolver(Arc::new(HostMemoryLabels(Arc::downgrade(&self.inner))));
        self.start_worktree_adoption();
        let started = Instant::now();
        // Before the recovery, which new runs wait for: the first of them mostly finds the result.
        self.spawn_sandbox_probe();
        // Capture whether this data dir already held persisted threads BEFORE `load_bots` creates
        // the built-in bot thread on a brand-new host, so a fresh host never performs unnecessary
        // terminal-daemon IPC while every restarted host runs startup orphan terminal reaping.
        let had_prior_threads = self.inner.store.card_count() != 0;
        // opencodex_sync reaches each OpenCodex Child's own host over Pen for its fenced sync (P1-03.1). Here, not in
        // open: its weak reference to the host would end Arc::get_mut(&mut host.inner) right after Host::open.
        self.fleet_updater()
            .set_child_syncer(crate::opencodex_child_sync::PeerChildSyncer::new(self));
        // The fleet check asks Pen members for their own update report (#4264), set here for the same reason.
        self.fleet_updater()
            .set_member_reader(crate::opencodex_child_sync::PeerMemberReader::new(self));
        self.fleet_updater()
            .set_activity_reader(crate::auto_update::fleet_activity(self));
        // Child server updates a Hub restart deferred are kept here and resumed (#4768).
        self.fleet_updater()
            .set_rollout_journal(self.inner.opts.data_dir.join("fleet-rollout.json"));
        // Restore completion watchers BEFORE queued runs resume (P1-NEW-2).
        self.inner.mesh.remote_dispatch().restore_watchers(self);
        crate::mcp::remote_dispatch::start_cancel_retries(self);
        // P4-B: recovery opens the startup barrier below; a failed recovery keeps it closed.
        let fail = |err: &_| self.inner.sched.startup.fail(format!("recovery: {err}"));
        let settling = settle::settle_interrupted_runs(self, settled).await;
        settling.inspect_err(fail)?;
        self.spawn_flusher();
        self.spawn_cursor_flusher();
        self.spawn_external_mailbox_sweeper();
        crate::bot::registry::load_bots(self).inspect_err(fail)?;
        self.reconcile_restored_bot_tab_receipts();
        commands::reset_bot_memory::recover_in_progress_bot_resets(self).await;
        crate::bot::start(self);
        crate::channels::slack_runtime::start(self);
        self.start_bot_channels();
        inbox_feed::start(self).await;
        commands::rebuild_dedupe(self).await;
        if let Err(err) = fork::merge_receipt::reconcile_startup(
            &self.keys(),
            self.inner.store.clone(),
            crate::thread_actions::now_ms(),
        )
        .await
        {
            tracing::warn!(?err, "merge-back receipt reconciliation failed");
        }
        settle::resume_queued_runs(self, settled);
        self.inner.sched.startup.open();
        self.spawn_memory_sampler();
        goat2_fleet::availability::start(&self.inner.opts.data_dir);
        crate::thread_actions::timers::start(self);
        commands::start_archive_teardown(self);
        self.project_servers().start_looks();
        crate::artifacts::start_maintenance(self);
        self.spawn_pressure_monitor();
        self.spawn_route_monitor();
        self.spawn_fleet_work();
        self.spawn_upload_sweep();
        self.spawn_google_purge_resume();
        crate::bot::capabilities::install_vault_policy(self);
        self.install_screen_surface_policy();
        // The MCP surface installs the live browser authorizer for both kinds of cells.
        let _ = self.mcp_tools();
        if let Some(secrets) = self.secret_requests() {
            self.inner
                .screen
                .supervisor()
                .set_secret_requests(secrets.clone());
        }
        self.spawn_secret_sweep();
        self.spawn_live_sweep();
        if let Some(broker) = self.inner.mcp.oauth() {
            self.track(&broker.spawn_record_reconcile()); // MCP OAuth record cleanup (#5560)
        }
        self.spawn_phone_wait_requests();
        if let Ok(projects) = self.inner.forge.projects() {
            let live = projects.list(false);
            if let Err(err) = crate::worktree::setup_script::seed_existing_project_approvals_once(
                &self.inner.opts.data_dir,
                &live,
            ) {
                tracing::warn!(
                    %err,
                    "could not seed initial setup-script SHA-256 approvals for existing projects"
                );
            }
        }
        self.spawn_auto_pull_sweep();
        self.spawn_repository_identity_sync();
        self.spawn_repository_keys();
        crate::worktree::cleanup_run::start_schedule(self);
        self.inner.secrets.memory().start_background();
        match self.mcp_tools() {
            Ok(tools) => {
                tools.resume_thread_moves();
                self.inner.mcp.remote_mcp().start_if_enabled(tools);
            }
            Err(_) => {
                tracing::warn!("remote MCP tunnel not started: no MCP tool surface installed")
            }
        }
        self.start_memory_v2_subsystems();
        self.inner
            .usage_ledger
            .set_cold_warmup(self.inner.opts.usage_cold_warmup);
        self.inner.usage_ledger.start_background();
        self.start_scheduler_background();
        if let Some(service) = self.inner.opts.auto_update_service {
            crate::auto_update::start(self, service);
            crate::runtime_locations::start(self);
        }
        pr_watch::start(self);
        pr_sync::start(self);
        self.spawn_memory_sync_trigger_loop();
        self.spawn_stray_scan_loop();
        self.spawn_forge_spend_log_loop();
        self.spawn_folder_status_watch();
        self.inner.providers.start_auto_refresh(self);
        let host = self.clone();
        let cleanup = tokio::spawn(async move {
            crate::worktree::wiring::cleanup_orphan_forks(&host).await;
        });
        self.track(&cleanup);
        let should_reap_terminals = had_prior_threads
            || !settled.is_empty()
            || self.inner.files.terminals().has_persisted_sessions();
        if should_reap_terminals {
            let host = self.clone();
            let reap_terminals = tokio::spawn(async move {
                let store = host.inner.store.clone();
                let threads_dir = host.inner.opts.data_dir.join("threads");
                let index_complete = store.index_complete();
                if let Err(err) = host
                    .inner
                    .files
                    .terminals()
                    .reap_orphan_terminals(|tid| match store.card(&ThreadId::from(tid)) {
                        Some(card) => card.archived_at.is_none(),
                        None => {
                            // Fail safe: never treat an unindexed/corrupt thread folder as deleted.
                            !index_complete || {
                                let safe_component = !tid.is_empty()
                                    && tid != "."
                                    && tid != ".."
                                    && !tid.contains('/')
                                    && !tid.contains('\\');
                                safe_component && threads_dir.join(tid).exists()
                            }
                        }
                    })
                    .await
                {
                    tracing::warn!(error = %err, "startup orphan terminal sweep failed");
                }
            });
            self.track(&reap_terminals);
        }
        // Providers are probed on demand (first subscription or an explicit refresh), never at
        // startup: a probe runs the provider's CLI, which a host that nobody shows providers to
        // (tests, parity replays) must not do.
        self.inner.stall.note(
            "startup",
            serde_json::json!({ "ms": started.elapsed().as_millis() as u64, "threads": self.inner.store.card_count() }),
        );
        Ok(())
    }

    /// Admits an engine start, or None once shutdown began (nothing new starts after that).
    pub fn admit_start(&self) -> Option<u64> {
        let _sessions = self.inner.sessions.lock().expect("sessions");
        if self.is_shutting_down() {
            return None;
        }
        let id = self
            .inner
            .engine_lifecycle
            .start_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner
            .engine_lifecycle
            .starting
            .lock()
            .expect("starting")
            .insert(
                id,
                StartInFlight {
                    group: None,
                    task: None,
                },
            );
        Some(id)
    }

    /// The task running an admitted start (aborted if it outlives the shutdown budget).
    pub(crate) fn start_task(&self, id: u64, task: tokio::task::AbortHandle) {
        if let Some(start) = self
            .inner
            .engine_lifecycle
            .starting
            .lock()
            .expect("starting")
            .get_mut(&id)
        {
            start.task = Some(task);
        }
    }

    /// An admitted start produced an engine in this process group. True when the host is
    /// shutting down: the caller shuts the engine down instead of handing it on.
    pub(crate) fn start_produced(&self, id: u64, group: Option<i32>) -> bool {
        let _sessions = self.inner.sessions.lock().expect("sessions");
        if let Some(start) = self
            .inner
            .engine_lifecycle
            .starting
            .lock()
            .expect("starting")
            .get_mut(&id)
        {
            start.group = group;
        }
        self.is_shutting_down()
    }

    /// Registers a started engine and settles its start, unless shutdown began (false: the caller
    /// shuts it down, then settles the start).
    pub(crate) fn register_session(
        &self,
        thread: &ThreadId,
        start: u64,
        pgen: u64,
        session: Arc<dyn EngineSession>,
    ) -> bool {
        let mut sessions = self.inner.sessions.lock().expect("sessions");
        if self.is_shutting_down() {
            return false;
        }
        sessions.insert(thread.clone(), (pgen, session));
        self.settle_start(start);
        true
    }

    /// An admitted start ended (registered, failed, or its engine was shut down).
    pub(crate) fn settle_start(&self, id: u64) {
        if self
            .inner
            .engine_lifecycle
            .starting
            .lock()
            .expect("starting")
            .remove(&id)
            .is_some()
        {
            self.inner.engine_lifecycle.starts_settled.notify_waiters();
        }
    }

    pub fn is_shutting_down(&self) -> bool {
        self.inner
            .engine_lifecycle
            .shutting_down
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Engine starts admitted and not settled yet: launching, or waiting for a start slot.
    pub fn admitted_starts(&self) -> usize {
        self.inner
            .engine_lifecycle
            .starting
            .lock()
            .expect("starting")
            .len()
    }

    /// Replace the peer dialer used for Pen 2 remote dispatch (tests).
    pub fn set_peer_dialer(&self, dialer: Arc<dyn crate::mcp::remote_dispatch::PeerDialer>) {
        self.inner.mesh.remote_dispatch().set_dialer(dialer);
    }

    /// Set this host's local `MachineRef` immediately (tests).
    pub fn set_machine(&self, machine: goat2_contracts::MachineRef) {
        self.inner.mesh.set_machine_pinned(machine);
    }

    /// Access this host's Pen 2 remote dispatch service.
    pub fn remote_dispatch(&self) -> Arc<crate::mcp::remote_dispatch::RemoteDispatchService> {
        self.inner.mesh.remote_dispatch().clone()
    }

    /// Access this host's embedded Raft control plane (returns a disabled handle if not started).
    pub fn control_plane(&self) -> Arc<crate::control_plane::ControlPlaneHandle> {
        self.inner
            .mesh
            .control_plane()
            .get()
            .cloned()
            .unwrap_or_else(crate::control_plane::ControlPlaneHandle::disabled)
    }

    /// Pause all new agent run admissions globally without stopping active turns.
    pub fn pause_agents(&self, reason: Option<String>) -> bool {
        self.inner.sched.pause_agents(reason)
    }

    /// Resume globally paused agent admissions without clearing per-thread holds.
    pub fn resume_agents(&self) -> bool {
        self.inner.sched.resume_agents()
    }

    /// Whether global agent pause is currently active.
    pub fn agents_paused(&self) -> bool {
        self.inner.sched.agents_paused()
    }

    /// Stop every engine process (app quit).
    pub async fn shutdown(&self) {
        let _shutdown = self.inner.shutdown_lock.lock().await;
        // Phase 0: instant synchronous fences so nothing new starts while subsystems tear down.
        let _ = goat2_host_kit::question_lifecycle::QuestionClockFreeze::shared(
            &self.inner.opts.data_dir,
        )
        .record_shutdown(crate::thread_actions::now_ms());
        goat2_fleet::availability::stop(&self.inner.opts.data_dir);
        crate::channels::slack_runtime::fence_bridge_starts(self);
        self.inner.providers.stop_auto_refresh();
        if let Some(task) = self
            .inner
            .auto_update_task
            .lock()
            .expect("auto_update")
            .take()
        {
            task.abort();
        }
        self.inner.forge.project_clones().shutdown();
        self.inner.secrets.memory().shutdown();
        self.inner.mcp.remote_mcp().stop_tunnel();
        self.inner.mesh.remote_dispatch().shutdown();
        let _ = (self.board().flush()).inspect_err(|e| tracing::warn!(%e, "board flush failed"));
        if let Some(links) = self.inner.mesh.remote_links().get() {
            links.stop_all();
        }
        let (sessions, retiring): (Vec<_>, Vec<RetiringEngine>) = {
            let mut sessions = self.inner.sessions.lock().expect("sessions");
            self.inner
                .engine_lifecycle
                .shutting_down
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = self.inner.secrets.secret_events().send(None);
            let retiring = self
                .inner
                .engine_lifecycle
                .retiring_engines
                .lock()
                .expect("retiring engines")
                .drain()
                .map(|(_, engine)| engine)
                .collect();
            (sessions.drain().collect(), retiring)
        };
        self.inner.bot.scheduled_tasks().notify_shutdown();
        #[cfg(any(test, feature = "test-support"))]
        self.inner.merge_shutdown.notify_waiters();
        // Workspace preparations stop with the host: their git and setup children are killed
        // with the task (cancel-safe runs), and the card stays `preparing` for the next start.
        let preparations: Vec<_> = self
            .inner
            .forge
            .lock_preparations()
            .expect("preparations")
            .drain()
            .map(|(_, task)| task)
            .collect();
        for task in &preparations {
            task.abort();
        }
        let mut merges: Vec<_> = self
            .inner
            .merge_tasks
            .lock()
            .expect("merge tasks")
            .drain(..)
            .collect();

        // Phase 1: run independent runtime/child teardown arms in parallel so serial budgets never
        // stack past desktop's 10 s quit timeout. No outer timeout wrapper cancels a subsystem
        // mid-flight before its own kill/abort runs.
        let engine_and_prep_shutdown = async {
            let preparations_shutdown = async {
                if !preparations.is_empty() {
                    let _ = tokio::time::timeout(
                        ENGINE_SHUTDOWN_BUDGET,
                        futures_util::future::join_all(preparations),
                    )
                    .await;
                }
            };
            let merge_shutdown = async {
                let mut aborted_merges = Vec::new();
                if tokio::time::timeout(
                    MERGE_SHUTDOWN_WAIT,
                    futures_util::future::join_all(merges.iter_mut()),
                )
                .await
                .is_err()
                {
                    let remaining: Vec<_> = merges
                        .into_iter()
                        .filter(|merge| !merge.is_finished())
                        .collect();
                    tracing::warn!(
                        count = remaining.len(),
                        "aborting merge tasks during shutdown"
                    );
                    for merge in &remaining {
                        merge.abort();
                        aborted_merges.push(merge.abort_handle());
                    }
                }
                aborted_merges
            };
            let engine_shutdown = async {
                // All engines at once, within one budget; a group whose shutdown did not finish in
                // time is killed (only those: a group that ended cleanly is never signalled again).
                let mut set = tokio::task::JoinSet::new();
                // Written beside the stops, apart from them: a slow store holds back no engine, and a
                // group that ended is never taken for one that did not.
                let mut notices = tokio::task::JoinSet::new();
                let mut pending: HashMap<tokio::task::Id, Option<i32>> = HashMap::new();
                for (id, (_, session)) in sessions {
                    let group = session.process_group_id();
                    if let Some(line) = goat2_host_kit::idle_reclaim::dropped_work_line(&*session) {
                        let host = self.clone();
                        // Every store access is in here, also this read of the card.
                        notices.spawn(async move {
                            if !host.is_bot_conversation(&id) {
                                let _ = host.append_async(&id, vec![line]).await;
                            }
                        });
                    }
                    let task = set.spawn(async move { session.shutdown().await });
                    pending.insert(task.id(), group);
                }
                let deadline = tokio::time::Instant::now() + ENGINE_SHUTDOWN_BUDGET;
                while !pending.is_empty() {
                    match tokio::time::timeout_at(deadline, set.join_next_with_id()).await {
                        Ok(Some(Ok((id, ())))) => {
                            pending.remove(&id);
                        }
                        Ok(Some(Err(err))) => {
                            pending.remove(&err.id());
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
                set.abort_all();
                let told = async { while notices.join_next().await.is_some() {} };
                let _ = tokio::time::timeout_at(deadline, told).await;
                notices.abort_all();
                // Retirements in flight end within the same budget (their own bound may run
                // longer); those that do not are taken over below: group killed, then task aborted.
                let mut retiring_left = Vec::new();
                for mut engine in retiring {
                    if tokio::time::timeout_at(deadline, &mut engine.task)
                        .await
                        .is_err()
                    {
                        retiring_left.push(engine);
                    }
                }
                // Starts admitted before the fence end within the same budget: each one shuts its
                // engine down itself once it sees the fence. Whatever is left is aborted, and its
                // group killed.
                loop {
                    let settled = self.inner.engine_lifecycle.starts_settled.notified();
                    tokio::pin!(settled);
                    settled.as_mut().enable();
                    if self
                        .inner
                        .engine_lifecycle
                        .starting
                        .lock()
                        .expect("starting")
                        .is_empty()
                    {
                        break;
                    }
                    if tokio::time::timeout_at(deadline, settled).await.is_err() {
                        break;
                    }
                }
                let stuck: Vec<StartInFlight> = self
                    .inner
                    .engine_lifecycle
                    .starting
                    .lock()
                    .expect("starting")
                    .drain()
                    .map(|(_, start)| start)
                    .collect();
                (pending, stuck, retiring_left)
            };
            let (aborted_merges, (pending, stuck, retiring_left), ()) =
                tokio::join!(merge_shutdown, engine_shutdown, preparations_shutdown);
            // Kill stuck engine groups immediately at <= ENGINE_SHUTDOWN_BUDGET without waiting
            // for slower parallel arms (such as Pen's 5 s SIGTERM grace).
            let mut groups: Vec<i32> = pending.into_values().flatten().collect();
            let mut aborted: Vec<tokio::task::AbortHandle> = aborted_merges;
            for start in stuck {
                if let Some(task) = start.task {
                    task.abort();
                    aborted.push(task);
                }
                groups.extend(start.group);
            }
            for engine in retiring_left {
                // The withdrawal it may still wait on fails with the host's stop, not the engine's.
                if let Some(host_stopped) = &engine.host_stopped {
                    host_stopped.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                if let Some(group) = engine.group {
                    kill_engine_group(group);
                }
                engine.task.abort();
                aborted.push(engine.task.abort_handle());
            }
            for group in groups {
                kill_engine_group(group);
            }
            self.engine_groups_changed();
            aborted
        };

        let screen_shutdown = async {
            // Reap all `goat2-screen-cell` children before tearing down tab/device backends.
            self.inner.screen.supervisor().shutdown().await;
            let phone_stop = async {
                if let Some(phone_engine) = self.inner.opts.phone_engine.as_ref() {
                    let _ = phone_engine.emergency_stop_all().await;
                }
            };
            tokio::join!(
                phone_stop,
                self.inner.screen.devices().shutdown_all(),
                self.inner.screen.tab_port().shutdown(),
            );
        };

        let mesh_shutdown = async {
            let fleet_updater = self.fleet_updater();
            let child_link_stop = async {
                fleet_updater.child_link().shutdown().await;
            };
            let pen_stop = async {
                if let Some(service) = self.inner.mesh.pen_service().get() {
                    service.stop(PEN_STOP_BUDGET).await;
                }
            };
            let control_plane_stop = async {
                if let Some(control_plane) = self.inner.mesh.control_plane().get() {
                    Box::pin(control_plane.shutdown()).await;
                }
            };
            tokio::join!(child_link_stop, pen_stop, control_plane_stop);
        };

        let aux_shutdown = async {
            tokio::join!(
                self.inner.mcp.bg_processes().shutdown_all(),
                self.shutdown_background_waits(),
                self.inner.usage_ledger.shutdown_and_wait(),
                self.inner.forge.host().shutdown(),
            );
        };

        let (mut aborted, (), (), ()) = tokio::join!(
            engine_and_prep_shutdown,
            screen_shutdown,
            mesh_shutdown,
            aux_shutdown,
        );

        // Phase 2: abort tracked host tasks and wait briefly for them to drop their Host clones.
        self.inner.files.archive_teardown().shutdown();
        self.project_servers().shutdown();
        let tasks = self.inner.tasks.lock().expect("tasks").drain();
        for task in &tasks {
            task.abort();
        }
        aborted.extend(tasks);
        let deadline = Instant::now() + Duration::from_secs(1);
        while aborted.iter().any(|task| !task.is_finished()) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        if let Some(job) = self.inner.bot.inbox_feed().take_job() {
            while !job.is_finished() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            aborted.push(job);
        }
        let unfinished = aborted.iter().filter(|task| !task.is_finished()).count();
        if unfinished > 0 {
            tracing::warn!(
                unfinished,
                "shutdown: aborted tasks still running after 1 s; the store may stay locked"
            );
        }
        self.inner.actors.lock().expect("actors").clear();

        // Phase 3: run post-engine persistence, checkpoint seals and channel teardowns in parallel
        // while this host still holds the store lock.
        let search_stop = async {
            if let Some(index) = self.search_index().cloned() {
                let _ = tokio::task::spawn_blocking(move || index.stop_backfill()).await;
            }
        };
        let bot_stop = async {
            let host = self.clone();
            let _ = tokio::task::spawn_blocking(move || crate::bot::shutdown(&host)).await;
        };
        tokio::join!(
            self.inner.providers.save_session_catalogs(),
            search_stop,
            self.inner.forge.checkpoints().shutdown(),
            bot_stop,
            self.outbound_webhooks().shutdown(),
            self.shutdown_bot_channels(),
            crate::channels::slack_runtime::shutdown(self),
        );

        // Phase 4: stop store background compaction, flush, and wait briefly for Host Arc release.
        let store = self.inner.store.clone();
        // The store's own workers (thread compaction) stop first, so none of them keeps the store
        // (and its lock) past this host; a running compaction finishes, queued ones are dropped.
        let _ = tokio::task::spawn_blocking(move || {
            store.stop_background_work();
            store.flush()
        })
        .await;
        self.inner.card_forward.stop();
        let release = Instant::now() + Duration::from_secs(1);
        while std::sync::Arc::strong_count(&self.inner) > 1 && Instant::now() < release {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

/// Kills the process group of an engine that did not stop within its shutdown budget (host
/// shutdown, the retirement of an unresponsive session).
pub(crate) fn kill_engine_group(group: i32) {
    tracing::warn!(
        group,
        "engine did not stop in time; killing its process group"
    );
    #[cfg(any(test, feature = "test-support"))]
    let intercepted = test_groups::intercept(group);
    #[cfg(not(any(test, feature = "test-support")))]
    let intercepted = false;
    #[cfg(unix)]
    if !intercepted && group > 1 {
        // SAFETY: a negative pid signals that process group; errors are ignored.
        unsafe {
            libc::kill(-group, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = intercepted;
}

/// Tests: process group ids that stand for a fake engine's process. [kill_engine_group] records a
/// kill of one instead of sending a signal, so a test sees which engine the host killed without a
/// real process. Each id is handed out once, so tests running in parallel never see each other's
/// kills.
#[cfg(any(test, feature = "test-support"))]
pub mod test_groups {
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI32, Ordering};

    /// Above any real process id, so an id from here never names a live process group.
    static NEXT: AtomicI32 = AtomicI32::new(2_000_000_000);
    static KILLS: Mutex<BTreeMap<i32, usize>> = Mutex::new(BTreeMap::new());

    /// A fresh group id whose kills are recorded.
    pub fn fake_group() -> i32 {
        let group = NEXT.fetch_add(1, Ordering::SeqCst);
        KILLS.lock().expect("test groups").insert(group, 0);
        group
    }

    /// How many times [super::kill_engine_group] was called for `group`.
    pub fn kills(group: i32) -> usize {
        KILLS
            .lock()
            .expect("test groups")
            .get(&group)
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn intercept(group: i32) -> bool {
        match KILLS.lock().expect("test groups").get_mut(&group) {
            Some(kills) => {
                *kills += 1;
                true
            }
            None => false,
        }
    }
}
