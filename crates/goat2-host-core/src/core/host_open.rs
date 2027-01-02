//! Opening the host: [Host::open], project clones, [Host::open_with_factories] and worktree
//! adoption; [Host] methods moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;
use crate::projects::project_servers::ProjectServers;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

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

    pub fn project_servers(&self) -> &Arc<ProjectServers> {
        &self.inner.files.project_servers
    }

    pub fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        self.inner.forge.project_clones().subscribe()
    }

    pub fn start_project_clone(
        &self,
        req: crate::projects::StartProjectCloneRequest,
    ) -> Result<goat2_contracts::ProjectCloneStarted, Box<goat2_contracts::CommandError>> {
        self.inner.forge.project_clones().start(req)
    }

    pub async fn cancel_project_clone(
        &self,
        id: &str,
    ) -> goat2_contracts::ProjectCloneActionResult {
        self.inner.forge.project_clones().cancel(id).await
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
        crate::cua::HostTcc::capture_boot_identity();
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
        let bot_runtime = crate::bot::runtime::open(opts.bot_runtime)?;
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
        providers.attach_settings_store(Arc::clone(&settings));
        let appearance = Arc::new(crate::appearance::AppearanceStore::open(&opts.data_dir));
        // An agent theme left under review when the host stopped: revert it if its deadline passed,
        // otherwise revert it when it does (no window needs to be open).
        if let Err(error) = appearance.settle_review() {
            tracing::warn!(%error, "appearance review could not be settled at start");
        }
        appearance.arm_review_timer();
        let initial_settings = settings.get();
        let _ = std::fs::create_dir_all(&opts.data_dir);
        let device_id_res =
            goat2_fleet::identity::device_id(&opts.data_dir, || uuid::Uuid::new_v4().to_string());
        let persistent_environment_id = device_id_res
            .as_ref()
            .cloned()
            .unwrap_or_else(|_| format!("host-{}", opts.host_generation));
        let artifacts = crate::artifacts::open_store(
            opts.artifacts_store_enabled
                .unwrap_or_else(crate::artifacts::enabled_from_env),
            &opts.data_dir,
            &persistent_environment_id,
            initial_settings.artifact_storage_limit_gib,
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
        memory.hydrate_dream_model_from_settings(initial_settings.memory_dream_model.clone());
        if !initial_settings
            .memory_dream_authorized_providers
            .is_empty()
        {
            memory.sync_dream_authorized_providers(
                &initial_settings.memory_dream_authorized_providers,
            );
        }
        let scheduled_tasks = crate::scheduled_tasks::ScheduledTaskService::open(
            &opts.data_dir,
            opts.schedule_clock.clone(),
        )
        .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e.to_string())))?;
        let skills = crate::skills::GlobalSkills::for_data_dir(&opts.data_dir);
        let provider_accounts = Arc::new(crate::secrets::ProviderAccounts::new(&opts.data_dir));
        let secret_reader: Arc<dyn crate::secrets::ReferenceReader> =
            opts.secret_reader.clone().unwrap_or_else(|| {
                Arc::new(crate::secrets::HostReferenceReader::from_data_dir(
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
        let tab_port = Arc::new(crate::screen::headless_browser::FallbackTabPort::new(
            screen_relay.clone(),
            opts.headless_browser.clone(),
        ));
        let (engine_router, chrome) =
            crate::screen::engines::host_routing_port_with_chrome_and_live(
                tab_port.clone(),
                "this machine",
                opts.chrome_bridge.clone(),
                Some(opts.data_dir.clone()),
            );
        let engine_router = Arc::new(engine_router);
        let browser_preview_frames = opts.browser_preview_frames.clone().unwrap_or_else(|| {
            crate::screen::live_frames::BrowserLiveFramesHub::from_tabs(tab_port.clone())
        });
        if let Some(chrome) = chrome {
            browser_preview_frames.show_attached(engine_router.clone(), chrome);
        }
        let mcp_servers = crate::mcp_servers::McpServerStore::open(&opts.data_dir)
            .map(Arc::new)
            .map_err(|e| {
                tracing::warn!(
                    kind = e.kind(),
                    "secrets store for external MCP servers is not available"
                );
                e.to_string()
            });
        let mcp_oauth =
            match goat2_host_mcp::oauth::McpOAuthBroker::open(&opts.data_dir, settings.clone()) {
                Ok(broker) => Some(Arc::new(broker)),
                Err(e) => {
                    tracing::warn!(kind = e.kind(), "MCP OAuth token store is not available");
                    None
                }
            };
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
        let project_servers = ProjectServers::new(&opts.data_dir, &terminals, &settings, &projects);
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
        let surface_assets = assets.clone();
        tab_port.set_surface_icon_store(Arc::new(move |url| {
            surface_assets.store_surface_icon_data_url(url)
        }));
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
        // Optional journal upkeep after fence and receipt reconciliation, off the startup path.
        cell_journals.spawn_background_upkeep();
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
        let held_queues = QueueHoldStore::load(&opts.data_dir);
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
        let board = goat2_host_ports::board::HostBoardRuntime::open(
            opts.data_dir.join("threads"),
            uploads.clone(),
        )
        .map_err(|e| crate::store::StoreError::Io(std::io::Error::other(e.to_string())))?;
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
        let archive_teardown_grace = opts.archive_teardown_grace;
        let host = Self {
            inner: Arc::new(Inner {
                doorbell: OnceLock::new(),
                forge: host_forge::ForgeState::new(
                    &opts.data_dir,
                    checkpoints,
                    forge,
                    pr_watch_cache,
                    projects,
                    project_clones,
                    project_scripts,
                ),
                text_jobs: Default::default(),
                sched: Scheduler::new_with_hardware_limit(opts.max_runs, opts.max_starts),
                pressure: host_pressure::PressureState::new(&opts),
                mesh: host_mesh::MeshState::new(&opts.data_dir, pen_links, device_id_res),
                fleet_updater: Mutex::new(default_fleet_updater),
                auto_update: OnceLock::new(),
                auto_update_task: Mutex::new(None),
                opts,
                store,
                gate_logs: Default::default(),
                stall,
                cards_tx,
                card_forward: Default::default(),
                live: Mutex::new(HashMap::new()),
                actors: Mutex::new(HashMap::new()),
                runtime: Mutex::new(HashMap::new()),
                read_refreshes: Mutex::new(HashMap::new()),
                mcp: host_mcp::McpState::new(
                    Arc::new(remote_mcp_tunnel::RemoteMcpController::new(
                        data_dir_for_remote_mcp.clone(),
                    )),
                    external_mailboxes,
                    mcp_servers,
                    mcp_oauth,
                    goat2_host_ports::connectors::ConnectorService::open(&data_dir_for_remote_mcp)
                        .inspect_err(|err| tracing::error!(%err, "ConnectorService open failed; failing closed"))
                        .ok(),
                    Arc::new(board),
                ),
                screen: host_screen::ScreenState::new(
                    Arc::new(
                        crate::screen::supervisor::Supervisor::with_app_engine(
                            {
                                let mut path = crate::screen::child::helper_path()
                                    .expect("host executable path");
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
                        // Always a router: a host without phones can still drive another machine's.
                        .with_phone_engine(Some(
                            crate::screen::phone_port::RoutingPhoneEngine::wrap(phone_engine),
                        ))
                        .with_tab_port(Some(
                            engine_router.clone() as Arc<dyn crate::screen::relay::TabPort>
                        ))
                        .with_cursor_phases(Some(cursor_phases.clone()))
                        .with_site_notes(Some(site_notes.clone()))
                        .with_browser_policy(
                            engine_router
                                .install_browser_policy(tab_port.clone(), settings.watch()),
                        )
                        .with_emergency_stop(Some(computer_use_state.subscribe())),
                    ),
                    cell_journals,
                    site_notes,
                    sandbox_probe,
                    screen_relay,
                    tab_port,
                    engine_router,
                    browser_preview_frames,
                    devices,
                    cursor,
                    cursor_phases,
                    computer_use_state,
                ),
                child_waits: ChildWaitState::default(),
                fences: Mutex::new(HashMap::new()),
                sessions: Mutex::new(HashMap::new()),
                engine_lifecycle: EngineLifecycleState::default(),
                bot: host_bot::BotState::new(bot_model_policy, scheduled_tasks, bot_runtime),
                dedupe: Mutex::new(commands::DedupeCache::new()),
                held_queues: Mutex::new(held_queues),
                in_flight: Mutex::new(HashMap::new()),
                fork_cleanup_claims: Mutex::new(HashMap::new()),
                command_lock: command_lock::CommandLock::default(),
                change_fences: Mutex::new(HashMap::new()),
                files: host_files::FilesState::new(
                    artifacts,
                    terminals,
                    terminal_token_secret,
                    assets,
                    uploads,
                    archive_teardown_grace,
                    project_servers,
                ),
                signin_links: Mutex::new((0, HashMap::new())),
                providers,
                settings,
                appearance,
                skills,
                acp_registry: OnceLock::new(),
                search: OnceLock::new(),
                secrets: host_secrets::SecretsState::new(
                    client_tokens,
                    secret_reader,
                    provider_accounts,
                    passkey_backend,
                    secret_clock,
                    secret_events,
                    memory,
                ),
                usage_ledger,
                diagnostics,
                engine_groups_hook: Mutex::new(EngineGroupsNotifier {
                    hook: None,
                    seq: 0,
                    wake: Arc::default(),
                }),
                tasks: Mutex::default(),
                merge_tasks: Mutex::new(Vec::new()),
                shutdown_lock: tokio::sync::Mutex::new(()),
                #[cfg(any(test, feature = "test-support"))]
                merge_shutdown: tokio::sync::Notify::new(),
                publish_order: Default::default(),
                dev_import_lock: Mutex::new(()),
            }),
        };
        host.inner
            .providers
            .set_sign_in_environment_store(Arc::new(SignInValues(Arc::downgrade(&host.inner))));
        host.inner.providers.set_interactive_ui_policy(Arc::new(
            host_adapters::HostInteractiveUiPolicy(Arc::downgrade(&host.inner)),
        ));
        host_screen::attach_app_engine_observer(&host);
        mcp_oauth_scope::install(&host);
        let weak = host.downgrade();
        (host.inner.mesh.remote_dispatch()).set_workspace_data(Arc::new(move |thread| {
            weak.upgrade()
                .is_none_or(|host| host.keeps_workspace_data(thread))
        }));
        if let Some(desk) = &host.inner.opts.cua_desk {
            desk.attach(&host);
        }
        if let Some(phone_engine) = &host.inner.opts.phone_engine {
            let weak_store = Arc::downgrade(&host.inner.store);
            let policy = Arc::new(phone_policy::HostPhoneAccessPolicy::new(
                host.inner.screen.devices().clone(),
                host.inner.screen.computer_use_state().subscribe(),
                Arc::new(move |thread: &ThreadId| {
                    let store = weak_store.upgrade()?;
                    let card = store.card(thread)?;
                    card.project_id.as_ref().map(|pid| pid.as_str().to_owned())
                }),
            ));
            phone_engine.attach_access_policy(policy);
            phone_policy::spawn_device_event_watcher(host.inner.screen.devices(), phone_engine);
        }
        card_forward::spawn(&host.inner);
        // `screen.phone({ host })` reaches other machines' phones over Pen 2 (S6 / 6C-3).
        if let Some(router) = host.inner.screen.supervisor().phone_engine() {
            router.attach_remote_transport(Arc::new(
                crate::mcp::remote_dispatch::PeerPhoneTransport(Arc::downgrade(&host.inner)),
            ));
        }
        host.start_worktree_adoption();
        // Files of a thread on another machine are read from it over the peer link (H3).
        host.inner.files.assets().set_remote_reader(Arc::new(
            crate::mcp::remote_dispatch::PeerAssetReader {
                svc: host.inner.mesh.remote_dispatch().clone(),
            },
        ));
        // Wire the H-23 low-memory watchdog and host pressure feed to the memory embedding worker
        // (holds only Weak<BekkoModelManager> + watch::Receiver, never host.inner).
        host.inner
            .secrets
            .memory()
            .attach_pressure_monitor(host.inner.pressure.monitor(), host.watch_pressure());
        // host_status.screenRelayReady follows the desktop's attachment (P3-S). The hook holds the
        // scheduler only, never the host (tests take the host's inner with Arc::get_mut).
        let sched = host.inner.sched.clone();
        host.inner
            .screen
            .screen_relay()
            .set_on_change(Box::new(move || sched.touch()));
        Ok(host)
    }

    pub(super) fn start_worktree_adoption(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .inner
            .forge
            .worktree_adoption_started()
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        let data = self.inner.opts.data_dir.clone();
        // Weak: this blocking worker is not tracked by shutdown and may run for up to 30 s; it
        // holds the store only while it reads the cards (adoption writes worktree records, never
        // the thread store), so the store and its lock never outlive the host through it.
        let store = Arc::downgrade(&self.inner.store);
        #[cfg(any(test, feature = "test-support"))]
        let adoption_done = self.inner.forge.adoption_done().clone();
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
            #[cfg(any(test, feature = "test-support"))]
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
