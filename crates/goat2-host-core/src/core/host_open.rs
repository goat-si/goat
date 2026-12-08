//! Opening the host: [Host::open], project clones, [Host::open_with_factories] and worktree
//! adoption; [Host] methods moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

impl Host {
    /// Build the host with one engine factory, registered as the `codex` driver (tests, and the
    /// host until more drivers are built in). See [Host::open_with_factories].
    pub fn open(
        opts: HostOptions,
        store: Arc<dyn ThreadStore>,
        engine: Arc<dyn EngineFactory>,
        stall: StallRecorder,
    ) -> StoreResult<Self> {
        Self::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::from([("codex".to_owned(), engine)]),
            stall,
        )
    }

    pub fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        self.inner.project_clones.subscribe()
    }

    pub fn start_project_clone(
        &self,
        req: crate::projects::StartProjectCloneRequest,
    ) -> Result<goat2_contracts::ProjectCloneStarted, Box<goat2_contracts::CommandError>> {
        self.inner.project_clones.start(req)
    }

    pub async fn cancel_project_clone(
        &self,
        id: &str,
    ) -> goat2_contracts::ProjectCloneActionResult {
        self.inner.project_clones.cancel(id).await
    }

    /// Build the host and settle the previous generation's runs (PRD runtime.md "재시작").
    /// `factories`: driver kind (v1 `ProviderDriverKind` slug) -> its factory; a thread's
    /// engine starts through the factory of its provider instance's driver.
    /// Call [Host::set_mcp_url] before any engine starts, then [Host::start_background].
    pub fn open_with_factories(
        opts: HostOptions,
        store: Arc<dyn ThreadStore>,
        factories: std::collections::BTreeMap<String, Arc<dyn EngineFactory>>,
        stall: StallRecorder,
    ) -> StoreResult<Self> {
        let (cards_tx, _) = broadcast::channel(CARDS_TX_CAPACITY);
        // Bounded folder probes (fs_gate, layer 0) report a folder that stopped answering here.
        goat2_host_worktree::fs_gate::on_not_responding(|path| {
            tracing::warn!(
                path = %path.display(),
                timeout_secs = goat2_host_worktree::fs_gate::PROBE_TIMEOUT.as_secs(),
                "workspace folder is not responding; its requests fail fast until it answers"
            );
        });
        let bot_model_policy = opts
            .bot_model_policy
            .unwrap_or_else(crate::bot::model_policy::enabled_from_env);
        let providers = Arc::new(crate::providers::Providers::open(&opts.data_dir, factories));
        let projects = crate::projects::Projects::open(
            crate::projects::ProjectsOptions::for_data_dir(&opts.data_dir),
        )
        .map(Arc::new)
        .map_err(|e| {
            tracing::warn!(error = %e, "projects.json is not available");
            e.to_string()
        });
        let project_clones = crate::projects::ProjectCloneTracker::new(
            projects.clone(),
            opts.data_dir.clone(),
            opts.clone_allowed_roots.clone(),
            opts.clone_git_bin.clone(),
        );
        let project_scripts = Arc::new(crate::projects::ProjectScripts::open(&opts.data_dir));
        let settings = Arc::new(crate::settings::SettingsStore::open(&opts.data_dir));
        let appearance = Arc::new(crate::appearance::AppearanceStore::open(&opts.data_dir));
        let initial_settings = settings.get();
        let _ = std::fs::create_dir_all(&opts.data_dir);
        let persistent_environment_id =
            goat2_fleet::identity::device_id(&opts.data_dir, || uuid::Uuid::new_v4().to_string())
                .unwrap_or_else(|_| format!("host-{}", opts.host_generation));
        let artifacts = crate::artifacts::open_store(
            opts.artifacts_store_enabled
                .unwrap_or_else(crate::artifacts::enabled_from_env),
            &opts.data_dir,
            &persistent_environment_id,
        );
        let memory = crate::memory::MemoryService::open(
            opts.data_dir.clone(),
            persistent_environment_id.clone(),
            initial_settings.memory_enabled,
            initial_settings.memory_sync_enabled,
        )
        .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e.to_string())))?;
        memory.set_auto_download_on_startup(opts.memory_auto_download);
        memory.update_settings_v2(
            initial_settings.memory_enabled,
            initial_settings.memory_sync_enabled,
            initial_settings.memory_episodic_retention,
            initial_settings.memory_dream_enabled,
            initial_settings.memory_dream_require_l1_approval,
            initial_settings.memory_semantic_enabled,
        );
        let scheduled_tasks = crate::scheduled_tasks::ScheduledTaskService::open(
            &opts.data_dir,
            opts.schedule_clock.clone(),
        )
        .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e.to_string())))?;
        let skills = crate::skills::GlobalSkills::for_data_dir(&opts.data_dir);
        let secret_reader: Arc<dyn crate::secrets::ReferenceReader> =
            opts.secret_reader.clone().unwrap_or_else(|| {
                Arc::new(crate::secrets::OnePasswordReader::from_data_dir(
                    &opts.data_dir,
                ))
            });
        let passkey_backend: Arc<dyn crate::secrets::PasskeyBackend> = opts
            .passkey_backend
            .clone()
            .unwrap_or_else(crate::secrets::default_passkey_backend);
        let secret_clock = opts
            .secret_clock
            .clone()
            .unwrap_or_else(crate::secrets::system_clock);
        let (secret_events, _) = broadcast::channel(256);
        let app_engine = opts.app_engine.clone();
        let phone_engine = opts.phone_engine.clone();
        let initial_cua_state = app_engine
            .as_ref()
            .map_or_else(Default::default, |e| e.control_state());
        let (computer_use_state, _) = tokio::sync::watch::channel(initial_cua_state);
        let screen_relay = Arc::new(crate::screen::relay::TabRelay::new());
        screen_relay.set_environment(crate::screen::relay::LOCAL_SCREEN_ENVIRONMENT_ID.into());
        let tab_port = Arc::new(crate::screen::browser_helper::FallbackTabPort::new(
            screen_relay.clone(),
            opts.browser_helper.clone(),
        ));
        let browser_preview_frames = opts.browser_preview_frames.clone().unwrap_or_else(|| {
            crate::screen::live_frames::BrowserLiveFramesHub::from_tabs(tab_port.clone())
        });
        let mcp_servers = crate::mcp_servers::McpServerStore::open(&opts.data_dir)
            .map(Arc::new)
            .map_err(|e| {
                tracing::warn!(
                    kind = e.kind(),
                    "secrets store for external MCP servers is not available"
                );
                e.to_string()
            });
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            opts.terminal_config.clone().unwrap_or_else(|| {
                crate::terminal::TerminalConfig::from_env(opts.data_dir.clone())
            }),
        ));
        // GOAT 1 #3690: a terminal open holds its folder shared (the worktree lease), so it never
        // starts in a folder a restore or removal holds, and neither starts while it opens.
        terminals.set_open_guard(Arc::new(|folder: &std::path::Path| {
            crate::worktree::lease::try_share(folder)
                .map(|hold| Box::new(hold) as Box<dyn std::any::Any + Send>)
                .map_err(|reason| format!("A terminal cannot open in this folder now: {reason}."))
        }));
        // goat2_win_store_write_gate decision 2: the TUI marker in a thread folder is written
        // under the thread store's write gate. The gate holds the store weakly: the terminal
        // service can outlive the host, and the store (and its store.lock) must not; once the
        // store is gone the gate refuses.
        {
            let store = Arc::downgrade(&store);
            terminals.set_thread_write_gate(Arc::new(
                move |thread: &str, write: &mut dyn FnMut()| {
                    store.upgrade().is_some_and(|store| {
                        store
                            .with_thread_write_gate(&ThreadId::from(thread), &mut |_| write())
                            .is_ok()
                    })
                },
            ));
        }
        let devices = match (opts.devices.clone(), opts.shared_phone_daemon.clone()) {
            (Some(devices), _) => devices,
            (None, Some(daemon)) => crate::device::DeviceService::new_with_shared_phone_daemon(
                opts.data_dir.clone(),
                opts.ui_token.clone(),
                daemon,
            ),
            (None, None) => {
                crate::device::DeviceService::new(opts.data_dir.clone(), opts.ui_token.clone())
            }
        };
        let mut terminal_token_secret = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rng(), &mut terminal_token_secret);
        let cursor = crate::cursor::CursorHub::new();
        // `screen/child.rs`, `Host::set_agent_cursor_enabled`, and `Host::finish_cursor_run`
        // sync `cursor_phases.native_overlay_enabled()` to `app_engine` directly; avoid spawning
        // a duplicate/racy async `set_agent_cursor_enabled` task from the `overlay_only` sink.
        let cursor_phases = cursor.phases();
        if let Some(engine) = &app_engine {
            engine
                .clone()
                .attach_cursor_hub(&cursor, cursor_phases.clone());
        }
        let checkpoints = crate::checkpoint::CheckpointService::new(opts.data_dir.clone());
        // GOAT 1 #3703: a file restore holds the workspace lease's restore hold.
        checkpoints.set_folder_claim(Arc::new(|folder: &std::path::Path| {
            crate::worktree::lease::try_restore(folder)
                .map(|hold| Box::new(hold) as Box<dyn std::any::Any + Send>)
                .map_err(str::to_owned)
        }));
        // goat2_win_store_write_gate decision 2: checkpoints/ in a thread folder is written under
        // the thread store's write gate. Weakly held, like the terminals' gate: Host::shutdown
        // waits for and stops the checkpoint service's end-of-run seals before the store goes
        // (CheckpointService::shutdown), and a seal that still ran after its host lost the store
        // would stop at its next side effect (the host-alive probe) and write nothing.
        {
            let store = Arc::downgrade(&store);
            let alive = store.clone();
            checkpoints.set_host_alive(Arc::new(move || alive.strong_count() > 0));
            checkpoints.set_thread_write_gate(Arc::new(
                move |thread: &ThreadId, write: &mut dyn FnMut()| {
                    store.upgrade().is_some_and(|store| {
                        store
                            .with_thread_write_gate(thread, &mut |_| write())
                            .is_ok()
                    })
                },
            ));
        }
        let pr_watch_cache = pr_watch::load_card_states(&opts.data_dir);
        let forge = crate::forge::host::ForgeHost::open_with_text_generator(
            opts.data_dir.clone(),
            opts.forge.clone(),
            Some(secret_reader.clone()),
            Some(Arc::new(crate::git_text::EngineGitTextGenerator::new(
                providers.clone(),
                settings.clone(),
            ))),
        );
        let forge_settings = settings.clone();
        forge.set_github_account_choices_getter(Arc::new(move || {
            forge_settings
                .get()
                .github_account_choices
                .into_iter()
                .collect()
        }));
        forge.set_automatic_git_fetch_interval(initial_settings.automatic_git_fetch_interval);
        // The Changes tab's `pr` scope diffs the thread's linked pull request (C-3b). Weakly held,
        // like the store probe above: the forge outlives no host.
        {
            let forge = Arc::downgrade(&forge);
            checkpoints.set_linked_pull_requests(Arc::new(move |thread: &ThreadId| {
                let Some(forge) = forge.upgrade() else {
                    return Vec::new();
                };
                forge
                    .linked_thread_prs(thread)
                    .into_iter()
                    .map(|link| crate::checkpoint::LinkedPullRequestBranches {
                        number: link.summary.number.get(),
                        open: link.summary.state == goat2_contracts::PullRequestState::Open,
                        head_branch: link.summary.head_branch,
                        base_branch: link.summary.base_branch,
                    })
                    .collect()
            }));
        }
        let usage_ledger_config = opts.usage_ledger_config.clone().unwrap_or_else(|| {
            let home = opts
                .skills_home_dir
                .clone()
                .or_else(crate::skills::default_home_dir)
                .unwrap_or_else(|| opts.data_dir.clone());
            crate::providers::usage_ledger::UsageLedgerConfig::new(
                home,
                Some(opts.data_dir.clone()),
            )
            .with_process_env()
        });
        let usage_ledger = Arc::new(crate::providers::usage_ledger::UsageLedgerService::new(
            usage_ledger_config,
        ));
        let diagnostics = crate::diagnostics::HostDiagnostics::open(
            opts.data_dir.clone(),
            persistent_environment_id,
        )
        .ok();
        if let Some(ref diag) = diagnostics {
            diag.host_log().record(
                crate::diagnostics::HostLogLevel::Info,
                "host",
                "host initialized",
                Some(serde_json::json!({
                    "generation": opts.host_generation,
                    "pid": std::process::id(),
                })),
            );
            // PERF-P1-07: check once now whether agent sessions can get memory-limited scopes.
            diag.check_agent_memory_limit();
            // Windows: the thread store trusts file ids only on a local NTFS or ReFS drive and
            // refuses thread writes elsewhere; say so once at start (host.diagnostics
            // dataDirVolume, one host log error) instead of only failing each write.
            if let Some(problem) = goat2_thread_store::data_dir_volume_problem(&opts.data_dir) {
                diag.report_data_dir_volume(crate::diagnostics::DataDirVolumeProblem {
                    kind: problem.kind,
                    message: problem.message,
                });
            }
        }
        let assets = Arc::new(crate::assets::AssetService::new(
            opts.data_dir.join("threads"),
            store.clone(),
            Some(opts.data_dir.clone()),
        ));
        let uploads = Arc::new(crate::assets::uploads::AttachmentUploads::new(
            opts.data_dir.join("threads"),
            assets.clone(),
            opts.upload_clock
                .clone()
                .unwrap_or_else(crate::assets::uploads::system_clock),
        ));
        let cell_journals = Arc::new(
            crate::screen::journal::CellJournalStore::open(
                &opts.data_dir.join("code_cell_journals.sqlite"),
            )
            .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e.to_string())))?,
        );
        cell_journals
            .reconcile_fences(|thread| store.card(&ThreadId::new(thread)).is_some())
            .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e)))?;
        crate::thread_actions::reconcile_delete_receipts_on_startup(
            &opts.data_dir,
            store.as_ref(),
            &cell_journals,
        );
        let site_notes = match crate::screen::site_notes::SiteNotesStore::open(
            &opts.data_dir.join("site_notes.sqlite"),
        ) {
            Ok(store) => Arc::new(store),
            Err(err) => {
                tracing::warn!(error = %err, "site_notes.sqlite failed to open; site notes running in read-only seed mode");
                Arc::new(crate::screen::site_notes::SiteNotesStore::unavailable(
                    err.to_string(),
                ))
            }
        };
        // The sandbox probe outcome lives in memory only; a file an earlier build wrote to
        // remember a pass is deleted and never read.
        let legacy_probe_file = opts
            .data_dir
            .join(crate::screen::win_sandbox::LEGACY_PROBE_CACHE_FILE);
        match std::fs::remove_file(&legacy_probe_file) {
            Ok(()) => tracing::info!("deleted the old sandbox probe cache file"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(error = %err, "could not delete the old sandbox probe cache file")
            }
        }
        let sandbox_probe = Arc::new(crate::screen::win_sandbox::SandboxProbeState::new());
        let held_queues = load_held_queues(&opts.data_dir);
        let pen_links: Arc<std::sync::Mutex<Option<Arc<crate::pen_links::PenLinks>>>> =
            Arc::default();
        let fleet_pen_links = pen_links.clone();
        let fleet_pen_proto = crate::pen_service::pen_channel(&opts.data_dir).proto();
        let fleet_peers: crate::service::fleet_updater::RemotePeersFn = Arc::new(move || {
            let links = fleet_pen_links
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            let Some(links) = links else {
                return Vec::new();
            };
            links
                .bound_members()
                .into_iter()
                .map(|(pen_node_id, device_id, name)| {
                    crate::service::fleet_updater::pen_member_target(
                        fleet_pen_proto,
                        &pen_node_id,
                        &device_id,
                        &name,
                    )
                })
                .collect()
        });
        // GOAT2_RELEASE_BASE_URL, else this build's channel default (nightly host feed or the
        // stable releases/latest base), as `goat2 update` resolves it.
        let release_base_url = goat2_host_service::update::release_source::release_base_here(None);
        let fleet_backend = crate::service::fleet_updater::LiveFleetBackend::new(
            "This machine",
            goat2_host_kit::build_info::version(),
            release_base_url,
            fleet_peers,
        )
        .with_host_owner(opts.host_owner)
        .with_desktop_app_path(desktop_app_path_for_owner(opts.host_owner, &opts.data_dir));
        let fleet_backend = fleet_backend.with_data_dir(Some(opts.data_dir.clone()));
        let default_fleet_updater = Arc::new(crate::service::fleet_updater::FleetUpdater::new(
            Arc::new(fleet_backend),
        ));
        let client_tokens = crate::auth::ClientTokenStore::new(&opts.data_dir);
        let data_dir_for_remote_mcp = opts.data_dir.clone();
        let external_mailboxes = Arc::new(
            external_mailbox::ExternalMailboxStore::open(
                &opts.data_dir.join(external_mailbox::MAILBOX_DB_FILENAME),
            )
            .unwrap_or_else(|e| {
                tracing::warn!(error = ?e, "failed to open external_mailboxes.sqlite; falling back to in-memory store");
                external_mailbox::ExternalMailboxStore::open_in_memory()
                    .expect("in-memory external mailbox sqlite")
            }),
        );
        let host = Self {
            inner: Arc::new(Inner {
                doorbell: OnceLock::new(),
                storage_cleanup: Default::default(),
                worktree_snapshots: crate::worktree::snapshot::SnapshotStore::new(&opts.data_dir),
                title_jobs: Arc::new(tokio::sync::Semaphore::new(1)),
                title_running: Mutex::new(Default::default()),
                sched: Scheduler::new(opts.max_runs, opts.max_starts),
                pressure: Arc::new(crate::pressure::Monitor::new(
                    opts.pressure_settings.clone(),
                    std::time::SystemTime::now(),
                )),
                pressure_now: tokio::sync::watch::channel(crate::pressure::Snapshot::quiet(
                    std::time::SystemTime::now(),
                ))
                .0,
                fleet_reading: Mutex::new(None),
                disk_volumes: Mutex::new(HashMap::new()),
                disk_aliases: Mutex::new(HashMap::new()),
                disk_versions: Mutex::new(HashMap::new()),
                disk_retired: Mutex::new(HashMap::new()),
                disk_overflow: Mutex::new(None),
                disk_refresh: tokio::sync::Notify::new(),
                pressure_refresh: Arc::new(tokio::sync::Notify::new()),
                disk_sequence_floor: std::sync::atomic::AtomicU64::new(0),
                resource_sampled: std::sync::atomic::AtomicBool::new(false),
                pressure_feed: Mutex::new(()),
                disk_reader: disk_reader::DiskService::new(opts.disk_reader.clone()),
                fleet_work: Mutex::new(None),
                live_heads: Mutex::new(None),
                remote_links: OnceLock::new(),
                pen_service: OnceLock::new(),
                control_plane: OnceLock::new(),
                overflow_trigger: OnceLock::new(),
                pen_links: pen_links.clone(),
                fleet_observers: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                remote_dispatch: crate::mcp::remote_dispatch::RemoteDispatchService::open(
                    Some(&opts.data_dir),
                    Some(Arc::new(crate::mcp::remote_dispatch::PenPeerDialer::new(
                        pen_links,
                    ))),
                ),
                remote_update: Arc::new(crate::remote_update::RemoteUpdateCoordinator::open(
                    opts.data_dir.join("remote-update-state.json"),
                    std::num::NonZeroUsize::new(
                        crate::remote_update::DEFAULT_HOST_PUSH_CONCURRENCY,
                    )
                    .expect("default host push concurrency is > 0"),
                )),
                remote_update_executor: Mutex::new(Arc::new(
                    crate::remote_update_dispatch::DefaultRemoteUpdateExecutor,
                )),
                ssh_transport: Mutex::new(Arc::new(
                    crate::ssh::host_prepare::ProcessSshTransport::default(),
                )),
                ssh_connector: OnceLock::new(),
                identity_probes: OnceLock::new(),
                goat_probe: OnceLock::new(),
                code_joins: Arc::default(),
                fleet_updater: Mutex::new(default_fleet_updater),
                phones: OnceLock::new(),
                auto_update: OnceLock::new(),
                auto_update_task: Mutex::new(None),
                identity_alerts: Arc::default(),
                machine: OnceLock::new(),
                opts,
                store,
                gate_logs: Default::default(),
                stall,
                mcp_url: OnceLock::new(),
                cards_tx,
                card_forward: Default::default(),
                live: Mutex::new(HashMap::new()),
                actors: Mutex::new(HashMap::new()),
                workspace_strategies: Mutex::new(HashMap::new()),
                workspace_extras: Mutex::new(HashMap::new()),
                preparations: Mutex::new(HashMap::new()),
                runtime: Mutex::new(HashMap::new()),
                read_refreshes: Mutex::new(HashMap::new()),
                repository_keys: repository_keys::RepositoryKeys::default(),
                tokens: Mutex::new(HashMap::new()),
                client_tokens,
                remote_mcp: Arc::new(remote_mcp_tunnel::RemoteMcpController::new(
                    data_dir_for_remote_mcp,
                )),
                screen: Arc::new(
                    crate::screen::supervisor::Supervisor::with_app_engine(
                        {
                            let mut path =
                                crate::screen::child::helper_path().expect("host executable path");
                            // Integration-test executables live in target/debug/deps; packaged hosts
                            // and their helper are siblings.
                            if path
                                .parent()
                                .and_then(|p| p.file_name())
                                .is_some_and(|n| n == "deps")
                            {
                                path = path
                                    .parent()
                                    .and_then(|p| p.parent())
                                    .unwrap()
                                    .join(path.file_name().unwrap());
                            }
                            path
                        },
                        app_engine,
                    )
                    .with_phone_engine(phone_engine)
                    .with_tab_port(Some(
                        tab_port.clone() as Arc<dyn crate::screen::relay::TabPort>
                    ))
                    .with_cursor_phases(Some(cursor_phases.clone()))
                    .with_site_notes(Some(site_notes.clone()))
                    .with_emergency_stop(Some(computer_use_state.subscribe())),
                ),
                cell_journals,
                site_notes,
                ephemeral_scripts: Arc::new(crate::screen::journal::EphemeralScriptStore::new()),
                code_mode_probes: Arc::new(crate::mcp::code_mode::CodeModeProbeStore::new()),
                sandbox_probe,
                turn_code_task_counts: Mutex::new(HashMap::new()),
                screen_relay,
                browser_preview_frames,
                tab_port,
                approval_values: Arc::new(
                    crate::secrets::approval_values::ApprovalValues::default(),
                ),
                waiters: Mutex::new(HashMap::new()),
                wait_mode: Mutex::new(HashMap::new()),
                promoted_waits: Mutex::new(HashMap::new()),
                inflight_waits: Mutex::new(wait_promotion::WaitPromotionHub::default()),
                child_reservations: Mutex::new(HashMap::new()),
                child_registrations: Mutex::new(()),
                fences: Mutex::new(HashMap::new()),
                sessions: Mutex::new(HashMap::new()),
                memory_withdrawals: Default::default(),
                shutting_down: std::sync::atomic::AtomicBool::new(false),
                worktree_adoption_started: std::sync::atomic::AtomicBool::new(false),
                starting: Mutex::new(HashMap::new()),
                retiring_engines: Arc::new(Mutex::new(HashMap::new())),
                retire_seq: std::sync::atomic::AtomicU64::new(0),
                start_seq: std::sync::atomic::AtomicU64::new(0),
                starts_settled: tokio::sync::Notify::new(),
                bots: Mutex::new(Vec::new()),
                bot: crate::bot::BotState::with_model_policy(bot_model_policy),
                artifact_render: artifacts.as_ref().map(|store| {
                    Arc::new(
                        goat2_host_assets::artifact_render::ArtifactRenderService::new(
                            store.clone(),
                            // The same rule as the HTTP guard's default dev origins.
                            cfg!(debug_assertions),
                        ),
                    )
                }),
                artifacts,
                artifact_updates: tokio::sync::broadcast::channel(
                    crate::artifacts::UPDATES_CAPACITY,
                )
                .0,
                artifact_write_order: std::sync::Mutex::new(()),
                inbox_feed: inbox_feed::InboxFeed::default(),
                dedupe: Mutex::new(commands::DedupeCache::new()),
                held_queues: Mutex::new(held_queues),
                in_flight: Mutex::new(HashMap::new()),
                fork_cleanup_claims: Mutex::new(HashMap::new()),
                command_lock: command_lock::CommandLock::default(),
                bot_reconcile_lock: tokio::sync::Mutex::new(()),
                change_fences: Mutex::new(HashMap::new()),
                memory_warned: Mutex::new(HashSet::new()),
                terminals,
                devices,
                terminal_token_secret,
                cursor,
                cursor_phases,
                checkpoints,
                forge,
                pr_watch_lock: tokio::sync::Mutex::new(()),
                pr_sync_policy: Mutex::new(pr_sync::SweepPolicy::default()),
                pr_watch_cache: Mutex::new(pr_watch_cache),
                pr_watch_reads: Mutex::new(pr_watch::ReadState::default()),
                pr_watch_flushing: Mutex::new(HashMap::new()),
                assets,
                uploads,
                reply_inbox: Mutex::new(crate::api::ReplyInbox::new(
                    uuid::Uuid::new_v4().simple().to_string()[..16].to_owned(),
                )),
                reply_inbox_clock: Instant::now(),
                external_mailboxes,
                html_renders: Default::default(),
                cell_recovery: Default::default(),
                signin_links: Mutex::new((0, HashMap::new())),
                providers,
                projects,
                project_clones,
                project_scripts,
                settings,
                lan: Default::default(),
                computer_use_state,
                computer_use_control_lock: tokio::sync::Mutex::new(()),
                computer_use_stop_clock: Arc::new(Mutex::new(EmergencyStopClock::default())),
                appearance,
                skills,
                mcp_servers,
                secret_reader,
                passkey_backend,
                secret_clock,
                secret_requests: OnceLock::new(),
                secret_events,
                slack: Mutex::new(None),
                secret_answers_in_flight: Mutex::new(HashMap::new()),
                acp_registry: OnceLock::new(),
                search: OnceLock::new(),
                memory,
                usage_ledger,
                scheduled_tasks,
                diagnostics,
                mcp_telemetry: Arc::new(crate::diagnostics::McpTelemetry::new()),
                engine_groups_hook: Mutex::new(EngineGroupsNotifier { hook: None, seq: 0 }),
                tasks: Mutex::new(Vec::new()),
                merge_tasks: Mutex::new(Vec::new()),
                shutdown_lock: tokio::sync::Mutex::new(()),
                #[cfg(test)]
                merge_shutdown: tokio::sync::Notify::new(),
                #[cfg(test)]
                adoption_done: Arc::new(tokio::sync::Notify::new()),
                publish_order: Mutex::new(HashMap::new()),
                keys: Mutex::new(None),
                keys_refusal: Mutex::new(None),
                dev_import_lock: Mutex::new(()),
            }),
        };
        if let Some(engine) = &host.inner.opts.app_engine {
            let tx = host.inner.computer_use_state.clone();
            let clock = host.inner.computer_use_stop_clock.clone();
            let screen = Arc::downgrade(&host.inner.screen);
            let engine_weak = Arc::downgrade(engine);
            engine.set_control_state_observer(Arc::new(move |state| {
                let emergency_stopped = state.emergency_stopped;
                {
                    let mut guard = clock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if emergency_stopped {
                        guard.stop_epoch = guard.stop_epoch.wrapping_add(1);
                        guard.latest_stop_state = Some(state.clone());
                        let _ = tx.send_replace(state);
                    } else if guard.active_stops == 0
                        && !guard.resume_in_progress
                        && engine_weak
                            .upgrade()
                            .is_none_or(|e| !e.control_state().emergency_stopped)
                    {
                        let _ = tx.send_replace(state);
                    }
                }
                if emergency_stopped && let Some(screen) = screen.upgrade() {
                    let _ = screen.cancel_screen_cells();
                }
            }));
        }
        if let Some(desk) = &host.inner.opts.cua_desk {
            desk.attach(&host);
        }
        if let Some(phone_engine) = &host.inner.opts.phone_engine {
            let weak_store = Arc::downgrade(&host.inner.store);
            let policy = Arc::new(phone_policy::HostPhoneAccessPolicy::new(
                host.inner.devices.clone(),
                host.inner.computer_use_state.subscribe(),
                Arc::new(move |thread: &ThreadId| {
                    let store = weak_store.upgrade()?;
                    let card = store.card(thread)?;
                    card.project_id.as_ref().map(|pid| pid.as_str().to_owned())
                }),
            ));
            phone_engine.attach_access_policy(policy);
            phone_policy::spawn_device_event_watcher(&host.inner.devices, phone_engine);
        }
        card_forward::spawn(&host.inner);
        host.start_worktree_adoption();
        // Files of a thread on another machine are read from it over the peer link (H3).
        host.inner.assets.set_remote_reader(Arc::new(
            crate::mcp::remote_dispatch::PeerAssetReader {
                svc: host.inner.remote_dispatch.clone(),
            },
        ));
        // host_status.screenRelayReady follows the desktop's attachment (P3-S). The hook holds the
        // scheduler only, never the host (tests take the host's inner with Arc::get_mut).
        let sched = host.inner.sched.clone();
        host.inner
            .screen_relay
            .set_on_change(Box::new(move || sched.touch()));
        Ok(host)
    }

    pub(super) fn start_worktree_adoption(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .inner
            .worktree_adoption_started
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        let data = self.inner.opts.data_dir.clone();
        // Weak: this blocking worker is not tracked by shutdown and may run for up to 30 s; it
        // holds the store only while it reads the cards (adoption writes worktree records, never
        // the thread store), so the store and its lock never outlive the host through it.
        let store = Arc::downgrade(&self.inner.store);
        #[cfg(test)]
        let adoption_done = self.inner.adoption_done.clone();
        runtime.spawn(async move {
            let timeout = std::time::Duration::from_secs(30);
            let deadline = std::time::Instant::now() + timeout;
            let task = tokio::task::spawn_blocking(move || {
                let Some(cards) = store.upgrade().map(|store| store.cards()) else {
                    return Ok(());
                };
                crate::worktree::managed_record::adopt_once(&data, cards, deadline)
            });
            match tokio::time::timeout(timeout, task).await {
                Ok(Ok(Ok(()))) => {}
                Ok(Ok(Err(error))) => {
                    tracing::debug!(%error, "managed worktree adoption failed")
                }
                Ok(Err(error)) => {
                    tracing::debug!(%error, "managed worktree adoption worker failed")
                }
                Err(_) => tracing::debug!("managed worktree adoption timed out"),
            }
            #[cfg(test)]
            adoption_done.notify_one();
        });
    }
}

/// Returns the desktop `.app` bundle path only when the host is app-owned (`HostOwner::App`).
/// Headless `HostOwner::Service` hosts must not probe an unopened `.app` bundle on disk.
pub(crate) fn desktop_app_path_for_owner(
    owner: crate::config::HostOwner,
    data_dir: &std::path::Path,
) -> Option<PathBuf> {
    (owner == crate::config::HostOwner::App)
        .then(|| goat2_fleet::desktop_app::installed_path(data_dir))
        .flatten()
}

#[cfg(test)]
mod desktop_app_owner_tests {
    use super::desktop_app_path_for_owner;
    use crate::config::HostOwner;
    use std::path::Path;

    #[test]
    fn desktop_app_path_for_owner_is_none_for_service_and_present_for_app() {
        let data_dir = Path::new("/Users/example/.goat2");
        assert_eq!(
            desktop_app_path_for_owner(HostOwner::Service, data_dir),
            None,
            "headless service host must never probe an on-disk .app bundle"
        );
        assert_eq!(
            desktop_app_path_for_owner(HostOwner::App, data_dir),
            goat2_fleet::desktop_app::installed_path(data_dir),
            "app-owned host retains channel desktop app path"
        );
    }
}
