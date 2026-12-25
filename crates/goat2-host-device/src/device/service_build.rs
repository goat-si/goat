//! `DeviceService` constructors: wire the host, idle policy, physical iOS factory and background watchers.
use super::*;

impl DeviceService {
    pub fn new(data_dir: PathBuf, ui_token: String) -> Arc<Self> {
        let host = Arc::new(LocalDeviceHost::new(data_dir.clone()));
        let service = Self::with_host(data_dir, ui_token, host);
        service
            .allow_usbmuxd_auto_poll
            .store(true, std::sync::atomic::Ordering::Release);
        service
    }

    /// Build the service sharing a host-wide supervised `agent-iphone` daemon with
    /// `Goat2PhoneEngine` so `device.*` and `screen.phone()` never spawn competing daemons.
    #[cfg(feature = "native-rust-ios")]
    pub fn new_with_shared_phone_daemon(
        data_dir: PathBuf,
        ui_token: String,
        shared_phone_daemon: Arc<crate::physical_ios::NativeDaemon>,
    ) -> Arc<Self> {
        let host = Arc::new(LocalDeviceHost::new(data_dir.clone()));
        let service = Self::with_host_and_shared_phone_daemon(
            data_dir,
            ui_token,
            host,
            DeviceIdleConfig::default(),
            shared_phone_daemon,
        );
        service
            .allow_usbmuxd_auto_poll
            .store(true, std::sync::atomic::Ordering::Release);
        service
    }

    /// Build the service over any `DeviceHost` (`LocalDeviceHost` in production, `test_support::FakeDeviceHost`
    /// in tests).
    pub fn with_host(data_dir: PathBuf, ui_token: String, host: Arc<dyn DeviceHost>) -> Arc<Self> {
        Self::with_host_and_idle_config(data_dir, ui_token, host, DeviceIdleConfig::default())
    }

    /// Build the service with explicit idle reclamation timeouts (useful for deterministic tests).
    pub fn with_host_and_idle_config(
        data_dir: PathBuf,
        ui_token: String,
        host: Arc<dyn DeviceHost>,
        idle_config: DeviceIdleConfig,
    ) -> Arc<Self> {
        Self::with_host_idle_and_shared_daemon(data_dir, ui_token, host, idle_config, None)
    }

    /// Build the service over any `DeviceHost` sharing an explicit supervised `NativeDaemon`.
    #[cfg(feature = "native-rust-ios")]
    pub fn with_host_and_shared_phone_daemon(
        data_dir: PathBuf,
        ui_token: String,
        host: Arc<dyn DeviceHost>,
        idle_config: DeviceIdleConfig,
        shared_phone_daemon: Arc<crate::physical_ios::NativeDaemon>,
    ) -> Arc<Self> {
        Self::with_host_idle_and_shared_daemon(
            data_dir,
            ui_token,
            host,
            idle_config,
            Some(shared_phone_daemon),
        )
    }

    pub(super) fn with_host_idle_and_shared_daemon(
        data_dir: PathBuf,
        ui_token: String,
        host: Arc<dyn DeviceHost>,
        idle_config: DeviceIdleConfig,
        #[cfg(feature = "native-rust-ios")] shared_phone_daemon: Option<
            Arc<crate::physical_ios::NativeDaemon>,
        >,
        #[cfg(not(feature = "native-rust-ios"))] _shared_phone_daemon: Option<()>,
    ) -> Arc<Self> {
        let dir = data_dir.join("device/physical-ios");
        #[cfg(feature = "native-rust-ios")]
        let native_data_dir = data_dir.clone();
        #[cfg(feature = "native-rust-ios")]
        let factory_daemon = shared_phone_daemon.clone();
        let factory: PhysicalIosFactory = Arc::new(move || {
            #[cfg(feature = "native-rust-ios")]
            if crate::physical_ios::native_rust_ios_enabled() {
                let backend = match &factory_daemon {
                    Some(daemon) => crate::physical_ios::NativeRustIosBackend::with_shared_daemon(
                        Arc::clone(daemon),
                        native_data_dir.clone(),
                    ),
                    None => crate::physical_ios::NativeRustIosBackend::with_data_dir(
                        native_data_dir.clone(),
                    ),
                };
                return Ok(Arc::new(crate::physical_ios::PhysicalIosService::new(
                    Arc::new(backend),
                )));
            }
            let backend =
                crate::physical_ios::SidecarBackend::new(crate::physical_ios::SidecarConfig {
                    data_dir: dir.clone(),
                    install_mjpeg_fallback: false,
                    python_override: None,
                    script_override: None,
                    extra_env: Vec::new(),
                })?;
            Ok(Arc::new(crate::physical_ios::PhysicalIosService::new(
                Arc::new(backend),
            )))
        });
        Self::build_with_physical_ios(
            data_dir,
            ui_token,
            host,
            idle_config,
            factory,
            false,
            #[cfg(feature = "native-rust-ios")]
            shared_phone_daemon,
        )
    }

    pub fn with_host_and_physical_ios(
        data_dir: PathBuf,
        ui_token: String,
        host: Arc<dyn DeviceHost>,
        idle_config: DeviceIdleConfig,
        physical_ios_factory: PhysicalIosFactory,
    ) -> Arc<Self> {
        Self::build_with_physical_ios(
            data_dir,
            ui_token,
            host,
            idle_config,
            physical_ios_factory,
            true,
            #[cfg(feature = "native-rust-ios")]
            None,
        )
    }

    pub(super) fn build_with_physical_ios(
        data_dir: PathBuf,
        ui_token: String,
        host: Arc<dyn DeviceHost>,
        idle_config: DeviceIdleConfig,
        physical_ios_factory: PhysicalIosFactory,
        physical_ios_injected: bool,
        #[cfg(feature = "native-rust-ios")] shared_phone_daemon: Option<
            Arc<crate::physical_ios::NativeDaemon>,
        >,
    ) -> Arc<Self> {
        cleanup_legacy_agent_device_artifacts(&data_dir);
        let config = load_persisted_config(&data_dir);
        let initial_host = DeviceHostSummary {
            id: LOCAL_DEVICE_HOST_ID.to_owned(),
            kind: DeviceHostKind::Local,
            label: LOCAL_DEVICE_HOST_LABEL.to_owned(),
            platforms: vec![
                host.platform_availability(DevicePlatform::Ios),
                host.platform_availability(DevicePlatform::Android),
            ],
            tools: Some(inspect_tool_versions(&data_dir, None)),
            tool_inspection_error: None,
            hub_installed: is_device_hub_installed(&data_dir),
            agent_device_installed: false,
        };
        let state = DeviceServiceState {
            supports_host_retry: Some(true),
            supports_tool_update: Some(true),
            supports_tool_inspection: Some(true),
            supports_eas_hosts: Some(false),
            hosts: vec![initial_host],
            host_status: if config.enable_device_support {
                DeviceHostStatus::Idle
            } else {
                DeviceHostStatus::Disabled
            },
            host_status_detail: None,
            host_statuses: BTreeMap::new(),
            devices: Vec::new(),
            sessions: Vec::new(),
            booting_devices: None,
            booted_by: None,
            onboarding_completed: config.onboarding_completed,
            agent_access_enabled: config.enable_agent_device_access,
            block_sensitive_apps: config.block_sensitive_apps,
            phone_secure_screen_curtain: config.phone_secure_screen_curtain,
            protected_apps: service_phone_guards::shown(&config.protected_apps),
            project_agent_access: (!config.project_agent_access.is_empty())
                .then(|| config.project_agent_access.clone()),
            hub_base_path: DEVICE_HUB_ROUTE_PREFIX.to_owned(),
            revision: 0,
        };
        let (events_tx, _) = broadcast::channel(128);
        let (media_stop_tx, _) = watch::channel(false);
        let (media_revocations, _) = watch::channel(0u64);
        let phone_guards =
            service_phone_guards::PhoneGuardState::new(service_phone_guards::choice_of(&config));
        let inner = Arc::new(StdMutex::new(DeviceServiceInner {
            config,
            state,
            discovery_details: HashMap::new(),
            physical_ios: None,
            physical_ios_devices: Vec::new(),
            physical_ios_agent_tokens: HashMap::new(),
            physical_ios_wait_auth: HashMap::new(),
            paused_devices: std::collections::HashSet::new(),
            android_avd_aliases: HashMap::new(),
            android_control_grants: HashMap::new(),
            emulator_session_avds: HashMap::new(),
            replaced_emulator_sessions: Vec::new(),
            android_control_generation: 0,
            pending_android_revokes: Vec::new(),
            #[cfg(feature = "native-rust-ios")]
            android_bridge_rows: Vec::new(),
            missing_devices: HashMap::new(),
            left_android_phones: HashMap::new(),
            shutting_down: false,
        }));
        let android_keep_awake_store = data_dir.join("device").join("android-keep-awake.json");
        let service = Arc::new(Self {
            physical_ios_factory: StdRwLock::new(physical_ios_factory),
            physical_ios_injected,
            #[cfg(feature = "native-rust-ios")]
            shared_phone_daemon: shared_phone_daemon.clone(),
            allow_usbmuxd_auto_poll: std::sync::atomic::AtomicBool::new(false),
            phone_guards,
            #[cfg(feature = "native-rust-ios")]
            android_bridges: service_android_bridge::AndroidBridges::new(&data_dir),
            host,
            data_dir,
            local_host_base_url: StdMutex::new(None),
            ui_token,
            lifecycle_lock: AsyncMutex::new(()),
            hub_restart: Default::default(),
            hub_warnings: Default::default(),
            close_lock: AsyncMutex::new(()),
            shutdown_gate: StdMutex::new(std::collections::HashSet::new()),
            inner,
            events_tx,
            media_stop_tx,
            media_revocations,
            agent_releaser: AgentSessionReleaser::new(),
            idle_config,
            idle: IdleTracker::new(),
            idle_sweeper: StdMutex::new(None),
            emulator_idle: Default::default(),
            android_keep_awake: Arc::new(android_keep_awake::AndroidKeepAwake::with_store(
                {
                    #[cfg(test)]
                    let adb: Arc<dyn android_keep_awake::AdbShell> =
                        Arc::new(android_keep_awake::DisabledAdbShell);
                    #[cfg(not(test))]
                    let adb: Arc<dyn android_keep_awake::AdbShell> =
                        Arc::new(android_keep_awake::RealAdbShell);
                    adb
                },
                Some(android_keep_awake_store),
            )),
            presence_watch: StdMutex::new(None),
            discovery_requested: std::sync::atomic::AtomicBool::new(false),
            android_adb_probe: StdMutex::new(None),
            config_save_lock: AsyncMutex::new(()),
            ios_control_lock: AsyncMutex::new(()),
            android_settle_lock: AsyncMutex::new(()),
            unused_device_cleaner: StdRwLock::new(Arc::new({
                // Unit tests never run real Simulator or AVD tools unless a test injects fakes.
                #[cfg(test)]
                let cleaner = emulator_disk_cleaner::UnusedDeviceCleaner::refusing_tools();
                #[cfg(not(test))]
                let cleaner = emulator_disk_cleaner::UnusedDeviceCleaner::system();
                cleaner
            })),
            presence_probe: StdMutex::new({
                // Unit tests never touch real usbmuxd/adb unless a test injects a probe.
                #[cfg(test)]
                let probe: PresenceProbe =
                    Arc::new(|| Box::pin(async { DevicePresence::default() }));
                #[cfg(not(test))]
                let probe: PresenceProbe = Arc::new(|| Box::pin(probe_device_presence()));
                probe
            }),
            reconnect_pause: StdMutex::new(Arc::new(|pause| Box::pin(tokio::time::sleep(pause)))),
            phone_bridge: StdRwLock::new(None),
            human_input_sink: StdRwLock::new(None),
            simulator_probe: StdMutex::new({
                // Unit tests never run real simctl unless a test injects a probe.
                #[cfg(test)]
                let probe: SimulatorProbe = Arc::new(|| Box::pin(async { None }));
                #[cfg(not(test))]
                let probe: SimulatorProbe =
                    Arc::new(|| Box::pin(service_absence::booted_simulators()));
                probe
            }),
        });
        // The shared sidecar daemon starts with, and follows, the person's choice.
        #[cfg(feature = "native-rust-ios")]
        if let Some(toggles) = shared_phone_daemon
            .as_deref()
            .and_then(goat2_phone::SidecarDaemonProvider::guard_toggles)
        {
            service.follow_phone_guards(toggles);
        }
        #[cfg(feature = "native-rust-ios")]
        service.follow_phone_guards(service.android_bridges.toggles());
        #[cfg(feature = "native-rust-ios")]
        service.android_bridges.set_service(&service);
        service.start_idle_sweeper();
        service.start_presence_watch();
        service
    }
}
