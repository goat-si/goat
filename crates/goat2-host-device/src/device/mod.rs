//! Local iOS Simulator device subsystem (`DeviceService` orchestration & config persistence).
//!
//! Port of GOAT 1 `DeviceService.ts` (`916b5ccc1b2`). Re-exports all wire types from `types.rs`.

pub mod agent;
pub mod android_adb;
mod android_keep_awake;
mod android_routes;
pub mod host;
pub mod local_host;
pub mod operations;
pub mod proxy;
pub mod toolchain;

mod actions;
mod actions_android;
mod android_env;
mod config;
mod emulator_idle;
mod hub_human_input;
mod hub_proxy;
mod local_host_proc;
mod media_tickets;
mod mjpeg;
mod phone_relay;
#[cfg(test)]
mod physical_ios_wiring_tests;
#[cfg(test)]
mod proxy_tests;
mod remote_phone;
#[cfg(test)]
mod seam_tests;
mod serve_emu_idle;
mod settings_remote;
#[cfg(all(test, unix))]
mod test_exec;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod types;

pub use agent::physical_ios_recovery_hint;
pub use phone_relay::{AndroidAdbProbe, AndroidRead};
pub use types::*;

pub const PHYSICAL_IOS_DEVICE_HOST_ID: &str = "physical-ios";

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, RwLock as StdRwLock};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex as AsyncMutex, broadcast, watch};
use tokio::task::AbortHandle;

use self::config::{
    ANDROID_UNIDENTIFIED_PREFIX, PersistedDeviceConfig, android_control_key, android_hardware_key,
    android_unidentified_key, config_allows_project, ios_control_key, load_persisted_config,
    save_persisted_config, usb_control_allowed,
};

use self::agent::{
    AgentCloseResult, AgentSessionReleaser, AgentSessionTarget, agent_device_session,
    cleanup_legacy_agent_device_artifacts, device_quick_start,
};
use self::host::DeviceHost;
use self::local_host::{LocalDeviceHost, LocalHostReady};
use self::toolchain::{DeviceToolKind, inspect_tool_versions, is_device_hub_installed};

const DEFAULT_AGENT_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const DEFAULT_HUB_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShutdownPolicy {
    OwnedOnly,
    ExplicitUserStop,
}

/// Devices one close holds in `DeviceService::shutdown_gate`; removed when dropped.
struct ShutdownGateEntries<'a> {
    gate: &'a StdMutex<std::collections::HashSet<(String, String)>>,
    keys: Vec<(String, String)>,
}

impl Drop for ShutdownGateEntries<'_> {
    fn drop(&mut self) {
        let mut gate = self.gate.lock().unwrap_or_else(|p| p.into_inner());
        for key in &self.keys {
            gate.remove(key);
        }
    }
}

/// Idle reclamation thresholds for GOAT-owned device helpers (`expo-device-hub`, physical iOS
/// streams) and for Android emulators GOAT booted (`emulator_idle`, `None` = never). Simulators,
/// physical devices and emulators GOAT did not boot are never shut down automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceIdleConfig {
    pub agent_idle_timeout: Duration,
    pub hub_idle_timeout: Duration,
    pub emulator_idle_timeout: Option<Duration>,
}

impl Default for DeviceIdleConfig {
    fn default() -> Self {
        let emulator = std::env::var(emulator_idle::EMULATOR_IDLE_TIMEOUT_ENV).ok();
        Self {
            agent_idle_timeout: DEFAULT_AGENT_IDLE_TIMEOUT,
            hub_idle_timeout: DEFAULT_HUB_IDLE_TIMEOUT,
            emulator_idle_timeout: emulator_idle::emulator_idle_timeout_from(emulator.as_deref()),
        }
    }
}

struct ResourceLeaseState {
    active_leases: usize,
    last_activity: Instant,
    stopping: bool,
}

impl ResourceLeaseState {
    fn new(now: Instant) -> Self {
        Self {
            active_leases: 0,
            last_activity: now,
            stopping: false,
        }
    }
}

struct IdleTracker {
    hub: StdMutex<ResourceLeaseState>,
    hub_stopping: watch::Sender<bool>,
}

impl IdleTracker {
    fn new() -> Arc<Self> {
        let now = Instant::now();
        Arc::new(Self {
            hub: StdMutex::new(ResourceLeaseState::new(now)),
            hub_stopping: watch::channel(false).0,
        })
    }

    fn is_hub_due(&self, timeout: Duration) -> bool {
        let state = self.hub.lock().unwrap_or_else(|p| p.into_inner());
        !state.stopping && state.active_leases == 0 && state.last_activity.elapsed() >= timeout
    }

    fn try_claim_hub_stop(self: &Arc<Self>, timeout: Duration) -> Option<HubStopClaimGuard> {
        let mut state = self.hub.lock().unwrap_or_else(|p| p.into_inner());
        if state.stopping || state.active_leases > 0 || state.last_activity.elapsed() < timeout {
            return None;
        }
        state.stopping = true;
        self.hub_stopping.send_replace(true);
        Some(HubStopClaimGuard {
            tracker: self.clone(),
        })
    }
}

struct HubStopClaimGuard {
    tracker: Arc<IdleTracker>,
}

impl Drop for HubStopClaimGuard {
    fn drop(&mut self) {
        let mut state = self.tracker.hub.lock().unwrap_or_else(|p| p.into_inner());
        state.stopping = false;
        state.last_activity = Instant::now();
        self.tracker.hub_stopping.send_replace(false);
    }
}

/// RAII lease keeping the local `expo-device-hub` protected while an RPC, HTTP stream, WS proxy,
/// or WebRTC peer is active. Dropping it records the completion timestamp before releasing the lease.
pub(crate) struct HubLeaseGuard {
    tracker: Arc<IdleTracker>,
}

impl Drop for HubLeaseGuard {
    fn drop(&mut self) {
        let mut state = self.tracker.hub.lock().unwrap_or_else(|p| p.into_inner());
        state.last_activity = Instant::now();
        state.active_leases = state.active_leases.saturating_sub(1);
    }
}

struct DeviceServiceInner {
    config: PersistedDeviceConfig,
    state: DeviceServiceState,
    discovery_details: HashMap<String, String>,
    physical_ios: Option<Arc<crate::physical_ios::PhysicalIosService>>,
    physical_ios_devices: Vec<DeviceSummary>,
    physical_ios_agent_tokens: HashMap<String, Option<String>>,
    physical_ios_wait_auth: HashMap<String, DeviceWaitAuth>,
    /// Operator-paused non-physical-iOS devices (physical Android, iOS Simulator, Android Emulator),
    /// keyed by `(host_id, device_id)`. Kept across discovery refreshes until the person resumes.
    paused_devices: std::collections::HashSet<(String, String)>,
    /// Active Android AVD name -> running ADB emulator serial aliases keyed by `(host_id, avd_name)`
    /// for open Android emulator sessions (AND-01). Cleaned up on close/stop/disable.
    android_avd_aliases: HashMap<(String, String), String>,
    /// Operator grants of agent control for physical Android phones, keyed by
    /// `(host_id, adb serial)` with the hardware serial adb reported when the grant was made (if
    /// any). Absent means read-only (`allowControl: false`). Kept in memory only, so a host restart
    /// revokes every grant; a phone that drops out of discovery, an adb disconnect, device support
    /// off and shutdown revoke too. Each adb transport (USB, Wi-Fi) is its own row and needs its own
    /// grant; revoking one revokes every grant not proven to be a different phone.
    android_control_grants: HashMap<(String, String), Option<String>>,
    /// Bumped by every Android control revoke (operator, adb disconnect, device support off,
    /// shutdown). A grant that read the phone's identity before a revoke landed is refused, so an
    /// in-flight grant can never undo a revoke that already returned.
    android_control_generation: u64,
    /// Android serials whose grant discovery dropped (unplugged, or moved from USB to Wi-Fi): the phone
    /// engine's control of them is ended by the next [DeviceService::settle_android_grants].
    pending_android_revokes: Vec<String>,
    shutting_down: bool,
}

pub type PhysicalIosFactory = Arc<
    dyn Fn() -> Result<
            Arc<crate::physical_ios::PhysicalIosService>,
            crate::physical_ios::PhysicalIosError,
        > + Send
        + Sync,
>;

/// Builds the single host-wide supervised `agent-iphone serve` daemon shared across
/// `DeviceService` (`PhysicalIosService`) and `Goat2PhoneEngine` (`screen.phone()`) when the
/// pure-Rust physical iOS backend is enabled.
#[cfg(feature = "native-rust-ios")]
pub fn shared_native_phone_daemon(
    data_dir: &Path,
) -> Option<Arc<crate::physical_ios::NativeDaemon>> {
    crate::physical_ios::native_rust_ios_enabled().then(|| {
        let daemon = Arc::new(crate::physical_ios::NativeDaemon::for_data_dir(
            data_dir.to_path_buf(),
        ));
        daemon.mark_shared();
        daemon
    })
}

/// Bridge between `DeviceService` and the host phone engine so emergency stops,
/// per-device pauses, and operator resumes stay synchronized across `/api/device/state`,
/// SSE snapshots, and phone automation sessions.
#[async_trait::async_trait]
pub trait PhoneEngineBridge: Send + Sync {
    fn is_emergency_stopped(&self) -> bool;
    fn is_device_stopped(&self, device_id: &str) -> bool;
    async fn resume_device(&self, device_id: &str);
    async fn resume_all(&self);
    /// Drops any agent control lease on `device_id` right away, e.g. after the operator turns
    /// control off for a physical Android phone. The access policy already denies the next
    /// mutation; this also ends a lease the engine still holds.
    async fn revoke_device_control(&self, _device_id: &str) {}
}

/// Receives a person's tap (`false`) or typing (`true`) on a device from a live preview, so the
/// phone engine yields agent mutations there; returns true when that opened a new yield episode.
pub type HumanInputSink = Arc<dyn Fn(&str, bool) -> bool + Send + Sync>;

/// Central Stage 1 local iOS Simulator device service.
pub struct DeviceService {
    physical_ios_factory: PhysicalIosFactory,
    physical_ios_injected: bool,
    #[cfg(feature = "native-rust-ios")]
    shared_phone_daemon: Option<Arc<crate::physical_ios::NativeDaemon>>,
    allow_usbmuxd_auto_poll: std::sync::atomic::AtomicBool,
    block_sensitive_apps: std::sync::atomic::AtomicBool,
    data_dir: PathBuf,
    local_host_base_url: StdMutex<Option<String>>,
    ui_token: String,
    host: Arc<dyn DeviceHost>,
    lifecycle_lock: AsyncMutex<()>,
    close_lock: AsyncMutex<()>,
    /// Devices a `device.close({ shutdown: true })` is shutting down, keyed by
    /// `(host_id, device_id)`. Session admission checks it under this lock, so no thread can
    /// open a device between the close's "no other holder" check and the shutdown itself.
    shutdown_gate: StdMutex<std::collections::HashSet<(String, String)>>,
    inner: Arc<StdMutex<DeviceServiceInner>>,
    events_tx: broadcast::Sender<DeviceServiceState>,
    media_stop_tx: watch::Sender<bool>,
    /// Counts media stops (device support off, host shutdown). Unlike the boolean stop watch, a disable quickly
    /// followed by a re-enable can never coalesce away: any change seen means at least one stop happened.
    media_revocations: watch::Sender<u64>,
    agent_releaser: AgentSessionReleaser,
    idle_config: DeviceIdleConfig,
    idle: Arc<IdleTracker>,
    idle_sweeper: StdMutex<Option<AbortHandle>>,
    emulator_idle: emulator_idle::EmulatorIdleShutdown,
    android_keep_awake: Arc<android_keep_awake::AndroidKeepAwake>,
    presence_watch: StdMutex<Option<AbortHandle>>,
    presence_probe: StdMutex<PresenceProbe>,
    /// Set by the first full device list (a person or agent asked for devices) and cleared when device support
    /// turns off. Device support is on by default, so presence polling waits for this: event subscribers alone
    /// (the host's own phone-policy watcher subscribes at startup) never start usbmuxd/adb probes or the hub.
    discovery_requested: std::sync::atomic::AtomicBool,
    phone_bridge: StdRwLock<Option<Arc<dyn PhoneEngineBridge>>>,
    human_input_sink: StdRwLock<Option<HumanInputSink>>,
    /// Answers the phone relay's Android reads (`dumpsys window windows`, `screencap`); `None`
    /// uses adb. Tests set a fake.
    android_adb_probe: StdMutex<Option<phone_relay::AndroidAdbProbe>>,
    /// Serialises writes of `config.json`: each save writes the in-memory config as it is then, so a
    /// person's phone control change and a settings change never overwrite each other on disk.
    config_save_lock: AsyncMutex<()>,
    /// Serialises a person's physical iPhone/iPad control changes (Disable, Enable) end to end.
    ios_control_lock: AsyncMutex<()>,
    /// One Android settle at a time ([DeviceService::settle_android_grants]).
    android_settle_lock: AsyncMutex<()>,
}

/// Which phones are attached right now, from usbmuxd (iOS, USB and paired Wi-Fi) and the adb
/// server (Android serial + state). Compared tick to tick by the presence watcher.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DevicePresence {
    pub(crate) ios: std::collections::BTreeSet<String>,
    pub(crate) adb: std::collections::BTreeSet<String>,
}

pub(crate) type PresenceProbe = Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = DevicePresence> + Send>>
        + Send
        + Sync,
>;

/// How often the presence watcher looks for attached/detached phones while a client listens.
pub(crate) const PRESENCE_WATCH_INTERVAL: Duration = Duration::from_secs(6);

impl Drop for DeviceService {
    fn drop(&mut self) {
        for slot in [&self.idle_sweeper, &self.presence_watch] {
            if let Some(handle) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() {
                handle.abort();
            }
        }
    }
}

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

    fn with_host_idle_and_shared_daemon(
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

    fn build_with_physical_ios(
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
            project_agent_access: (!config.project_agent_access.is_empty())
                .then(|| config.project_agent_access.clone()),
            hub_base_path: DEVICE_HUB_ROUTE_PREFIX.to_owned(),
            revision: 0,
        };
        let (events_tx, _) = broadcast::channel(128);
        let (media_stop_tx, _) = watch::channel(false);
        let (media_revocations, _) = watch::channel(0u64);
        let initial_block_sensitive_apps = config.block_sensitive_apps;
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
            android_control_generation: 0,
            pending_android_revokes: Vec::new(),
            shutting_down: false,
        }));
        let android_keep_awake_store = data_dir.join("device").join("android-keep-awake.json");
        let service = Arc::new(Self {
            physical_ios_factory,
            physical_ios_injected,
            #[cfg(feature = "native-rust-ios")]
            shared_phone_daemon,
            allow_usbmuxd_auto_poll: std::sync::atomic::AtomicBool::new(false),
            block_sensitive_apps: std::sync::atomic::AtomicBool::new(initial_block_sensitive_apps),
            host,
            data_dir,
            local_host_base_url: StdMutex::new(None),
            ui_token,
            lifecycle_lock: AsyncMutex::new(()),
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
            presence_probe: StdMutex::new({
                // Unit tests never touch real usbmuxd/adb unless a test injects a probe.
                #[cfg(test)]
                let probe: PresenceProbe =
                    Arc::new(|| Box::pin(async { DevicePresence::default() }));
                #[cfg(not(test))]
                let probe: PresenceProbe = Arc::new(|| Box::pin(probe_device_presence()));
                probe
            }),
            phone_bridge: StdRwLock::new(None),
            human_input_sink: StdRwLock::new(None),
        });
        service.start_idle_sweeper();
        service.start_presence_watch();
        service
    }

    pub(crate) fn android_keep_awake(&self) -> &Arc<android_keep_awake::AndroidKeepAwake> {
        &self.android_keep_awake
    }

    #[cfg(test)]
    pub(crate) fn set_presence_probe_for_test(&self, probe: PresenceProbe) {
        *self
            .presence_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = probe;
    }

    /// Bounded "plug in and see it" discovery: every `PRESENCE_WATCH_INTERVAL`, while device
    /// support is on and at least one client is subscribed to device events, compare the
    /// attached-phone fingerprint and refresh the device list only when it changed. No work at
    /// all when disabled or unwatched; aborted on drop and stopped by shutdown.
    fn start_presence_watch(self: &Arc<Self>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let weak = Arc::downgrade(self);
        let abort = handle
            .spawn(async move {
                let mut last = None;
                loop {
                    tokio::time::sleep(PRESENCE_WATCH_INTERVAL).await;
                    let Some(svc) = weak.upgrade() else {
                        break;
                    };
                    if svc
                        .inner
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .shutting_down
                    {
                        break;
                    }
                    // Finish Android restores a failure or a previous host left pending, even
                    // with nobody watching (the device may have just come back).
                    if svc.android_keep_awake.has_pending() {
                        svc.android_keep_awake.retry_pending().await;
                    }
                    svc.presence_tick(&mut last).await;
                }
            })
            .abort_handle();
        *self
            .presence_watch
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(abort);
    }

    /// One presence check. Returns whether it refreshed the device list. The first check after
    /// a client starts listening only records a baseline (that client already listed devices).
    pub(crate) async fn presence_tick(&self, last: &mut Option<DevicePresence>) -> bool {
        if self.events_tx.receiver_count() == 0
            || !self.is_enabled_and_active()
            || !self
                .discovery_requested
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            *last = None;
            return false;
        }
        let probe = self
            .presence_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let now = probe().await;
        let changed = last.as_ref().is_some_and(|prev| prev != &now);
        *last = Some(now);
        if changed && let Err(err) = self.list(false, None).await {
            tracing::warn!(error = %err.message, "device presence refresh failed");
        }
        changed
    }

    fn start_idle_sweeper(self: &Arc<Self>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let sweep_interval = self
            .idle_config
            .agent_idle_timeout
            .min(self.idle_config.hub_idle_timeout)
            .checked_div(2)
            .unwrap_or(Duration::from_secs(30))
            .clamp(Duration::from_millis(20), Duration::from_secs(30));
        let weak = Arc::downgrade(self);
        let abort = handle
            .spawn(async move {
                loop {
                    tokio::time::sleep(sweep_interval).await;
                    let Some(svc) = weak.upgrade() else {
                        break;
                    };
                    svc.reclaim_idle_if_due().await;
                }
            })
            .abort_handle();
        *self.idle_sweeper.lock().unwrap_or_else(|p| p.into_inner()) = Some(abort);
    }

    pub(crate) async fn acquire_hub_lease(&self) -> HubLeaseGuard {
        loop {
            let mut rx = {
                let mut state = self.idle.hub.lock().unwrap_or_else(|p| p.into_inner());
                if !state.stopping {
                    state.active_leases += 1;
                    state.last_activity = Instant::now();
                    return HubLeaseGuard {
                        tracker: self.idle.clone(),
                    };
                }
                self.idle.hub_stopping.subscribe()
            };
            let _ = rx.wait_for(|&stopping| !stopping).await;
        }
    }

    /// Reclaim idle `expo-device-hub` and idle physical iOS streams once no sessions, in-flight
    /// operations, or media streams remain. Serializes stop claims with lease admission so an
    /// active operation can never lose its hub mid-flight. Of running devices it stops only
    /// unused Android emulators GOAT booted (`emulator_idle`).
    pub async fn reclaim_idle_if_due(&self) {
        self.reclaim_idle_emulators().await;
        let (phys, protected) = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            (
                guard.physical_ios.clone(),
                session_protected_physical_ios(&guard),
            )
        };
        if let Some(phys) = phys {
            phys.reclaim_idle_at_protecting(Instant::now(), &protected)
                .await;
        }
        if !self.idle.is_hub_due(self.idle_config.hub_idle_timeout) {
            return;
        }
        let _lifecycle = self.lifecycle_lock.lock().await;
        let state = self.state().await;
        if !state.sessions.is_empty() || self.agent_releaser.has_pending() {
            return;
        }

        let booting_empty = state.booting_devices.as_ref().is_none_or(Vec::is_empty);
        if self.is_enabled()
            && booting_empty
            && let Some(_hub_claim) = self
                .idle
                .try_claim_hub_stop(self.idle_config.hub_idle_timeout)
            && self.host.hub_origin().await.is_some()
        {
            self.host.stop_hub().await;
            self.publish(false, |cur, _| {
                let mut next = cur.clone();
                if next.host_status == DeviceHostStatus::Ready {
                    next.host_status = DeviceHostStatus::Idle;
                }
                next.host_statuses.remove(LOCAL_DEVICE_HOST_ID);
                next
            });
        }
    }

    pub fn media_stop_watch(&self) -> watch::Receiver<bool> {
        self.media_stop_tx.subscribe()
    }

    /// Changes each time device media is stopped (support turned off, host shutdown); the hub proxy revokes every
    /// media ticket on each change.
    pub fn media_revocation_watch(&self) -> watch::Receiver<u64> {
        self.media_revocations.subscribe()
    }

    fn stop_media(&self) {
        let _ = self.media_stop_tx.send(true);
        self.media_revocations
            .send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn ui_token(&self) -> &str {
        &self.ui_token
    }

    /// Record the local GOAT host HTTP origin (e.g. `http://127.0.0.1:<port>`) so
    /// physical iOS agent configs (`physical-ios-<session>.json`) include `baseUrl`.
    pub fn set_local_host_base_url(&self, base_url: impl Into<String>) {
        let normalized = base_url.into().trim().trim_end_matches('/').to_owned();
        let value = (!normalized.is_empty()).then_some(normalized);
        *self
            .local_host_base_url
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = value;
    }

    /// Resolve the local GOAT host HTTP origin (`http://127.0.0.1:<port>`), preferring
    /// an explicitly configured URL and falling back to `<data_dir>/host.json`'s `port`.
    pub fn local_host_base_url(&self) -> Option<String> {
        if let Some(url) = self
            .local_host_base_url
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            return Some(url);
        }
        read_local_host_base_url_from_host_json(&self.data_dir)
    }

    pub fn diagnostics(&self) -> DeviceHostDiagnostics {
        self.host.diagnostics()
    }

    pub fn attach_phone_bridge(&self, bridge: Arc<dyn PhoneEngineBridge>) {
        *self.phone_bridge.write().unwrap_or_else(|p| p.into_inner()) = Some(bridge);
    }

    fn phone_bridge(&self) -> Option<Arc<dyn PhoneEngineBridge>> {
        self.phone_bridge
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn with_phone_bridge_overlay(&self, state: &mut DeviceServiceState) {
        let Some(bridge) = self.phone_bridge() else {
            return;
        };
        let emergency = bridge.is_emergency_stopped();
        for dev in &mut state.devices {
            if emergency || bridge.is_device_stopped(&dev.id) {
                dev.paused = Some(true);
            }
        }
    }

    fn emit_state(&self, state: &DeviceServiceState) -> DeviceServiceState {
        let mut out = state.clone();
        self.with_phone_bridge_overlay(&mut out);
        let _ = self.events_tx.send(out.clone());
        out
    }

    /// A person's tap or typing on a device from a live preview: forwarded to the phone engine so
    /// agent mutations on that device yield. Returns true when it opened a new yield episode.
    pub fn note_human_device_input(&self, device_id: &str, typing: bool) -> bool {
        let sink = self
            .human_input_sink
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        sink.is_some_and(|sink| sink(device_id, typing))
    }

    /// Connects live-preview person input to the phone engine (see [HumanInputSink]).
    pub fn attach_human_input_sink(&self, sink: HumanInputSink) {
        *self
            .human_input_sink
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(sink);
    }

    /// Broadcast an updated state snapshot (with any attached phone-engine overlay applied)
    /// to `/api/device/state` consumers and SSE subscribers.
    pub fn notify_state_changed(&self) {
        self.publish(false, |cur, _| cur.clone());
    }

    /// Forward a single-device resume to the attached phone engine bridge, if any.
    pub async fn resume_phone_device(&self, device_id: &str) {
        if let Some(bridge) = self.phone_bridge() {
            bridge.resume_device(device_id).await;
        }
    }

    /// Resume all paused devices (physical iOS, physical Android, simulators, emulators),
    /// clear attached phone-engine stops, and publish updated state.
    pub async fn resume_all_devices(&self) {
        let (phys, ios_udids) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let phys = guard.physical_ios.clone();
            let mut ios_udids = Vec::new();
            let mut seen_ios = std::collections::HashSet::new();
            for d in guard
                .physical_ios_devices
                .iter()
                .chain(guard.state.devices.iter().filter(|d| {
                    d.host_id == LOCAL_DEVICE_HOST_ID
                        && d.platform == DevicePlatform::Ios
                        && d.physical
                }))
            {
                if seen_ios.insert(d.id.to_ascii_uppercase()) {
                    ios_udids.push(d.id.clone());
                }
            }
            guard.paused_devices.clear();
            guard.physical_ios_wait_auth.clear();
            for d in &mut guard.physical_ios_devices {
                d.paused = Some(false);
                d.wait_auth = None;
            }
            for d in &mut guard.state.devices {
                if d.platform == DevicePlatform::Ios && d.physical {
                    d.paused = Some(false);
                } else {
                    d.paused = None;
                }
                d.wait_auth = None;
            }
            (phys, ios_udids)
        };
        if let Some(phys) = phys {
            for udid in &ios_udids {
                let _ = phys.resume(udid).await;
            }
        }
        if let Some(bridge) = self.phone_bridge() {
            bridge.resume_all().await;
        }
        self.publish(false, |cur, _| cur.clone());
    }

    pub async fn state(&self) -> DeviceServiceState {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .clone();
        self.with_phone_bridge_overlay(&mut state);
        state
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DeviceServiceState> {
        self.events_tx.subscribe()
    }

    pub async fn agent_access_allowed(&self) -> bool {
        self.agent_access_allowed_for(None).await
    }

    /// Live per-project check matching v1 `resolveProjectSettings(settings, projectId)`.
    pub async fn agent_access_allowed_for(&self, project_id: Option<&str>) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.config.enable_device_support && config_allows_project(&guard.config, project_id)
    }

    pub async fn hub_origin(&self) -> Option<String> {
        self.host.hub_origin().await
    }

    pub async fn sessions_for_thread(&self, thread_id: &str) -> Vec<DeviceSession> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .sessions
            .iter()
            .filter(|s| s.thread_id == thread_id)
            .cloned()
            .collect()
    }

    pub(crate) fn has_active_or_pending_session_for(&self, device_id: &str) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner
            .state
            .sessions
            .iter()
            .any(|s| s.device_id == device_id)
            || self.agent_releaser.has_pending_for(device_id)
    }

    fn is_booted_by_goat(&self, device: &DeviceSummary) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .booted_by
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|rec| {
                rec.host_id == device.host_id
                    && (rec.device_id == device.id
                        || (!device.name.is_empty() && rec.device_name == device.name))
            })
    }

    fn publish<F>(&self, devices_updated: bool, update: F) -> DeviceServiceState
    where
        F: FnOnce(&DeviceServiceState, &mut HashMap<String, String>) -> DeviceServiceState,
    {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let prev = guard.state.clone();
        let mut next = update(&prev, &mut guard.discovery_details);
        overlay_paused_devices(&mut next, &guard.paused_devices);
        // A physical Android transport that leaves discovery ends every grant in flight for it: a
        // grant waiting on adb must not land on the phone once it reconnects.
        if devices_updated
            && prev.devices.iter().any(|d| {
                d.platform == DevicePlatform::Android
                    && d.physical
                    && !next.devices.iter().any(|n| {
                        n.host_id == d.host_id
                            && n.id == d.id
                            && n.platform == DevicePlatform::Android
                            && n.physical
                    })
            })
        {
            guard.android_control_generation = guard.android_control_generation.wrapping_add(1);
        }
        if devices_updated && !guard.android_control_grants.is_empty() {
            let mut dropped = Vec::new();
            guard.android_control_grants.retain(|(h, serial), _| {
                let keep = next.devices.iter().any(|d| {
                    d.host_id == *h
                        && d.id == *serial
                        && d.platform == DevicePlatform::Android
                        && d.physical
                });
                if !keep {
                    dropped.push(serial.clone());
                }
                keep
            });
            guard.pending_android_revokes.extend(dropped);
        }
        overlay_android_control(&mut next, &guard.android_control_grants);
        next.revision = prev.revision + 1;
        let next = with_boot_records(&prev, next, devices_updated);
        self.agent_releaser.track(&prev.sessions, &next.sessions);
        if devices_updated && !guard.android_avd_aliases.is_empty() {
            guard.android_avd_aliases.retain(|(h, _), serial| {
                next.devices
                    .iter()
                    .any(|d| d.host_id == *h && d.id == *serial && d.booted)
                    || next
                        .sessions
                        .iter()
                        .any(|s| s.host_id == *h && s.device_id == *serial)
            });
        }
        guard.state = next;
        self.emit_state(&guard.state)
    }

    fn clear_physical_ios_host_status(&self) {
        let present = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .state
            .host_statuses
            .contains_key(PHYSICAL_IOS_DEVICE_HOST_ID);
        if !present {
            return;
        }
        self.publish(false, |state, details| {
            let mut next = state.clone();
            details.remove(PHYSICAL_IOS_DEVICE_HOST_ID);
            next.host_statuses.remove(PHYSICAL_IOS_DEVICE_HOST_ID);
            next
        });
    }

    fn set_host_status(&self, host_id: &str, entry: DeviceHostStatusEntry) -> DeviceServiceState {
        self.publish(false, |state, details| {
            with_host_status(state.clone(), host_id, entry, details)
        })
    }

    fn set_booting_device(&self, host_id: &str, device_id: &str, entry: Option<BootingDevice>) {
        self.publish(false, |cur, _| {
            let mut next = cur.clone();
            let mut list: Vec<BootingDevice> = cur
                .booting_devices
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .filter(|e| e.device.host_id != host_id || e.device.id != device_id)
                .cloned()
                .collect();
            if let Some(item) = entry {
                list.push(item);
            }
            next.booting_devices = Some(list);
            next
        });
    }

    pub fn resolve_device_alias(&self, host_id: &str, device_id: &str) -> String {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        resolve_device_alias_locked(&guard, host_id, device_id)
    }

    fn record_android_avd_alias(&self, host_id: &str, alias: &str, serial: &str) {
        if alias.is_empty() || alias == serial {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let name_count = guard
            .state
            .devices
            .iter()
            .filter(|d| {
                d.host_id == host_id
                    && d.platform == DevicePlatform::Android
                    && !d.physical
                    && d.booted
                    && d.name == alias
            })
            .count();
        let key = (host_id.to_owned(), alias.to_owned());
        if name_count > 1 {
            guard.android_avd_aliases.remove(&key);
            return;
        }
        guard.android_avd_aliases.insert(key, serial.to_owned());
    }

    fn clear_android_avd_aliases_for_serial(&self, host_id: &str, serial: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .android_avd_aliases
            .retain(|(h, _), mapped| !(h == host_id && mapped == serial));
    }

    fn mark_device_stopped(&self, host: &str, device_id: &str) {
        self.clear_android_avd_aliases_for_serial(host, device_id);
        self.publish(true, |cur, _| {
            let mut next = cur.clone();
            for dev in &mut next.devices {
                if dev.host_id == host && dev.id == device_id {
                    dev.booted = false;
                }
            }
            next.sessions
                .retain(|s| !(s.host_id == host && s.device_id == device_id));
            next
        });
    }

    fn ensure_local_host_id(host_id: Option<&str>) -> Result<&'static str, DeviceError> {
        match host_id {
            None | Some(LOCAL_DEVICE_HOST_ID) => Ok(LOCAL_DEVICE_HOST_ID),
            Some(other) => Err(DeviceError::host_unavailable(other, "Unknown host.")),
        }
    }

    fn is_enabled(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .enable_device_support
    }

    pub(crate) fn is_enabled_and_active(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.config.enable_device_support && !guard.shutting_down
    }

    pub fn block_sensitive_apps(&self) -> bool {
        self.block_sensitive_apps
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn set_block_sensitive_apps(&self, enabled: bool) {
        self.block_sensitive_apps
            .store(enabled, std::sync::atomic::Ordering::Release);
        let phys = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .physical_ios
            .clone();
        if let Some(phys) = phys {
            phys.set_block_sensitive_apps(enabled);
        }
    }

    pub(crate) fn resolve_physical_ios(
        &self,
    ) -> Result<Arc<crate::physical_ios::PhysicalIosService>, crate::physical_ios::PhysicalIosError>
    {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down || !guard.config.enable_device_support {
            return Err(crate::physical_ios::PhysicalIosError::SidecarUnavailable(
                "Device support is off".into(),
            ));
        }
        if let Some(svc) = &guard.physical_ios {
            return Ok(svc.clone());
        }
        let svc = (self.physical_ios_factory)()?;
        svc.set_block_sensitive_apps(self.block_sensitive_apps());
        // USB iPhones and iPads not revoked by a person get agent control on discovery (owner 2026-12-09).
        let inner = Arc::downgrade(&self.inner);
        svc.set_usb_control_default(Arc::new(move |udid: &str| {
            inner.upgrade().is_some_and(|inner| {
                let guard = inner.lock().unwrap_or_else(|p| p.into_inner());
                usb_control_allowed(&guard.config, &ios_control_key(udid))
            })
        }));
        guard.physical_ios = Some(svc.clone());
        Ok(svc)
    }

    fn map_physical_ios_error(
        op: &'static str,
        host: &str,
        device_id: &str,
        err: crate::physical_ios::PhysicalIosError,
    ) -> DeviceError {
        use crate::physical_ios::PhysicalIosError;
        let message = match physical_ios_recovery_hint(err.code()) {
            Some(hint) => format!("{} {hint}", err.public_message()),
            None => err.public_message().to_owned(),
        };
        match err {
            PhysicalIosError::NotFound => DeviceError::not_found(host, device_id),
            PhysicalIosError::DevicePaused
            | PhysicalIosError::ControlDisabled
            | PhysicalIosError::BlockedBundle
            | PhysicalIosError::Forbidden
            | PhysicalIosError::OperatorOnly
            | PhysicalIosError::Unauthorized => DeviceError::permission_denied(err.code(), message),
            PhysicalIosError::SidecarUnavailable(_) => {
                DeviceError::host_unavailable(host, err.public_message())
            }
            // Timeout, device_busy and lock_state_unknown: retry shortly.
            e if e.retryable() => DeviceError::operation_failed(op, e.code(), message, true),
            _ => DeviceError::operation_failed(op, err.code(), message, false),
        }
    }

    async fn lookup_physical_ios_device(
        &self,
        op: &'static str,
        host: &str,
        device_id: &str,
    ) -> Result<Option<(Arc<crate::physical_ios::PhysicalIosService>, DeviceSummary)>, DeviceError>
    {
        if !self.is_enabled_and_active() {
            return Ok(None);
        }
        let (cached, has_phys) = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let dev = guard
                .physical_ios_devices
                .iter()
                .find(|d| d.host_id == host && d.id.eq_ignore_ascii_case(device_id))
                .cloned();
            (dev, guard.physical_ios.is_some())
        };
        if let Some(dev) = cached {
            let phys = self
                .resolve_physical_ios()
                .map_err(|e| Self::map_physical_ios_error(op, host, device_id, e))?;
            return Ok(Some((phys, dev)));
        }
        if !has_phys && !self.should_poll_physical_ios_on_list().await {
            return Ok(None);
        }
        let Ok(phys) = self.resolve_physical_ios() else {
            return Ok(None);
        };
        if let Ok(devices) = phys.list_devices().await {
            self.record_physical_ios_devices(&phys, &devices);
            let matched = {
                let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                guard
                    .physical_ios_devices
                    .iter()
                    .find(|d| d.host_id == host && d.id.eq_ignore_ascii_case(device_id))
                    .cloned()
            };
            if let Some(dev) = matched {
                return Ok(Some((phys, dev)));
            }
        }
        Ok(None)
    }

    pub fn issue_physical_ios_agent_token(
        &self,
        project_id: Option<&str>,
    ) -> Result<String, DeviceError> {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down
            || !guard.config.enable_device_support
            || !config_allows_project(&guard.config, project_id)
        {
            return Err(DeviceError::permission_denied(
                "device_access_disabled",
                "Agent device access is turned off.",
            ));
        }
        if let Some((token, _)) = guard
            .physical_ios_agent_tokens
            .iter()
            .find(|(_, pid)| pid.as_deref() == project_id)
        {
            return Ok(token.clone());
        }
        loop {
            let token = format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            if token != self.ui_token && !guard.physical_ios_agent_tokens.contains_key(&token) {
                guard
                    .physical_ios_agent_tokens
                    .insert(token.clone(), project_id.map(str::to_owned));
                return Ok(token);
            }
        }
    }

    pub(crate) fn verify_physical_ios_agent_token(&self, presented: &str) -> Option<String> {
        if presented.is_empty()
            || crate::http_guard::constant_time_token_eq(presented, &self.ui_token)
        {
            return None;
        }
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down || !guard.config.enable_device_support {
            return None;
        }
        let mut result = None;
        for (token, pid) in &guard.physical_ios_agent_tokens {
            if crate::http_guard::constant_time_token_eq(presented, token)
                && config_allows_project(&guard.config, pid.as_deref())
            {
                result = Some(
                    pid.as_ref()
                        .map_or_else(|| "agent:default".to_owned(), |p| format!("agent:{p}")),
                );
            }
        }
        result
    }

    pub(crate) fn record_physical_ios_devices(
        &self,
        phys: &Arc<crate::physical_ios::PhysicalIosService>,
        devices: &[crate::physical_ios::PhysicalDeviceInfo],
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down
            || !guard.config.enable_device_support
            || !guard
                .physical_ios
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, phys))
        {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        guard.physical_ios_devices = devices
            .iter()
            .filter(|d| seen.insert(d.udid.clone()))
            .map(|d| DeviceSummary {
                host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
                id: d.udid.clone(),
                platform: DevicePlatform::Ios,
                name: d.name.clone(),
                version: d.ios_version.clone(),
                booted: true,
                physical: true,
                transport: Some(
                    match d.transport {
                        crate::physical_ios::TransportKind::Usb => "usb",
                        crate::physical_ios::TransportKind::Wifi => "wifi",
                    }
                    .to_owned(),
                ),
                paused: Some(d.paused),
                allow_control: Some(d.allow_control),
                locked: d.locked,
                wait_auth: guard
                    .physical_ios_wait_auth
                    .get(&d.udid.to_ascii_uppercase())
                    .cloned(),
            })
            .collect();
        let prev = guard.state.clone();
        let mut next = prev.clone();
        next.devices.retain(|d| {
            !(d.host_id == LOCAL_DEVICE_HOST_ID && d.platform == DevicePlatform::Ios && d.physical)
        });
        next.devices.extend(guard.physical_ios_devices.clone());
        let mut keys = std::collections::HashSet::new();
        next.devices
            .retain(|d| keys.insert((d.host_id.clone(), d.id.clone())));
        next.revision += 1;
        let next = with_boot_records(&prev, next, true);
        self.agent_releaser.track(&prev.sessions, &next.sessions);
        guard.state = next;
        let _ = self.emit_state(&guard.state);
    }

    /// Synchronize physical iOS `paused` / `allowControl` policy changes into `DeviceServiceState`
    /// and broadcast an SSE update so Web panels never display stale policy state.
    pub(crate) fn update_physical_ios_policy(
        &self,
        udid: &str,
        paused: Option<bool>,
        allow_control: Option<bool>,
    ) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down || !guard.config.enable_device_support {
            return;
        }
        let key = udid.to_ascii_uppercase();
        let mut changed = false;
        if paused == Some(false) && guard.physical_ios_wait_auth.remove(&key).is_some() {
            changed = true;
        }
        for d in &mut guard.physical_ios_devices {
            if d.id.eq_ignore_ascii_case(udid) {
                if let Some(p) = paused {
                    if d.paused != Some(p) {
                        d.paused = Some(p);
                        changed = true;
                    }
                    if !p && d.wait_auth.take().is_some() {
                        changed = true;
                    }
                }
                if let Some(ac) = allow_control
                    && d.allow_control != Some(ac)
                {
                    d.allow_control = Some(ac);
                    changed = true;
                }
            }
        }
        for d in &mut guard.state.devices {
            if d.host_id == LOCAL_DEVICE_HOST_ID
                && d.platform == DevicePlatform::Ios
                && d.physical
                && d.id.eq_ignore_ascii_case(udid)
            {
                if let Some(p) = paused {
                    if d.paused != Some(p) {
                        d.paused = Some(p);
                        changed = true;
                    }
                    if !p && d.wait_auth.take().is_some() {
                        changed = true;
                    }
                }
                if let Some(ac) = allow_control
                    && d.allow_control != Some(ac)
                {
                    d.allow_control = Some(ac);
                    changed = true;
                }
            }
        }
        if changed {
            guard.state.revision += 1;
            let _ = self.emit_state(&guard.state);
        }
    }

    /// Track active on-device authentication wait state for a physical iOS UDID and broadcast SSE.
    pub(crate) fn set_physical_ios_wait_auth(&self, udid: &str, wait_auth: Option<DeviceWaitAuth>) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down || !guard.config.enable_device_support {
            return;
        }
        let key = udid.to_ascii_uppercase();
        let mut changed = match &wait_auth {
            Some(wa) => {
                guard
                    .physical_ios_wait_auth
                    .insert(key, wa.clone())
                    .as_ref()
                    != Some(wa)
            }
            None => guard.physical_ios_wait_auth.remove(&key).is_some(),
        };
        for d in &mut guard.physical_ios_devices {
            if d.id.eq_ignore_ascii_case(udid) && d.wait_auth != wait_auth {
                d.wait_auth = wait_auth.clone();
                changed = true;
            }
        }
        for d in &mut guard.state.devices {
            if d.host_id == LOCAL_DEVICE_HOST_ID
                && d.platform == DevicePlatform::Ios
                && d.physical
                && d.id.eq_ignore_ascii_case(udid)
                && d.wait_auth != wait_auth
            {
                d.wait_auth = wait_auth.clone();
                changed = true;
            }
        }
        if changed {
            guard.state.revision += 1;
            let _ = self.emit_state(&guard.state);
        }
    }

    /// Publish a physical iOS device's authoritative pause/control policy to
    /// `/api/device/state` and SSE right after an operator flips it (GAP-2), including after a
    /// partial failure where the policy already changed.
    pub(crate) fn sync_physical_ios_policy(
        &self,
        phys: &Arc<crate::physical_ios::PhysicalIosService>,
        id: &str,
    ) {
        let policy = phys.device_policy(id);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.shutting_down
            || !guard
                .physical_ios
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, phys))
        {
            return;
        }
        let mut changed = false;
        let mut apply = |d: &mut DeviceSummary| {
            if d.paused != Some(policy.paused) || d.allow_control != Some(policy.allow_control) {
                d.paused = Some(policy.paused);
                d.allow_control = Some(policy.allow_control);
                changed = true;
            }
        };
        guard
            .physical_ios_devices
            .iter_mut()
            .filter(|d| d.id.eq_ignore_ascii_case(id))
            .for_each(&mut apply);
        guard
            .state
            .devices
            .iter_mut()
            .filter(|d| {
                d.host_id == LOCAL_DEVICE_HOST_ID
                    && d.platform == DevicePlatform::Ios
                    && d.physical
                    && d.id.eq_ignore_ascii_case(id)
            })
            .for_each(&mut apply);
        if !changed {
            return;
        }
        guard.state.revision += 1;
        let _ = self.emit_state(&guard.state);
    }

    /// Operator-only pause of any device session (physical iOS, physical Android, iOS Simulator,
    /// or Android Emulator) without closing its session card or killing the owning thread.
    pub async fn pause_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceServiceState, DeviceError> {
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID).to_owned();
        let physical_ios_target = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let resolved_id = resolve_device_alias_locked(&guard, &host, device_id);
            let device_id = resolved_id.as_str();
            let key = (host.clone(), device_id.to_owned());
            let matched_ios = if host == LOCAL_DEVICE_HOST_ID {
                guard
                    .physical_ios_devices
                    .iter()
                    .chain(guard.state.devices.iter())
                    .find(|d| {
                        d.host_id == LOCAL_DEVICE_HOST_ID
                            && d.platform == DevicePlatform::Ios
                            && d.physical
                            && d.id.eq_ignore_ascii_case(device_id)
                    })
                    .map(|d| d.id.clone())
            } else {
                None
            };
            if let Some(udid) = matched_ios {
                Some((udid, guard.physical_ios.clone()))
            } else {
                let known = guard
                    .state
                    .devices
                    .iter()
                    .any(|d| d.host_id == host && d.id == device_id)
                    || guard
                        .state
                        .sessions
                        .iter()
                        .any(|s| s.host_id == host && s.device_id == device_id);
                if !known {
                    return Err(DeviceError::not_found(&host, device_id));
                }
                guard.paused_devices.insert(key);
                for d in &mut guard.state.devices {
                    if d.host_id == host && d.id == device_id {
                        d.paused = Some(true);
                        d.wait_auth = None;
                    }
                }
                guard.state.revision += 1;
                return Ok(self.emit_state(&guard.state));
            }
        };
        let (canonical_ios_udid, phys) = physical_ios_target.expect("physical iOS branch");
        if let Some(phys) = phys {
            let res = phys.pause(&canonical_ios_udid).await;
            if res.is_ok() {
                self.update_physical_ios_policy(&canonical_ios_udid, Some(true), None);
            }
            self.sync_physical_ios_policy(&phys, &canonical_ios_udid);
            res.map_err(|err| {
                DeviceError::operation_failed(
                    "pause device",
                    "command_failed",
                    err.to_string(),
                    true,
                )
            })?;
            return Ok(self.state().await);
        }
        self.update_physical_ios_policy(&canonical_ios_udid, Some(true), None);
        Ok(self.state().await)
    }

    /// Operator-only resume of any paused device session (physical iOS, physical Android,
    /// iOS Simulator, or Android Emulator).
    pub async fn resume_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceServiceState, DeviceError> {
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID).to_owned();
        let target = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let resolved_id = resolve_device_alias_locked(&guard, &host, device_id);
            let resolved_str = resolved_id.as_str();
            let key = (host.clone(), resolved_id.clone());
            let matched_ios = if host == LOCAL_DEVICE_HOST_ID {
                guard
                    .physical_ios_devices
                    .iter()
                    .chain(guard.state.devices.iter())
                    .find(|d| {
                        d.host_id == LOCAL_DEVICE_HOST_ID
                            && d.platform == DevicePlatform::Ios
                            && d.physical
                            && d.id.eq_ignore_ascii_case(resolved_str)
                    })
                    .map(|d| d.id.clone())
            } else {
                None
            };
            if let Some(udid) = matched_ios {
                Ok((udid, guard.physical_ios.clone()))
            } else {
                let removed = guard.paused_devices.remove(&key);
                let known = guard
                    .state
                    .devices
                    .iter()
                    .any(|d| d.host_id == host && d.id == resolved_str)
                    || guard
                        .state
                        .sessions
                        .iter()
                        .any(|s| s.host_id == host && s.device_id == resolved_str);
                if !removed && !known {
                    return Err(DeviceError::not_found(&host, resolved_str));
                }
                Err(resolved_id)
            }
        };
        match target {
            Err(resolved_id) => {
                self.resume_phone_device(&resolved_id).await;
                let next = self.publish(false, |cur, _| {
                    let mut next = cur.clone();
                    for d in &mut next.devices {
                        if d.host_id == host && d.id == resolved_id {
                            d.paused = None;
                        }
                    }
                    next
                });
                Ok(next)
            }
            Ok((canonical_ios_udid, phys)) => {
                if let Some(phys) = phys {
                    let res = phys.resume(&canonical_ios_udid).await;
                    if res.is_ok() {
                        self.resume_phone_device(&canonical_ios_udid).await;
                        let rev_before = self
                            .inner
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .state
                            .revision;
                        self.update_physical_ios_policy(&canonical_ios_udid, Some(false), None);
                        self.sync_physical_ios_policy(&phys, &canonical_ios_udid);
                        let rev_after = self
                            .inner
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .state
                            .revision;
                        if rev_after == rev_before && self.phone_bridge().is_some() {
                            self.notify_state_changed();
                        }
                    } else {
                        self.sync_physical_ios_policy(&phys, &canonical_ios_udid);
                    }
                    res.map_err(|err| {
                        DeviceError::operation_failed(
                            "resume device",
                            "command_failed",
                            err.to_string(),
                            true,
                        )
                    })?;
                    return Ok(self.state().await);
                }
                self.resume_phone_device(&canonical_ios_udid).await;
                let rev_before = self
                    .inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .state
                    .revision;
                self.update_physical_ios_policy(&canonical_ios_udid, Some(false), None);
                let rev_after = self
                    .inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .state
                    .revision;
                if rev_after == rev_before {
                    self.publish(false, |cur, _| {
                        let mut next = cur.clone();
                        for d in &mut next.devices {
                            if d.host_id == LOCAL_DEVICE_HOST_ID
                                && d.platform == DevicePlatform::Ios
                                && d.physical
                                && d.id.eq_ignore_ascii_case(&canonical_ios_udid)
                            {
                                d.paused = Some(false);
                                d.wait_auth = None;
                            }
                        }
                        next
                    });
                }
                Ok(self.state().await)
            }
        }
    }

    /// Operator-only resume of a physical Android device halted by emergency stop.
    pub async fn resume_physical_android(
        &self,
        host_id: Option<&str>,
        serial: &str,
    ) -> Result<DeviceServiceState, DeviceError> {
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID).to_owned();
        let key = (host.clone(), serial.to_owned());
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let known = guard.state.devices.iter().any(|d| {
                d.host_id == host
                    && d.id == serial
                    && d.platform == DevicePlatform::Android
                    && d.physical
            });
            if !guard.paused_devices.remove(&key) && !known {
                return Err(DeviceError::not_found(&host, serial));
            }
        }
        self.resume_phone_device(serial).await;
        let next = self.publish(false, |cur, _| {
            let mut next = cur.clone();
            for d in &mut next.devices {
                if d.host_id == host && d.id == serial && d.platform == DevicePlatform::Android {
                    d.paused = None;
                }
            }
            next
        });
        Ok(next)
    }

    /// Operator-only grant (`allow_control = true`) or revoke of agent control for a physical
    /// Android phone (`POST /api/device/android/control-mode`). Agents never reach this: the
    /// route takes only the UI bearer, and the phone engine's `claimControl` only reads the result
    /// through the published device state.
    ///
    /// Rejects unknown serials and emulators. A grant records `hardware_serial` (adb's `ro.serialno`
    /// for this transport, when the caller could read it). A revoke runs
    /// [`revoke_android_grants_locked`] and tells the phone engine to end any control lease before
    /// returning.
    pub async fn set_physical_android_control(
        &self,
        host_id: Option<&str>,
        serial: &str,
        allow_control: bool,
        hardware_serial: Option<String>,
        observed_generation: u64,
    ) -> Result<DeviceServiceState, DeviceError> {
        let host = Self::ensure_local_host_id(host_id)?;
        let check = |guard: &DeviceServiceInner| -> Result<(), DeviceError> {
            if guard.shutting_down || !guard.config.enable_device_support {
                return Err(DeviceError::permission_denied(
                    "device_support_disabled",
                    "Device support is off. Turn it on before changing device control.",
                ));
            }
            let Some(device) = guard.state.devices.iter().find(|d| {
                d.host_id == host && d.id == serial && d.platform == DevicePlatform::Android
            }) else {
                return Err(DeviceError::not_found(host, serial));
            };
            if !device.physical {
                return Err(DeviceError::invalid_input(
                    "Control mode applies only to physical Android devices.",
                ));
            }
            Ok(())
        };
        let changed = || {
            DeviceError::operation_failed(
                "control mode",
                "control_changed",
                "Device control was revoked while this request was in flight. Try again.",
                true,
            )
        };
        let hardware_serial = hardware_serial.filter(|s| !s.is_empty());
        if allow_control {
            // A person's Enable clears a saved revoke of this phone. It is saved before memory changes, so
            // memory never grants more than disk would, and a failed save leaves nothing behind.
            let mut keys = android_control_keys(serial);
            keys.push(android_unidentified_key(serial));
            keys.extend(hardware_serial.as_deref().map(android_hardware_key));
            let _save = self.config_save_lock.lock().await;
            let mut cfg = {
                let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                check(&guard)?;
                if guard.android_control_generation != observed_generation {
                    return Err(changed());
                }
                guard.config.clone()
            };
            let saved_revokes = cfg.physical_control_revoked.len();
            for key in &keys {
                cfg.physical_control_revoked.remove(key);
            }
            if cfg.physical_control_revoked.len() != saved_revokes {
                save_persisted_config(&self.data_dir, &cfg).await?;
            }
            {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                check(&guard)?;
                // A revoke that landed while the file was written keeps its key in memory and saves it
                // again once this save lock is released.
                if guard.android_control_generation != observed_generation {
                    return Err(changed());
                }
                for key in &keys {
                    guard.config.physical_control_revoked.remove(key);
                }
                guard
                    .android_control_grants
                    .insert((host.to_owned(), serial.to_owned()), hardware_serial);
            }
            drop(_save);
            return Ok(self.publish(false, |cur, _| cur.clone()));
        }
        let revoked = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            check(&guard)?;
            // The revoked phone's own identity: its grant's hardware serial, else the route's; never another
            // grant's (a revoke without identity also drops unrelated grants, fail closed).
            let identity = guard
                .android_control_grants
                .get(&(host.to_owned(), serial.to_owned()))
                .cloned()
                .flatten()
                .or(hardware_serial);
            let mut revoked = revoke_android_grants_locked(&mut guard, host, serial);
            if !revoked.iter().any(|s| s == serial) {
                revoked.push(serial.to_owned());
            }
            // Recorded under the same lock as the grant removal, so no discovery pass can grant it again;
            // saved below, after the phone engine's control has ended. Without an identity yet a persisted
            // fence holds every automatic grant until it is read (or a person enables this phone).
            // Only this phone's own keys are saved: other grants dropped with it (fail closed) are not a
            // person's revoke of those phones, and the fence below holds them until this identity is known.
            guard
                .config
                .physical_control_revoked
                .extend(android_control_keys(serial));
            guard
                .config
                .physical_control_revoked
                .insert(match &identity {
                    Some(hw) => android_hardware_key(hw),
                    None => android_unidentified_key(serial),
                });
            revoked
        };
        let next = self.publish(false, |cur, _| cur.clone());
        self.revoke_phone_control(&revoked).await;
        self.resolve_android_identity_fences().await;
        self.save_config_now().await?;
        Ok(next)
    }

    /// Revokes control for a physical Android transport that is leaving adb (`adb disconnect`),
    /// whether or not its row is still listed, with the same fail-closed alias rule as an operator
    /// revoke. Returns the serials whose grant was dropped.
    pub async fn revoke_physical_android_control(
        &self,
        host_id: Option<&str>,
        serial: &str,
    ) -> Vec<String> {
        let Ok(host) = Self::ensure_local_host_id(host_id) else {
            return Vec::new();
        };
        let revoked = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            revoke_android_grants_locked(&mut guard, host, serial)
        };
        if !revoked.is_empty() {
            self.publish(false, |cur, _| cur.clone());
        }
        let mut notify = revoked.clone();
        if !notify.iter().any(|s| s == serial) {
            notify.push(serial.to_owned());
        }
        self.revoke_phone_control(&notify).await;
        revoked
    }

    /// The current Android control revocation generation; pass it back to
    /// [`Self::set_physical_android_control`] so a grant prepared before a revoke is refused.
    pub fn android_control_generation(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_control_generation
    }

    /// Whether any physical Android phone on `host_id` holds an operator control grant.
    pub fn has_physical_android_control_grants(&self, host_id: Option<&str>) -> bool {
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID);
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_control_grants
            .keys()
            .any(|(h, _)| h == host)
    }

    /// Saves the in-memory device config as it is now. Every save path takes [Self::config_save_lock], so
    /// the last write always carries the latest person's choices.
    async fn save_config_now(&self) -> Result<(), DeviceError> {
        let _save = self.config_save_lock.lock().await;
        let cfg = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .clone();
        save_persisted_config(&self.data_dir, &cfg).await
    }

    /// Settles physical Android control after a discovery pass (plan 2026-12-09 S12): ends the phone
    /// engine's control of phones whose grant discovery dropped (unplugged, or moved from USB to Wi-Fi);
    /// re-reads the hardware serial of granted phones and, when another phone answers behind the same adb
    /// serial, revokes the grant and keeps that phone read-only until a person enables it; records the hardware
    /// serial of grants made without one; resolves revokes whose phone identity was not known yet; and grants
    /// agent control to phones on USB that a person has not revoked (by adb serial or hardware serial), only
    /// once that hardware serial was read (unreadable: no grant) and while no revoke waits for its identity.
    /// One settle runs at a time; a revoke in flight (the generation moved) stops new grants until the next pass.
    async fn settle_android_grants(&self) {
        let _settle = self.android_settle_lock.lock().await;
        // Delivered before they leave the queue, so a cancelled settle never loses one.
        let dropped = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending_android_revokes
            .clone();
        self.revoke_phone_control(&dropped).await;
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .pending_android_revokes
                .retain(|s| !dropped.contains(s));
        }
        self.resolve_android_identity_fences().await;
        let (known, unknown, candidates, generation) = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let mut known = Vec::new();
            let mut unknown = Vec::new();
            for (key, hw) in &guard.android_control_grants {
                match hw {
                    Some(hw) => known.push((key.clone(), hw.clone())),
                    None => unknown.push(key.clone()),
                }
            }
            let candidates: Vec<(String, String)> = guard
                .state
                .devices
                .iter()
                .filter(|d| {
                    is_usb_android_phone(d)
                        && !guard
                            .android_control_grants
                            .contains_key(&(d.host_id.clone(), d.id.clone()))
                        && usb_control_allowed(&guard.config, &android_control_key(&d.id))
                })
                .map(|d| (d.host_id.clone(), d.id.clone()))
                .collect();
            (known, unknown, candidates, guard.android_control_generation)
        };

        let mut ended = Vec::new();
        for ((host, serial), hw) in known {
            let Some(now) = self.android_hardware_serial(&serial).await else {
                continue;
            };
            if now == hw {
                continue;
            }
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard
                .android_control_grants
                .get(&(host.clone(), serial.clone()))
                .is_some_and(|slot| slot.as_deref() == Some(hw.as_str()))
            {
                guard.android_control_grants.remove(&(host, serial.clone()));
                guard.android_control_generation = guard.android_control_generation.wrapping_add(1);
                guard
                    .config
                    .physical_control_revoked
                    .insert(android_hardware_key(&now));
                ended.push(serial);
            }
        }
        for (host, serial) in unknown {
            let Some(hw) = self.android_hardware_serial(&serial).await else {
                continue;
            };
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard.android_control_generation != generation {
                break;
            }
            if let Some(slot) = guard.android_control_grants.get_mut(&(host, serial))
                && slot.is_none()
            {
                *slot = Some(hw);
            }
        }
        let mut granted = false;
        for (host, serial) in candidates {
            let Some(hw) = self.android_hardware_serial(&serial).await else {
                continue;
            };
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard.android_control_generation != generation
                || android_identity_fenced(&guard.config)
            {
                break;
            }
            let still_listed = guard
                .state
                .devices
                .iter()
                .any(|d| d.host_id == host && d.id == serial && is_usb_android_phone(d));
            if still_listed
                && usb_control_allowed(&guard.config, &android_control_key(&serial))
                && !guard
                    .config
                    .physical_control_revoked
                    .contains(&android_hardware_key(&hw))
            {
                guard
                    .android_control_grants
                    .entry((host, serial))
                    .or_insert(Some(hw));
                granted = true;
            }
        }
        if granted || !ended.is_empty() {
            self.publish(false, |cur, _| cur.clone());
        }
        self.revoke_phone_control(&ended).await;
        if !ended.is_empty()
            && let Err(err) = self.save_config_now().await
        {
            // Memory keeps the phone read-only; the next change saves it again.
            tracing::warn!(error = %err.message, "could not save a changed Android phone identity");
        }
    }

    /// Replaces each revoke fence (a person's revoke whose phone identity was unknown) with the phone's
    /// hardware serial once adb can read it on that serial, and saves. Fences of phones not reachable stay,
    /// and hold automatic Android grants, until then or until a person enables that phone.
    async fn resolve_android_identity_fences(&self) {
        let fenced: Vec<String> = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .physical_control_revoked
            .iter()
            .filter_map(|k| {
                k.strip_prefix(ANDROID_UNIDENTIFIED_PREFIX)
                    .map(str::to_owned)
            })
            .collect();
        let mut resolved = false;
        for serial in fenced {
            let Some(hw) = self.android_hardware_serial(&serial).await else {
                continue;
            };
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let revoked = &mut guard.config.physical_control_revoked;
            if revoked.remove(&android_unidentified_key(&serial)) {
                revoked.insert(android_hardware_key(&hw));
                resolved = true;
            }
        }
        if resolved && let Err(err) = self.save_config_now().await {
            tracing::warn!(error = %err.message, "could not save a resolved Android revoke");
        }
    }

    async fn android_hardware_serial(&self, serial: &str) -> Option<String> {
        // Test builds (this crate's and the dependents' `test-support` ones) never reach a real adb unless
        // they set a probe; then no hardware serial is read and no automatic grant is made.
        #[cfg(any(test, feature = "test-support"))]
        if self
            .android_adb_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none()
        {
            return None;
        }
        let raw = self
            .android_read(serial, phone_relay::AndroidRead::HardwareSerial)
            .await?;
        let hw = String::from_utf8_lossy(&raw).trim().to_owned();
        (!hw.is_empty()).then_some(hw)
    }

    /// A person's Enable/Disable of agent control for a physical iPhone or iPad (Settings, the Device
    /// panel, another machine's Settings). Disable is recorded and applied on the phone first, then saved;
    /// a failed save leaves the phone read-only and returns the error. Enable is saved first, then applied.
    pub(crate) async fn set_physical_ios_control(
        &self,
        phys: &Arc<crate::physical_ios::PhysicalIosService>,
        udid: &str,
        allow_control: bool,
    ) -> Result<(), crate::physical_ios::PhysicalIosError> {
        let _serial = self.ios_control_lock.lock().await;
        let key = ios_control_key(udid);
        let saved = |res: Result<(), DeviceError>| {
            res.map_err(|e| crate::physical_ios::PhysicalIosError::SettingsFailed(e.message))
        };
        if allow_control {
            // Saved before memory changes: discovery never grants a revoked phone while the save is pending,
            // and a failed save leaves nothing behind.
            let _save = self.config_save_lock.lock().await;
            let mut cfg = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .config
                .clone();
            if cfg.physical_control_revoked.remove(&key) {
                saved(save_persisted_config(&self.data_dir, &cfg).await)?;
                self.inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .config
                    .physical_control_revoked
                    .remove(&key);
            }
            drop(_save);
            return phys.set_control_mode(udid, true).await;
        }
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .physical_control_revoked
            .insert(key);
        let applied = phys.set_control_mode(udid, false).await;
        let stored = saved(self.save_config_now().await);
        applied.and(stored)
    }

    /// The hardware serial recorded with a physical Android phone's control grant, if any.
    pub fn android_grant_hardware_serial(
        &self,
        host_id: Option<&str>,
        serial: &str,
    ) -> Option<String> {
        let host = host_id.unwrap_or(LOCAL_DEVICE_HOST_ID);
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_control_grants
            .get(&(host.to_owned(), serial.to_owned()))
            .cloned()
            .flatten()
    }

    async fn revoke_phone_control(&self, device_ids: &[String]) {
        if device_ids.is_empty() {
            return;
        }
        if let Some(bridge) = self.phone_bridge() {
            for id in device_ids {
                bridge.revoke_device_control(id).await;
            }
        }
    }

    async fn should_poll_physical_ios_on_list(&self) -> bool {
        self.physical_ios_injected
            || self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .physical_ios
                .is_some()
            || (crate::physical_ios::is_sidecar_venv_installed(
                &self.data_dir.join("device/physical-ios"),
                false,
            ) && crate::physical_ios::detect_usbmuxd().available)
            || (self
                .allow_usbmuxd_auto_poll
                .load(std::sync::atomic::Ordering::Acquire)
                && has_attached_usb_ios_devices().await)
    }

    async fn readiness(&self, host_id: Option<&str>) -> Result<LocalHostReady, DeviceError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        let host = Self::ensure_local_host_id(host_id)?;
        if !self.is_enabled() {
            return Err(DeviceError::host_unavailable(
                host,
                "Device support is off. Enable it in Settings → Devices → Device support or the Device panel before installing or starting device tools.",
            ));
        }
        let result = self
            .host
            .ensure_ready(&|status, detail| {
                self.set_host_status(host, DeviceHostStatusEntry::simple(status, detail));
            })
            .await;
        match result {
            Ok(ready) => {
                let current_status = self
                    .inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .state
                    .host_statuses
                    .get(host)
                    .map(|e| e.status);
                if current_status != Some(DeviceHostStatus::Ready) {
                    self.set_host_status(
                        host,
                        DeviceHostStatusEntry::simple(DeviceHostStatus::Ready, None),
                    );
                }
                Ok(ready)
            }
            Err(err) => {
                self.set_host_status(
                    host,
                    DeviceHostStatusEntry::simple(
                        DeviceHostStatus::Failed,
                        Some(err.message.clone()),
                    ),
                );
                Err(err)
            }
        }
    }

    async fn readiness_if_supported(
        &self,
        host_id: Option<&str>,
    ) -> Result<Option<LocalHostReady>, DeviceError> {
        if !self.is_enabled() {
            return Ok(None);
        }
        let host = Self::ensure_local_host_id(host_id)?;
        let summary = self.host.summary().await;
        if !summary.platforms.iter().any(|p| p.available) {
            return Ok(None);
        }
        self.readiness(Some(host)).await.map(Some)
    }

    async fn refresh(&self, ready: &LocalHostReady) -> Result<DeviceServiceState, DeviceError> {
        let summary = self.host.summary().await;
        let ios_avail = summary
            .platforms
            .iter()
            .any(|p| p.platform == DevicePlatform::Ios && p.available);
        let android_avail = summary
            .platforms
            .iter()
            .any(|p| p.platform == DevicePlatform::Android && p.available);
        let avds_avail = android_avail && toolchain::android_avds_available();
        let listed = operations::list_devices_with_avds(
            self.host.http(),
            &ready.origin,
            LOCAL_DEVICE_HOST_ID,
            ios_avail,
            android_avail,
            avds_avail,
        )
        .await?;
        let refreshed_summary = self.host.summary().await;

        let lifecycle = self.lifecycle_lock.lock().await;
        if !self.is_enabled() {
            return Ok(self.state().await);
        }
        self.publish(true, |state, details| {
            let has_incomplete =
                !listed.incomplete_platforms.is_empty() || listed.android_discovery_incomplete;
            if let Some(ref detail) = listed.detail
                && has_incomplete
            {
                details.insert(LOCAL_DEVICE_HOST_ID.to_owned(), detail.clone());
            } else {
                details.remove(LOCAL_DEVICE_HOST_ID);
            }
            let mut merged: Vec<DeviceSummary> = state
                .devices
                .iter()
                .filter(|d| {
                    d.host_id != LOCAL_DEVICE_HOST_ID
                        || (d.platform == DevicePlatform::Ios && d.physical)
                        || listed.incomplete_platforms.contains(&d.platform)
                })
                .cloned()
                .collect();
            merged.extend(
                listed
                    .devices
                    .iter()
                    .filter(|d| !listed.incomplete_platforms.contains(&d.platform))
                    .cloned(),
            );
            let mut seen = std::collections::HashSet::new();
            merged.retain(|d| seen.insert((d.host_id.clone(), d.id.clone())));
            let mut next = state.clone();
            next.hosts = vec![refreshed_summary];
            next.host_status = DeviceHostStatus::Ready;
            next.host_status_detail = listed.detail.clone();
            next.devices = merged;
            next.host_statuses.insert(
                LOCAL_DEVICE_HOST_ID.to_owned(),
                DeviceHostStatusEntry {
                    status: DeviceHostStatus::Ready,
                    detail: listed.detail.clone(),
                    android_discovery_incomplete: listed
                        .android_discovery_incomplete
                        .then_some(true),
                    incomplete_platforms: (!listed.incomplete_platforms.is_empty())
                        .then(|| listed.incomplete_platforms.clone()),
                },
            );
            next
        });
        drop(lifecycle);
        // Every discovery pass (list, open, close, shutdown) settles physical Android control at once, so a
        // grant dropped here never outlives it at the phone engine.
        self.settle_android_grants().await;
        Ok(self.state().await)
    }

    pub async fn list(
        &self,
        inspect_only: bool,
        retry_host_id: Option<&str>,
    ) -> Result<DeviceServiceState, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        if let Some(host_id) = retry_host_id {
            Self::ensure_local_host_id(Some(host_id))?;
        }
        if inspect_only {
            let summary = self.host.summary().await;
            return Ok(self.publish(false, |state, _| {
                let mut next = state.clone();
                next.hosts = vec![summary];
                next
            }));
        }
        if !self.is_enabled_and_active() {
            return Ok(self.state().await);
        }
        self.discovery_requested
            .store(true, std::sync::atomic::Ordering::SeqCst);

        let attempt: Result<(), DeviceError> = async {
            let ready = self.readiness_if_supported(retry_host_id).await?;
            if let Some(ready) = ready {
                self.refresh(&ready).await?;
            }
            Ok(())
        }
        .await;

        if let Err(err) = attempt {
            self.set_host_status(
                LOCAL_DEVICE_HOST_ID,
                DeviceHostStatusEntry::simple(DeviceHostStatus::Failed, Some(err.message)),
            );
        }
        if self.should_poll_physical_ios_on_list().await {
            match self.resolve_physical_ios() {
                Ok(phys) => match phys.list_devices().await {
                    Ok(devices) => {
                        self.record_physical_ios_devices(&phys, &devices);
                        self.clear_physical_ios_host_status();
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "physical iOS device discovery failed");
                        self.set_host_status(
                            PHYSICAL_IOS_DEVICE_HOST_ID,
                            DeviceHostStatusEntry::simple(
                                DeviceHostStatus::Failed,
                                Some(format!("Physical iOS discovery failed: {err}")),
                            ),
                        );
                    }
                },
                Err(err) => {
                    tracing::warn!(error = %err, "physical iOS sidecar initialization failed");
                    self.set_host_status(
                        PHYSICAL_IOS_DEVICE_HOST_ID,
                        DeviceHostStatusEntry::simple(
                            DeviceHostStatus::Failed,
                            Some(format!("Physical iOS unavailable: {err}")),
                        ),
                    );
                }
            }
        }
        Ok(self.state().await)
    }

    pub async fn update_tool(
        &self,
        tool: DeviceToolKind,
    ) -> Result<DeviceServiceState, DeviceError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        self.host.install_tool(tool).await?;
        let summary = self.host.summary().await;
        Ok(self.publish(false, |state, _| {
            let mut next = state.clone();
            next.hosts = vec![summary];
            next
        }))
    }

    pub async fn configure(
        &self,
        input: DeviceConfigureInput,
    ) -> Result<DeviceServiceState, DeviceError> {
        {
            let _lifecycle = self.lifecycle_lock.lock().await;
            // Held until the new config is in memory: a phone control change saved meanwhile then
            // writes this config with its own choice on top (see [Self::save_config_now]).
            let _save = self.config_save_lock.lock().await;
            let mut next_cfg = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .config
                .clone();
            if let Some(v) = input.enabled {
                next_cfg.enable_device_support = v;
            }
            if let Some(v) = input.agent_access_enabled {
                next_cfg.enable_agent_device_access = v;
            }
            if let Some(v) = input.onboarding_completed {
                next_cfg.onboarding_completed = v;
            }
            if let Some(v) = input.block_sensitive_apps {
                next_cfg.block_sensitive_apps = v;
            }
            if let Some(overrides) = input.project_agent_access {
                for (pid, val) in overrides {
                    match val {
                        Some(allowed) => {
                            next_cfg.project_agent_access.insert(pid, allowed);
                        }
                        None => {
                            next_cfg.project_agent_access.remove(&pid);
                        }
                    }
                }
            }
            {
                // A person's phone control choices are not part of this request: keep the current ones.
                let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                next_cfg.physical_control_revoked = guard.config.physical_control_revoked.clone();
                next_cfg.usb_control_default = guard.config.usb_control_default;
            }
            save_persisted_config(&self.data_dir, &next_cfg).await?;

            // Publish config first while holding lifecycle_lock so any waiting agent_target sees revocation immediately.
            let (old_phys, revoke_phys) = {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                next_cfg.physical_control_revoked = guard.config.physical_control_revoked.clone();
                guard.config = next_cfg.clone();
                guard.discovery_details.clear();
                if !next_cfg.enable_device_support {
                    guard.physical_ios_devices.clear();
                    guard.physical_ios_agent_tokens.clear();
                    guard.physical_ios_wait_auth.clear();
                    guard.android_avd_aliases.clear();
                    clear_android_control_grants_locked(&mut guard);
                    (guard.physical_ios.take(), None)
                } else {
                    let before = guard.physical_ios_agent_tokens.len();
                    guard
                        .physical_ios_agent_tokens
                        .retain(|_, pid| config_allows_project(&next_cfg, pid.as_deref()));
                    let any = next_cfg.enable_agent_device_access
                        || next_cfg.project_agent_access.values().any(|&v| v);
                    let revoke = (before != guard.physical_ios_agent_tokens.len() || !any)
                        .then(|| guard.physical_ios.clone())
                        .flatten();
                    (None, revoke)
                }
            };
            if let Some(phys) = revoke_phys {
                phys.revoke_agent_sessions_and_fence().await;
            }
            if !next_cfg.enable_device_support {
                self.discovery_requested
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                self.stop_media();
                if let Some(phys) = old_phys {
                    phys.shutdown().await;
                }
                #[cfg(feature = "native-rust-ios")]
                if let Some(daemon) = &self.shared_phone_daemon {
                    // Stop the shared child even if only screen.phone() had started it, without
                    // sealing NativeDaemon so toggling Device Support back on recovers cleanly.
                    daemon.stop().await;
                }
                self.host.shutdown().await;
                remove_all_physical_ios_agent_configs(&self.data_dir);
            } else {
                let _ = self.media_stop_tx.send(false);
                let any_agent_allowed = next_cfg.enable_agent_device_access
                    || next_cfg.project_agent_access.values().any(|&v| v);
                if !any_agent_allowed {
                    remove_all_physical_ios_agent_configs(&self.data_dir);
                } else {
                    let allowed = |pid: Option<&str>| config_allows_project(&next_cfg, pid);
                    reconcile_physical_ios_agent_configs(&self.data_dir, allowed).await;
                }
            }
            let enabled = next_cfg.enable_device_support;
            let agent = next_cfg.enable_agent_device_access;
            let onboarded = next_cfg.onboarding_completed;
            let block_sensitive = next_cfg.block_sensitive_apps;
            self.set_block_sensitive_apps(block_sensitive);
            let project_overrides = (!next_cfg.project_agent_access.is_empty())
                .then(|| next_cfg.project_agent_access.clone());
            self.publish(!enabled, |state, _| {
                let mut next = state.clone();
                next.host_status = if enabled {
                    DeviceHostStatus::Idle
                } else {
                    DeviceHostStatus::Disabled
                };
                next.host_status_detail = None;
                next.host_statuses.clear();
                if !enabled {
                    next.devices.clear();
                    next.sessions.clear();
                    next.booting_devices = Some(Vec::new());
                }
                next.agent_access_enabled = agent;
                next.block_sensitive_apps = block_sensitive;
                next.project_agent_access = project_overrides.clone();
                next.onboarding_completed = onboarded;
                next
            });
        }
        self.list(false, None).await
    }

    async fn register_session(
        &self,
        host: &str,
        session: DeviceSession,
    ) -> Result<DeviceSession, DeviceError> {
        let target =
            AgentSessionTarget::new(&session.thread_id, &session.host_id, &session.device_id);
        self.agent_releaser
            .exclusive(&target, || async {
                let _lifecycle = self.lifecycle_lock.lock().await;
                if !self.is_enabled() {
                    return Err(DeviceError::host_unavailable(
                        host,
                        "Device support was turned off while the device was opening.",
                    ));
                }
                // Checked and published under the shutdown gate, so a close that is shutting
                // this device down never misses a session registered meanwhile.
                let gate = self.shutdown_gate.lock().unwrap_or_else(|p| p.into_inner());
                if gate.contains(&(session.host_id.clone(), session.device_id.clone())) {
                    return Err(DeviceError::operation_failed(
                        "open",
                        "shutting_down",
                        "This device is shutting down; open it again once it has stopped.",
                        true,
                    ));
                }
                self.publish(false, |cur, _| {
                    let mut next = cur.clone();
                    next.sessions.retain(|s| {
                        !(s.thread_id == session.thread_id
                            && s.host_id == session.host_id
                            && s.device_id == session.device_id)
                    });
                    next.sessions.push(session.clone());
                    next
                });
                drop(gate);
                Ok(())
            })
            .await?;
        Ok(session)
    }

    pub async fn open(&self, input: DeviceOpenInput) -> Result<DeviceSession, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let host = Self::ensure_local_host_id(input.host_id.as_deref())?;
        operations::validate_udid(&input.device_id)?;
        if input.platform == DevicePlatform::Ios
            && let Some((_phys, device)) = self
                .lookup_physical_ios_device("open", host, &input.device_id)
                .await?
        {
            let session = DeviceSession {
                thread_id: input.thread_id,
                host_id: host.to_owned(),
                device_id: device.id,
                platform: device.platform,
                opened_at: crate::util::now_rfc3339(),
            };
            return self.register_session(host, session).await;
        }
        let avail = self.host.platform_availability(input.platform);
        if !avail.available {
            return Err(DeviceError::platform_unavailable(
                host,
                input.platform,
                avail
                    .reason
                    .unwrap_or_else(|| "Platform toolchain missing.".to_owned()),
            ));
        }

        let ready = self.readiness(Some(host)).await?;
        let state = self.refresh(&ready).await?;
        let requested_id = input.device_id.clone();
        let resolved_id = self.resolve_device_alias(host, &requested_id);
        let mut device = state
            .devices
            .iter()
            .find(|d| d.host_id == host && d.id == resolved_id)
            .cloned()
            .ok_or_else(|| DeviceError::not_found(host, &input.device_id))?;
        let pre_boot_id = device.id.clone();

        if !device.booted && input.boot.unwrap_or(true) {
            let booting = BootingDevice {
                device: device.clone(),
                thread_id: input.thread_id.clone(),
            };
            self.set_booting_device(host, &device.id, Some(booting));
            let boot_res =
                operations::boot_device(self.host.http(), &ready.origin, host, &device).await;
            self.set_booting_device(host, &device.id, None);
            let booted_id = boot_res?;
            if device.platform == DevicePlatform::Android {
                let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                let records = inner.state.booted_by.get_or_insert_with(Vec::new);
                records.retain(|r| {
                    !(r.host_id == host && (r.device_id == device.id || r.device_id == booted_id))
                });
                records.push(DeviceBootRecord {
                    host_id: host.to_owned(),
                    device_id: booted_id.clone(),
                    device_name: device.name.clone(),
                    thread_id: input.thread_id.clone(),
                });
            }
            let refreshed = self.refresh(&ready).await?;
            let incomplete = refreshed
                .host_statuses
                .get(host)
                .and_then(|s| s.incomplete_platforms.as_ref())
                .is_some_and(|p| p.contains(&device.platform));
            if incomplete {
                return Err(DeviceError::not_found(host, &booted_id));
            }
            device = refreshed
                .devices
                .iter()
                .find(|d| d.host_id == host && d.id == booted_id)
                .or_else(|| {
                    refreshed
                        .devices
                        .iter()
                        .find(|d| d.host_id == host && d.id == device.id)
                })
                .cloned()
                .ok_or_else(|| DeviceError::not_found(host, &booted_id))?;
            if device.platform == DevicePlatform::Android {
                let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                let records = inner.state.booted_by.get_or_insert_with(Vec::new);
                records.retain(|r| !(r.host_id == host && r.device_id == booted_id));
                records.push(DeviceBootRecord {
                    host_id: host.to_owned(),
                    device_id: booted_id,
                    device_name: device.name.clone(),
                    thread_id: input.thread_id.clone(),
                });
            }
            if device.platform == DevicePlatform::Android && !device.physical {
                self.record_android_avd_alias(host, &pre_boot_id, &device.id);
                self.record_android_avd_alias(host, &requested_id, &device.id);
                self.record_android_avd_alias(host, &device.name, &device.id);
            }
        } else if device.booted {
            operations::attach_device(self.host.http(), &ready.origin, &device).await?;
            if device.platform == DevicePlatform::Android && !device.physical {
                self.record_android_avd_alias(host, &requested_id, &device.id);
                self.record_android_avd_alias(host, &device.name, &device.id);
            }
        }

        let session = DeviceSession {
            thread_id: input.thread_id,
            host_id: host.to_owned(),
            device_id: device.id,
            platform: device.platform,
            opened_at: crate::util::now_rfc3339(),
        };
        self.register_session(host, session).await
    }

    pub async fn close(&self, input: DeviceCloseInput) -> Result<(), DeviceError> {
        self.close_if(input, || true).await
    }

    async fn close_if<F>(
        &self,
        input: DeviceCloseInput,
        still_applies: F,
    ) -> Result<(), DeviceError>
    where
        F: FnOnce() -> bool,
    {
        let closing: Vec<DeviceSession>;
        {
            let _close = self.close_lock.lock().await;
            if !still_applies() {
                return Ok(());
            }
            let state = self.state().await;
            closing = state
                .sessions
                .iter()
                .filter(|s| {
                    s.thread_id == input.thread_id
                        && input.host_id.as_deref().is_none_or(|h| s.host_id == h)
                        && input.device_id.as_deref().is_none_or(|d| {
                            s.device_id == d
                                || self.resolve_device_alias(&s.host_id, d) == s.device_id
                                // AND-19: an emulator killed outside GOAT is listed again under its
                                // AVD name, so the name no longer resolves to the serial the session
                                // still holds; the alias recorded at open does.
                                || self.recorded_android_avd_serial(&s.host_id, d).as_deref()
                                    == Some(s.device_id.as_str())
                        })
                })
                .cloned()
                .collect();
            if input.shutdown == Some(true) {
                self.shut_down_closing_devices(&state, &closing).await?;
            }
            if !closing.is_empty() {
                let next_state = self.publish(false, |cur, _| {
                    let mut next = cur.clone();
                    next.sessions.retain(|s| !closing.contains(s));
                    next
                });
                for session in &closing {
                    let still_open = next_state
                        .sessions
                        .iter()
                        .any(|s| s.host_id == session.host_id && s.device_id == session.device_id);
                    if !still_open {
                        self.clear_android_avd_aliases_for_serial(
                            &session.host_id,
                            &session.device_id,
                        );
                    }
                }
            }
        }
        // Release any scoped physical-iOS credential files; simulators/emulators require no
        // external CLI close subprocess.
        self.agent_releaser
            .flush(
                &input.thread_id,
                || async { self.state().await.sessions },
                |target| {
                    let issued_config = self.agent_releaser.target_config(&target);
                    let is_physical_ios =
                        self.is_physical_ios_target(&target, issued_config.as_deref());
                    let canonical_phys_cfg = physical_ios_agent_config_path(
                        &self.data_dir,
                        &target.thread_id,
                        &target.host_id,
                        &target.device_id,
                    );
                    async move {
                        if is_physical_ios {
                            if let Some(path) = issued_config.as_deref() {
                                let _ = tokio::fs::remove_file(path).await;
                            }
                            if issued_config.as_deref() != Some(canonical_phys_cfg.as_path()) {
                                let _ = tokio::fs::remove_file(&canonical_phys_cfg).await;
                            }
                            return Ok(AgentCloseResult::Closed);
                        }
                        Ok(AgentCloseResult::Absent)
                    }
                },
            )
            .await
    }

    /// Shutdown half of `device.close({ shutdown: true })`, run under `close_lock` before the
    /// closing sessions are dropped, so a failed shutdown leaves them open for a retry.
    ///
    /// The closing thread may stop an emulator a person started (`emulator -avd`) only while it
    /// is that emulator's only holder; a device shared with another thread keeps the existing
    /// rule (simulators and GOAT-booted emulators only), and a physical device is always refused
    /// by `prepare_shutdown_device`. Devices being stopped sit in `shutdown_gate` until the
    /// shutdown ends and session admission refuses them, so no thread can open one between the
    /// holder check and the shutdown; a holder that registered before the gate closed makes the
    /// close refuse `in_use` when the sole-holder permission was what allowed it.
    async fn shut_down_closing_devices(
        &self,
        state: &DeviceServiceState,
        closing: &[DeviceSession],
    ) -> Result<(), DeviceError> {
        let held_elsewhere = |sessions: &[DeviceSession], session: &DeviceSession| {
            sessions.iter().any(|s| {
                s.thread_id != session.thread_id
                    && s.host_id == session.host_id
                    && s.device_id == session.device_id
            })
        };
        let mut targets: Vec<(&DeviceSession, ShutdownPolicy)> = Vec::new();
        for session in closing {
            if Self::android_emulator_already_exited(&state.devices, session)
                || targets
                    .iter()
                    .any(|(t, _)| t.host_id == session.host_id && t.device_id == session.device_id)
            {
                continue;
            }
            let policy = if held_elsewhere(&state.sessions, session) {
                ShutdownPolicy::OwnedOnly
            } else {
                ShutdownPolicy::ExplicitUserStop
            };
            let _ = self
                .prepare_shutdown_device(Some(&session.host_id), &session.device_id, policy)
                .await?;
            targets.push((session, policy));
        }
        if targets.is_empty() {
            return Ok(());
        }
        let keys: Vec<(String, String)> = targets
            .iter()
            .map(|(s, _)| (s.host_id.clone(), s.device_id.clone()))
            .collect();
        {
            let mut gate = self.shutdown_gate.lock().unwrap_or_else(|p| p.into_inner());
            let sessions = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .state
                .sessions
                .clone();
            if let Some((session, _)) = targets.iter().find(|(s, policy)| {
                *policy == ShutdownPolicy::ExplicitUserStop && held_elsewhere(&sessions, s)
            }) {
                return Err(DeviceError::action_unavailable(
                    "shutdown",
                    session.platform,
                    "in_use",
                ));
            }
            gate.extend(keys.iter().cloned());
        }
        // Clears the gate however this ends: success, failure, or the close being cancelled
        // (client gone, deadline, task abort) while a shutdown is in flight.
        let _gate = ShutdownGateEntries {
            gate: &self.shutdown_gate,
            keys,
        };
        let mut result = Ok(());
        for (session, policy) in &targets {
            result = self
                .shutdown_device_with_policy(Some(&session.host_id), &session.device_id, *policy)
                .await;
            if result.is_err() {
                break;
            }
        }
        result
    }

    /// An Android emulator session whose `emulator-*` serial is no longer listed as running has
    /// already exited (killed outside GOAT); closing it needs no shutdown.
    fn android_emulator_already_exited(devices: &[DeviceSummary], session: &DeviceSession) -> bool {
        session.platform == DevicePlatform::Android
            && operations::is_android_emulator_serial(&session.device_id)
            && !devices
                .iter()
                .any(|d| d.host_id == session.host_id && d.id == session.device_id && d.booted)
    }

    /// The `emulator-*` serial recorded when a session was opened by AVD name, whether or not that
    /// emulator is still running.
    fn recorded_android_avd_serial(&self, host_id: &str, avd_name: &str) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_avd_aliases
            .get(&(host_id.to_owned(), avd_name.to_owned()))
            .cloned()
    }

    pub async fn shutdown_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(), DeviceError> {
        self.shutdown_device_with_policy(host_id, device_id, ShutdownPolicy::OwnedOnly)
            .await
    }

    pub async fn shutdown_device_explicit(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(), DeviceError> {
        self.shutdown_device_with_policy(host_id, device_id, ShutdownPolicy::ExplicitUserStop)
            .await
    }

    async fn prepare_shutdown_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
        policy: ShutdownPolicy,
    ) -> Result<(LocalHostReady, DeviceSummary), DeviceError> {
        let host = Self::ensure_local_host_id(host_id)?;
        let canonical_id = self.resolve_device_alias(host, device_id);
        let device_id = canonical_id.as_str();
        {
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(device) = inner
                .state
                .devices
                .iter()
                .find(|d| d.host_id == host && d.id == device_id && d.physical)
            {
                return Err(DeviceError::action_unavailable(
                    "shutdown",
                    device.platform,
                    "unsupported",
                ));
            }
        }
        if !operations::is_android_emulator_serial(device_id) {
            operations::validate_simulator_uuid(device_id)?;
        }
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        if device.physical {
            return Err(DeviceError::action_unavailable(
                "shutdown",
                device.platform,
                "unsupported",
            ));
        }
        match device.platform {
            DevicePlatform::Ios => operations::validate_simulator_uuid(&device.id)?,
            DevicePlatform::Android => {
                if !operations::is_android_emulator_serial(&device.id)
                    || (policy == ShutdownPolicy::OwnedOnly && !self.is_booted_by_goat(&device))
                {
                    return Err(DeviceError::action_unavailable(
                        "shutdown",
                        device.platform,
                        "unsupported",
                    ));
                }
            }
        }
        Ok((ready, device))
    }

    async fn shutdown_device_with_policy(
        &self,
        host_id: Option<&str>,
        device_id: &str,
        policy: ShutdownPolicy,
    ) -> Result<(), DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let (ready, device) = self
            .prepare_shutdown_device(host_id, device_id, policy)
            .await?;
        if device.platform == DevicePlatform::Android {
            self.android_keep_awake.restore_now(&device.id).await;
        }
        operations::shutdown_device(
            self.host.http(),
            &ready.origin,
            &device.host_id,
            &device.id,
            device.platform,
        )
        .await?;
        self.mark_device_stopped(&device.host_id, &device.id);
        let _ = self.refresh(&ready).await;
        Ok(())
    }

    pub async fn erase_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(), DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        // Strict UUID + discovered iOS simulator check so bulk simctl selectors ("all", "booted") can never execute.
        operations::validate_simulator_uuid(device_id)?;
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        if device.platform != DevicePlatform::Ios || device.physical {
            return Err(DeviceError::action_unavailable(
                "erase",
                device.platform,
                "unsupported",
            ));
        }
        operations::erase_device(
            self.host.http(),
            Some(&ready.origin),
            &device.host_id,
            &device.id,
            device.platform,
            device.booted,
        )
        .await?;
        self.mark_device_stopped(&device.host_id, &device.id);
        let _ = self.refresh(&ready).await;
        Ok(())
    }

    async fn resolve_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(LocalHostReady, DeviceSummary), DeviceError> {
        let host = Self::ensure_local_host_id(host_id)?;
        operations::validate_udid(device_id)?;
        let ready = self.readiness(Some(host)).await?;
        let state = self.state().await;
        let resolved = self.resolve_device_alias(host, device_id);
        if let Some(dev) = state
            .devices
            .iter()
            .find(|d| d.host_id == host && d.id == resolved)
            .cloned()
        {
            return Ok((ready, dev));
        }
        let refreshed = self.refresh(&ready).await?;
        let resolved = self.resolve_device_alias(host, device_id);
        let dev = refreshed
            .devices
            .into_iter()
            .find(|d| d.host_id == host && d.id == resolved)
            .ok_or_else(|| DeviceError::not_found(host, device_id))?;
        Ok((ready, dev))
    }

    pub async fn detail(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceDetail, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        operations::read_detail(&ready.helpers, &device.host_id, device.platform, &device.id).await
    }

    pub async fn run_action(
        &self,
        mut input: DeviceActionInput,
    ) -> Result<DeviceDetail, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        // Typed actions are `xcrun simctl` / adb commands; a physical iPhone has none, and a UDID
        // handed to simctl fails with a misleading error. Refuse from the known physical rows
        // before starting the hub, and again after resolving.
        let host = Self::ensure_local_host_id(input.host_id())?;
        if self.is_known_physical_ios(host, input.device_id()) {
            return Err(DeviceError::action_unavailable(
                "action",
                DevicePlatform::Ios,
                "unsupported",
            ));
        }
        let (ready, device) = self
            .resolve_device(input.host_id(), input.device_id())
            .await?;
        if device.physical && device.platform == DevicePlatform::Ios {
            return Err(DeviceError::action_unavailable(
                "action",
                DevicePlatform::Ios,
                "unsupported",
            ));
        }
        if input.device_id() != device.id {
            input.set_device_id(device.id.clone());
        }
        operations::run_action(
            &ready.helpers,
            ready.node_path.as_deref(),
            device.platform,
            &input,
        )
        .await?;
        operations::read_detail(&ready.helpers, &device.host_id, device.platform, &device.id).await
    }

    fn is_known_physical_ios(&self, host: &str, device_id: &str) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let matches = |d: &DeviceSummary| {
            d.host_id == host
                && d.id.eq_ignore_ascii_case(device_id)
                && d.platform == DevicePlatform::Ios
                && d.physical
        };
        guard.physical_ios_devices.iter().any(matches) || guard.state.devices.iter().any(matches)
    }

    pub async fn screenshot(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<DeviceScreenshot, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let host = Self::ensure_local_host_id(host_id)?;
        operations::validate_udid(device_id)?;
        if let Some((phys, device)) = self
            .lookup_physical_ios_device("screenshot", host, device_id)
            .await?
        {
            let png = phys
                .screenshot_png(&device.id)
                .await
                .map_err(|e| Self::map_physical_ios_error("screenshot", host, &device.id, e))?;
            return operations::screenshot_from_png_bytes(&png);
        }
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        operations::screenshot(self.host.http(), &ready.origin, &device).await
    }

    fn is_physical_ios_target(
        &self,
        target: &AgentSessionTarget,
        issued_config: Option<&Path>,
    ) -> bool {
        let phys_dir = physical_ios_agent_configs_dir(&self.data_dir);
        if issued_config.is_some_and(|p| p.starts_with(&phys_dir)) {
            return true;
        }
        if physical_ios_agent_config_path(
            &self.data_dir,
            &target.thread_id,
            &target.host_id,
            &target.device_id,
        )
        .is_file()
        {
            return true;
        }
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .physical_ios_devices
            .iter()
            .any(|d| d.host_id == target.host_id && d.id.eq_ignore_ascii_case(&target.device_id))
            || guard.state.devices.iter().any(|d| {
                d.host_id == target.host_id
                    && d.id.eq_ignore_ascii_case(&target.device_id)
                    && d.physical
                    && d.platform == DevicePlatform::Ios
            })
    }

    async fn write_physical_ios_agent_config(
        &self,
        thread_id: &str,
        host: &str,
        udid: &str,
        project_id: Option<&str>,
        token: &str,
    ) -> Result<PathBuf, DeviceError> {
        use tokio::io::AsyncWriteExt;

        let dir = physical_ios_agent_configs_dir(&self.data_dir);
        tokio::fs::create_dir_all(&dir).await.map_err(|err| {
            DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not create physical iOS config directory: {err}"),
                true,
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                .await
                .map_err(|err| {
                    DeviceError::operation_failed(
                        "agent_target",
                        "config_failed",
                        format!(
                            "Could not set permissions on physical iOS config directory: {err}"
                        ),
                        true,
                    )
                })?;
        }
        let session = agent_device_session(thread_id, host, udid);
        let scope = project_id.unwrap_or("default");
        let path = physical_ios_agent_config_path(&self.data_dir, thread_id, host, udid);
        let tmp = dir.join(format!(
            "physical-ios-{session}.{}.tmp",
            uuid::Uuid::new_v4().simple()
        ));
        let base_url = self.local_host_base_url();
        let mut config_obj = serde_json::json!({
            "udid": udid,
            "hostId": host,
            "threadId": thread_id,
            "projectId": project_id,
            "projectScope": scope,
            "basePath": format!("/api/device/physical-ios/{udid}"),
            "bearerToken": token,
        });
        if let Some(base_url) = base_url
            && let Some(map) = config_obj.as_object_mut()
        {
            map.insert("baseUrl".to_owned(), serde_json::Value::String(base_url));
        }
        let payload = serde_json::to_vec_pretty(&config_obj).map_err(|err| {
            DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not encode physical iOS agent config: {err}"),
                false,
            )
        })?;
        let mut opts = tokio::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp).await.map_err(|err| {
            DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not create physical iOS agent config: {err}"),
                true,
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(err) = file
                .set_permissions(std::fs::Permissions::from_mode(0o600))
                .await
            {
                drop(file);
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(DeviceError::operation_failed(
                    "agent_target",
                    "config_failed",
                    format!("Could not set permissions on physical iOS agent config: {err}"),
                    true,
                ));
            }
        }
        if let Err(err) = file.write_all(&payload).await {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not write physical iOS agent config: {err}"),
                true,
            ));
        }
        if let Err(err) = file.sync_all().await {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not sync physical iOS agent config: {err}"),
                true,
            ));
        }
        drop(file);
        if let Err(err) = tokio::fs::rename(&tmp, &path).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(DeviceError::operation_failed(
                "agent_target",
                "config_failed",
                format!("Could not persist physical iOS agent config: {err}"),
                true,
            ));
        }
        Ok(path)
    }

    pub async fn agent_target(
        &self,
        thread_id: &str,
        host_id: &str,
        device_id: &str,
        platform: DevicePlatform,
        project_id: Option<&str>,
    ) -> Result<AgentDeviceTargetInfo, DeviceError> {
        let _hub_lease = self.acquire_hub_lease().await;
        let host = Self::ensure_local_host_id(Some(host_id))?;
        operations::validate_udid(device_id)?;
        let canonical_id = self.resolve_device_alias(host, device_id);
        let device_id = canonical_id.as_str();
        if platform == DevicePlatform::Ios
            && let Some((_phys, device)) = self
                .lookup_physical_ios_device("agent_target", host, device_id)
                .await?
        {
            if !self.agent_access_allowed_for(project_id).await {
                return Err(DeviceError::permission_denied(
                    "device_access_disabled",
                    "Agent device access is turned off.",
                ));
            }
            let token = self.issue_physical_ios_agent_token(project_id)?;
            let config_path = self
                .write_physical_ios_agent_config(thread_id, host, &device.id, project_id, &token)
                .await?;
            let target = AgentSessionTarget::new(thread_id, host, &device.id);
            self.agent_releaser
                .record_target_config(&target, config_path.clone());
            let cfg_str = config_path.to_string_lossy().into_owned();
            let base_path = format!("/api/device/physical-ios/{}", device.id);
            let endpoint_summary = match self.local_host_base_url() {
                Some(base_url) => format!("baseUrl: {base_url}, basePath: {base_path}"),
                None => format!("basePath: {base_path}"),
            };
            let target_args = vec![
                "--platform".to_owned(),
                "ios".to_owned(),
                "--physical".to_owned(),
                "--udid".to_owned(),
                device.id.clone(),
                "--config".to_owned(),
                cfg_str.clone(),
            ];
            let quick_start = format!(
                "The user is watching {} ({}) in the Device panel.\n\
                 Physical iOS/iPadOS uses GOAT's CoreDevice Phone Use bridge (drive with screen.phone() inside goat_screen_run, or call the bridge endpoints below).\n\
                 Scoped agent credentials are stored in {cfg_str} (mode 0600, {endpoint_summary}).\n\
                 Core endpoints:\n\
                 - POST {base_path}/observe          (optional booleans: includeOcr, includeAx, axIncludeFrames, includeImage, includeGrid; empty {{}} allowed)\n\
                 - POST {base_path}/act              (body: {{\"command\": {{\"type\": \"...\", ...}}}} — e.g. {{\"command\": {{\"type\": \"launchApp\", \"bundleId\": \"com.apple.Preferences\"}}}}, {{\"command\": {{\"type\": \"tap\", \"x\": 0.5, \"y\": 0.5}}}}, {{\"command\": {{\"type\": \"tapRef\", \"refId\": \"@e1\"}}}}, {{\"command\": {{\"type\": \"typeText\", \"text\": \"hello\"}}}} [PasteboardCmdV default], axPress, swipe, keyPress, button)\n\
                 - POST {base_path}/wait-stable      (wait for UI settle)\n\
                 - POST {base_path}/wait-auth        (pause for Face ID / Touch ID / passcode and auto-resume)\n\
                 - GET  {base_path}/screenshot       (or call goat_device_screenshot)\n\
                 Tier 1 (Default — Hands-Free Execution): Assume the user cannot touch their phone. Exhaust permitted tools end-to-end; sensitive-app blocking is opt-in (off by default once agent control is enabled).\n\
                 For Korean/CJK/Unicode text on physical iOS, PasteboardCmdV is default; verify committed state via observe/screenshot readback.",
                device.name, device.version
            );
            return Ok(AgentDeviceTargetInfo {
                command: "physical-ios-bridge".to_owned(),
                target_args,
                quick_start,
            });
        }
        {
            let _lifecycle = self.lifecycle_lock.lock().await;
            if !self.agent_access_allowed_for(project_id).await {
                return Err(DeviceError::permission_denied(
                    "device_access_disabled",
                    "Agent device access is turned off.",
                ));
            }
            let summary = self.host.summary().await;
            if !summary.platforms.iter().any(|p| p.available) {
                return Err(DeviceError::host_unavailable(
                    host,
                    "Device support needs an available iOS Simulator or Android toolchain on this host.",
                ));
            }
            let session_open = self
                .inner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .state
                .sessions
                .iter()
                .any(|s| s.thread_id == thread_id && s.host_id == host && s.device_id == device_id);
            if !session_open {
                return Err(DeviceError::operation_failed(
                    "agent_target",
                    "device_not_open",
                    "The device session is not open for this thread.",
                    false,
                ));
            }
        }
        let state = self.state().await;
        let device = state
            .devices
            .into_iter()
            .find(|d| d.host_id == host && d.id == device_id)
            .unwrap_or_else(|| DeviceSummary {
                host_id: host.to_owned(),
                id: device_id.to_owned(),
                platform,
                name: device_id.to_owned(),
                version: String::new(),
                booted: true,
                physical: false,
                transport: None,
                paused: None,
                allow_control: None,
                locked: None,
                wait_auth: None,
            });
        let quick_start = device_quick_start(&device);
        Ok(AgentDeviceTargetInfo {
            command: String::new(),
            target_args: Vec::new(),
            quick_start,
        })
    }

    pub async fn release_thread(&self, thread_id: &str) {
        self.release_thread_if(thread_id, || true).await;
    }

    /// Immediately pauses and revokes every active phone automation session when a host-wide
    /// Computer Use Emergency Stop fires: physical iOS and Android, iOS Simulators, Android
    /// Emulators, and devices on another host. Returns the halted threads.
    pub async fn emergency_stop_physical_sessions(&self) -> Vec<String> {
        let (phys, ios_udids, halted_threads) = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let had_tokens = !guard.physical_ios_agent_tokens.is_empty();
            guard.physical_ios_agent_tokens.clear();
            guard.physical_ios_wait_auth.clear();
            let physical_ids: std::collections::HashSet<(String, String)> = guard
                .state
                .devices
                .iter()
                .filter(|d| d.physical)
                .map(|d| (d.host_id.clone(), d.id.clone()))
                .collect();
            // Every device with a live session is halted too, whatever it is (iOS Simulator,
            // Android Emulator, physical) and wherever it runs (this host or another one).
            let session_ids: std::collections::HashSet<(String, String)> = guard
                .state
                .sessions
                .iter()
                .map(|s| (s.host_id.clone(), s.device_id.clone()))
                .collect();
            let mut threads: Vec<String> = guard
                .state
                .sessions
                .iter()
                .map(|s| s.thread_id.clone())
                .collect();
            threads.sort();
            threads.dedup();
            let udids: Vec<String> = guard
                .physical_ios_devices
                .iter()
                .map(|d| d.id.clone())
                .collect();
            for d in &mut guard.physical_ios_devices {
                d.paused = Some(true);
                d.wait_auth = None;
            }
            for d in &mut guard.state.devices {
                if d.physical || session_ids.contains(&(d.host_id.clone(), d.id.clone())) {
                    d.paused = Some(true);
                    d.wait_auth = None;
                }
            }
            // Kept across discovery refreshes until the operator resumes (overlay_paused_devices).
            guard.paused_devices.extend(session_ids.iter().cloned());
            let halted_android: Vec<(String, String)> = guard
                .state
                .devices
                .iter()
                .filter(|d| d.physical && d.platform == DevicePlatform::Android)
                .map(|d| (d.host_id.clone(), d.id.clone()))
                .collect();
            guard.paused_devices.extend(halted_android.iter().cloned());
            let phys = if had_tokens || !udids.is_empty() || guard.physical_ios.is_some() {
                guard.physical_ios.clone()
            } else {
                None
            };
            if !udids.is_empty()
                || !halted_android.is_empty()
                || !physical_ids.is_empty()
                || !session_ids.is_empty()
                || !threads.is_empty()
            {
                guard.state.revision += 1;
                let _ = self.emit_state(&guard.state);
            }
            (phys, udids, threads)
        };
        if let Some(phys) = phys {
            phys.revoke_agent_sessions_and_fence().await;
            for udid in &ios_udids {
                let _ = phys.pause(udid).await;
            }
        }
        remove_all_physical_ios_agent_configs(&self.data_dir);
        halted_threads
    }

    /// Release all device sessions owned by `thread_id`, re-checking `still_applies` under
    /// `close_lock` so a thread that un-settles or reopens a device while waiting on the lock
    /// is never clobbered.
    pub async fn release_thread_if<F>(&self, thread_id: &str, still_applies: F)
    where
        F: FnOnce() -> bool,
    {
        let _ = self
            .close_if(
                DeviceCloseInput {
                    host_id: None,
                    thread_id: thread_id.to_owned(),
                    device_id: None,
                    shutdown: Some(false),
                },
                still_applies,
            )
            .await;
    }

    pub async fn shutdown_all(&self) {
        let early_phys = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.shutting_down = true;
            guard.physical_ios_devices.clear();
            guard.physical_ios_agent_tokens.clear();
            guard.android_avd_aliases.clear();
            clear_android_control_grants_locked(&mut guard);
            guard.physical_ios.take()
        };
        self.stop_media();
        if let Some(phys) = &early_phys {
            phys.revoke_sessions();
        }
        for slot in [&self.idle_sweeper, &self.presence_watch] {
            if let Some(handle) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() {
                handle.abort();
            }
        }
        let _lifecycle = self.lifecycle_lock.lock().await;
        let late_phys = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .physical_ios
            .take();
        if let Some(phys) = early_phys {
            phys.shutdown().await;
        }
        if let Some(phys) = late_phys {
            phys.shutdown().await;
        }
        #[cfg(feature = "native-rust-ios")]
        if let Some(daemon) = &self.shared_phone_daemon {
            daemon.shutdown().await;
        }
        // Put every Android phone's screen settings back before the host goes away.
        let _ = tokio::time::timeout(
            Duration::from_secs(15),
            self.android_keep_awake.restore_all(),
        )
        .await;
        self.host.shutdown().await;
        remove_all_physical_ios_agent_configs(&self.data_dir);
    }
}

fn physical_ios_agent_configs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("device/physical-ios/agent-configs")
}

fn physical_ios_agent_config_path(
    data_dir: &Path,
    thread_id: &str,
    host: &str,
    udid: &str,
) -> PathBuf {
    let session = agent_device_session(thread_id, host, udid);
    physical_ios_agent_configs_dir(data_dir).join(format!("physical-ios-{session}.json"))
}

fn read_local_host_base_url_from_host_json(data_dir: &Path) -> Option<String> {
    let path = data_dir.join("host.json");
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let port = value
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|&p| p != 0)?;
    Some(format!("http://127.0.0.1:{port}"))
}

/// Remove every issued physical iOS agent config file synchronously so shutdown and emergency-stop
/// paths do not introduce an extra Tokio blocking-pool yield when no configs exist (preserving
/// first-poll shutdown fence ordering and single-frame emergency-stop state broadcasts).
fn remove_all_physical_ios_agent_configs(data_dir: &Path) {
    let dir = physical_ios_agent_configs_dir(data_dir);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let _ = std::fs::remove_file(entry.path());
    }
}

async fn reconcile_physical_ios_agent_configs<F>(data_dir: &Path, is_allowed: F)
where
    F: Fn(Option<&str>) -> bool,
{
    let dir = physical_ios_agent_configs_dir(data_dir);
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if !entry.file_name().to_string_lossy().ends_with(".json") {
            continue;
        }
        let parsed = tokio::fs::read_to_string(&path)
            .await
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
        let allowed = parsed.as_ref().is_some_and(|val| {
            let project_id = if val.get("projectId").is_some() {
                val.get("projectId").and_then(|v| v.as_str())
            } else {
                val.get("projectScope")
                    .and_then(|v| v.as_str())
                    .filter(|s| *s != "default")
            };
            is_allowed(project_id)
        });
        if !allowed {
            let _ = tokio::fs::remove_file(&path).await;
        }
    }
}

/// Canonical UDIDs of physical iOS devices with an open thread session. Mirrors Android's
/// `has_active_or_pending_session_for` guard: a session, not just a mounted stream view,
/// keeps the device's tunnel and keep-awake alive.
fn session_protected_physical_ios(inner: &DeviceServiceInner) -> std::collections::HashSet<String> {
    inner
        .state
        .sessions
        .iter()
        .filter(|s| s.platform == DevicePlatform::Ios)
        .filter(|s| {
            inner
                .physical_ios_devices
                .iter()
                .any(|d| d.host_id == s.host_id && d.id.eq_ignore_ascii_case(&s.device_id))
        })
        .map(|s| s.device_id.to_ascii_uppercase())
        .collect()
}

/// Resolves an Android AVD name (e.g. `"goat-dev"`) to its active ADB emulator serial
/// (e.g. `"emulator-5554"`) when an alias is recorded or a unique booted non-physical
/// Android emulator carries that AVD name (AND-01). Refuses resolution when multiple booted
/// emulators share the same name so an ambiguous AVD name can never silently route to one.
fn resolve_device_alias_locked(
    inner: &DeviceServiceInner,
    host_id: &str,
    device_id: &str,
) -> String {
    if inner
        .state
        .devices
        .iter()
        .any(|d| d.host_id == host_id && d.id == device_id)
    {
        return device_id.to_owned();
    }
    let mut name_matches = inner.state.devices.iter().filter(|d| {
        d.host_id == host_id
            && d.platform == DevicePlatform::Android
            && !d.physical
            && d.booted
            && d.name == device_id
    });
    let first_match = name_matches.next();
    if name_matches.next().is_some() {
        return device_id.to_owned();
    }
    if let Some(serial) = inner
        .android_avd_aliases
        .get(&(host_id.to_owned(), device_id.to_owned()))
        && (inner
            .state
            .devices
            .iter()
            .any(|d| d.host_id == host_id && d.id == *serial && d.booted)
            || inner
                .state
                .sessions
                .iter()
                .any(|s| s.host_id == host_id && s.device_id == *serial))
    {
        return serial.clone();
    }
    if let Some(only) = first_match {
        return only.id.clone();
    }
    device_id.to_owned()
}

/// A physical Android phone on a USB transport. The hub's rows carry no transport, so it is read from the
/// serial as adb discovery does ([android_adb::is_usb_serial]); Wi-Fi transports are never automatic.
fn is_usb_android_phone(d: &DeviceSummary) -> bool {
    d.platform == DevicePlatform::Android
        && d.physical
        && d.transport.as_deref().map_or_else(
            || android_adb::is_usb_serial(&d.id),
            |transport| transport == "usb",
        )
}

/// A person's Android revoke still waits for its phone's identity: no automatic Android grant meanwhile.
fn android_identity_fenced(cfg: &PersistedDeviceConfig) -> bool {
    cfg.physical_control_revoked
        .iter()
        .any(|k| k.starts_with(ANDROID_UNIDENTIFIED_PREFIX))
}

/// The persisted keys a person's Android control change applies to: the serial itself and, for an mDNS
/// Wireless debugging name, the USB serial it derives from.
fn android_control_keys(serial: &str) -> Vec<String> {
    let mut keys = vec![android_control_key(serial)];
    if let Some(usb) = serial
        .strip_suffix("._adb-tls-connect._tcp")
        .and_then(|s| s.strip_prefix("adb-"))
        .and_then(|s| s.rsplit_once('-'))
        .map(|(usb, _)| usb)
        .filter(|usb| !usb.is_empty())
    {
        keys.push(android_control_key(usb));
    }
    keys
}

/// Publishes each physical Android phone's operator control grant as `allow_control`:
/// `Some(true)` when granted, otherwise `Some(false)` (read-only). Discovery rebuilds rows with
/// `None`, so every publish runs this to keep the access policy fail-closed.
fn overlay_android_control(
    next: &mut DeviceServiceState,
    grants: &HashMap<(String, String), Option<String>>,
) {
    for d in &mut next.devices {
        if d.platform == DevicePlatform::Android && d.physical {
            d.allow_control = Some(grants.contains_key(&(d.host_id.clone(), d.id.clone())));
        }
    }
}

/// Drops every physical Android control grant and publishes read-only on the current rows at once
/// (device support off, shutdown).
fn clear_android_control_grants_locked(inner: &mut DeviceServiceInner) {
    inner.android_control_grants.clear();
    inner.android_control_generation = inner.android_control_generation.wrapping_add(1);
    overlay_android_control(&mut inner.state, &inner.android_control_grants);
}

/// Drops the control grant of `serial` on `host` and of every other grant on that host not proven
/// to be a different phone, all under one lock so no alias stays usable while the revoke runs. Two
/// grants are proven different only when both carry a hardware serial and they differ; serials that
/// derive from each other (USB serial and its mDNS name) are always the same phone. With no
/// recorded identity for `serial` every other grant on the host goes, which may revoke more than the
/// operator meant but never leaves a second transport of the same phone in control. Returns the
/// serials whose grant was dropped.
fn revoke_android_grants_locked(
    inner: &mut DeviceServiceInner,
    host: &str,
    serial: &str,
) -> Vec<String> {
    let target_hw = inner
        .android_control_grants
        .get(&(host.to_owned(), serial.to_owned()))
        .cloned()
        .flatten();
    inner.android_control_generation = inner.android_control_generation.wrapping_add(1);
    let mut revoked = Vec::new();
    inner.android_control_grants.retain(|(h, s), hw| {
        if h != host {
            return true;
        }
        let proven_other = s != serial
            && !android_serial_alias(s, serial)
            && matches!((&target_hw, hw.as_deref()), (Some(t), Some(o)) if t != o);
        if !proven_other {
            revoked.push(s.clone());
        }
        proven_other
    });
    revoked
}

/// Whether two adb serials name the same physical Android phone, judged from the serials alone: a
/// USB serial `X` and its mDNS Wireless debugging name `adb-X-<suffix>._adb-tls-connect._tcp`.
/// `ip:port` transports need adb's hardware serial instead
/// ([`DeviceService::revoke_physical_android_hardware_aliases`]).
fn android_serial_alias(a: &str, b: &str) -> bool {
    fn mdns_usb(serial: &str) -> Option<&str> {
        serial
            .strip_suffix("._adb-tls-connect._tcp")
            .and_then(|s| s.strip_prefix("adb-"))
            .and_then(|s| s.rsplit_once('-'))
            .map(|(usb, _)| usb)
            .filter(|usb| !usb.is_empty())
    }
    a != b && (mdns_usb(a) == Some(b) || mdns_usb(b) == Some(a))
}

/// Keep operator-paused devices (physical Android, iOS Simulator, Android Emulator) visible
/// across discovery refreshes, which rebuild device summaries from adb/hub output without a pause flag.
fn overlay_paused_devices(
    next: &mut DeviceServiceState,
    paused: &std::collections::HashSet<(String, String)>,
) {
    if paused.is_empty() {
        return;
    }
    for d in &mut next.devices {
        if !(d.platform == DevicePlatform::Ios && d.physical)
            && paused.contains(&(d.host_id.clone(), d.id.clone()))
        {
            d.paused = Some(true);
        }
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "android_control_tests.rs"]
mod android_control_tests;

#[cfg(test)]
#[path = "physical_control_tests.rs"]
mod physical_control_tests;

/// Whether a usbmuxd `ListDevices` XML plist response contains an attached physical iOS device.
pub(crate) fn parse_usbmuxd_list_has_devices(xml: &str) -> bool {
    xml.split_once("<key>DeviceList</key>")
        .and_then(|(_, tail)| tail.trim_start().strip_prefix("<array>"))
        .and_then(|tail| tail.split_once("</array>"))
        .is_some_and(|(array, _)| array.contains("<dict>"))
}

async fn has_attached_usb_ios_devices() -> bool {
    usbmuxd_attached_ios_devices().await == Some(true)
}

/// Whether usbmuxd lists an attached iPhone, or `None` when usbmuxd cannot be reached.
pub(crate) async fn usbmuxd_attached_ios_devices() -> Option<bool> {
    usbmuxd_list_xml()
        .await
        .map(|xml| parse_usbmuxd_list_has_devices(&xml))
}

/// Raw usbmuxd `ListDevices` plist (300 ms bound), or None when usbmuxd is not reachable.
async fn usbmuxd_list_xml() -> Option<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    tokio::time::timeout(Duration::from_millis(300), async {
        #[cfg(unix)]
        let mut stream = tokio::net::UnixStream::connect("/var/run/usbmuxd")
            .await
            .ok()?;
        #[cfg(windows)]
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", 27015))
            .await
            .ok()?;
        const REQUEST: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>MessageType</key><string>ListDevices</string><key>ClientVersionString</key><string>GOAT</string><key>ProgName</key><string>GOAT</string></dict></plist>";
        let len = (16 + REQUEST.len()) as u32;
        for word in [len, 1, 8, 1] {
            stream.write_all(&word.to_le_bytes()).await.ok()?;
        }
        stream.write_all(REQUEST.as_bytes()).await.ok()?;
        let mut header = [0u8; 16];
        stream.read_exact(&mut header).await.ok()?;
        let len = u32::from_le_bytes(header[..4].try_into().ok()?) as usize;
        if !(16..=1024 * 1024 + 16).contains(&len) {
            return None;
        }
        let mut body = vec![0; len - 16];
        stream.read_exact(&mut body).await.ok()?;
        String::from_utf8(body).ok()
    })
    .await
    .ok()
    .flatten()
}

/// `SerialNumber` values in a usbmuxd `ListDevices` plist.
pub(crate) fn parse_usbmuxd_serials(xml: &str) -> std::collections::BTreeSet<String> {
    xml.split("<key>SerialNumber</key>")
        .skip(1)
        .filter_map(|tail| {
            let value = tail.trim_start().strip_prefix("<string>")?;
            Some(value.split_once("</string>")?.0.trim().to_owned())
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// `serial:state` for every device the running adb server knows, asked over its socket
/// (`host:devices`). Never spawns `adb`, so the watcher cannot start an adb server.
async fn adb_server_devices() -> std::collections::BTreeSet<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listed = tokio::time::timeout(Duration::from_millis(500), async {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", 5037))
            .await
            .ok()?;
        stream.write_all(b"000chost:devices").await.ok()?;
        let mut status = [0u8; 4];
        stream.read_exact(&mut status).await.ok()?;
        if &status != b"OKAY" {
            return None;
        }
        let mut len_hex = [0u8; 4];
        stream.read_exact(&mut len_hex).await.ok()?;
        let len = usize::from_str_radix(std::str::from_utf8(&len_hex).ok()?, 16).ok()?;
        let mut body = vec![0; len.min(64 * 1024)];
        stream.read_exact(&mut body).await.ok()?;
        String::from_utf8(body).ok()
    })
    .await
    .ok()
    .flatten();
    listed.map_or_else(Default::default, |text| parse_adb_presence(&text))
}

pub(crate) fn parse_adb_presence(text: &str) -> std::collections::BTreeSet<String> {
    android_adb::parse_adb_devices_l(text)
        .into_iter()
        .map(|e| format!("{}:{:?}", e.serial, e.state))
        .collect()
}

#[cfg_attr(test, allow(dead_code))]
async fn probe_device_presence() -> DevicePresence {
    let (ios, adb) = tokio::join!(
        async {
            usbmuxd_list_xml()
                .await
                .map(|xml| parse_usbmuxd_serials(&xml))
                .unwrap_or_default()
        },
        adb_server_devices()
    );
    DevicePresence { ios, adb }
}
