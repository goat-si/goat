//! Local iOS Simulator device subsystem (`DeviceService` orchestration & config persistence).
//!
//! Port of GOAT 1 `DeviceService.ts` (`916b5ccc1b2`). Re-exports all wire types from `types.rs`.

pub mod agent;
pub mod android_adb;
#[cfg(feature = "native-rust-ios")]
mod android_bridge_client;
#[cfg(feature = "native-rust-ios")]
mod android_bridge_driver;
#[cfg(feature = "native-rust-ios")]
mod android_bridge_http;
#[cfg(feature = "native-rust-ios")]
mod android_bridge_pairing;
#[cfg(feature = "native-rust-ios")]
mod android_bridge_protocol;
#[cfg(feature = "native-rust-ios")]
mod android_bridge_replies;
#[cfg(feature = "native-rust-ios")]
mod android_bridge_session;
mod android_keep_awake;
mod android_routes;
pub mod android_tools;
pub mod emulator_disk_cleaner;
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
mod emulator_port;
mod hub_human_input;
mod hub_proxy;
mod hub_routes;
mod local_host_proc;
#[cfg(test)]
pub(crate) mod log_capture;
mod media_tickets;
mod mjpeg;
mod phone_relay;
#[cfg(feature = "native-rust-ios")]
mod phone_tools;
#[cfg(test)]
mod physical_ios_wiring_tests;
#[cfg(test)]
mod proxy_tests;
mod remote_phone;
#[cfg(test)]
mod resilience_tests;
#[cfg(test)]
mod seam_tests;
mod serve_emu_idle;
mod settings_remote;
#[cfg(all(test, unix))]
mod test_exec;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod types;
pub(crate) mod warn_limit;

// `DeviceService` methods, one `impl` block per theme; each part reaches the fields, imports and
// helpers of this module through `use super::*`.
mod service_absence;
#[cfg(feature = "native-rust-ios")]
mod service_android_bridge;
mod service_build;
mod service_control;
mod service_emulator_identity;
mod service_hub_restart;
mod service_ops;
mod service_phone_guards;
mod service_physical_ios;
mod service_reconnect;
mod service_sessions;
mod service_state;

pub use agent::physical_ios_recovery_hint;
#[cfg(feature = "native-rust-ios")]
pub use android_bridge_client::{
    BridgeError, FrameSink, FrameStream, line_frames, websocket_frames,
};
#[cfg(feature = "native-rust-ios")]
pub use android_bridge_http::accept_android_bridge;
#[cfg(feature = "native-rust-ios")]
pub use android_bridge_pairing::{
    ANDROID_BRIDGE_PATH, AcceptedAndroidBridge, AndroidBridgeInvite, AndroidBridgePeer,
    UpgradeProof,
};
#[cfg(feature = "native-rust-ios")]
pub use android_bridge_protocol::{BridgeNotification, BridgeText, ReplyStatus};
#[cfg(feature = "native-rust-ios")]
pub use android_bridge_session::AndroidNotificationReply;
pub use phone_relay::{AndroidAdbProbe, AndroidRead};
#[cfg(feature = "native-rust-ios")]
pub use phone_tools::HostPhoneTools;
#[cfg(feature = "native-rust-ios")]
pub use service_android_bridge::ANDROID_BRIDGE_TRANSPORT;
#[cfg(feature = "native-rust-ios")]
use service_android_bridge::BridgeResume;
/// Never made: without the phone engine there are no companion phones.
#[cfg(not(feature = "native-rust-ios"))]
type BridgeResume = std::convert::Infallible;
pub use settings_remote::PhysicalIosListError;
pub use types::*;

pub const PHYSICAL_IOS_DEVICE_HOST_ID: &str = "physical-ios";

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, RwLock as StdRwLock};
use std::time::{Duration, Instant};
use tokio::{sync::Mutex as AsyncMutex, sync::broadcast, sync::watch, task::AbortHandle};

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
/// streams) and for the Android emulators and iOS Simulators GOAT booted (`emulator_idle`,
/// `None` = never). Physical devices and emulators or simulators GOAT did not boot are never shut
/// down automatically.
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
    /// The AVD each open emulator session was opened on (see [service_emulator_identity]).
    emulator_session_avds: HashMap<service_emulator_identity::EmulatorSessionKey, String>,
    /// Sessions a listing removed because another AVD took over their serial; the next
    /// [DeviceService::settle_android_grants] ends their control.
    replaced_emulator_sessions: Vec<DeviceSession>,
    /// Bumped by every Android control revoke (operator, adb disconnect, device support off,
    /// shutdown). A grant that read the phone's identity before a revoke landed is refused, so an
    /// in-flight grant can never undo a revoke that already returned.
    android_control_generation: u64,
    /// Android serials whose grant discovery dropped (unplugged, or moved from USB to Wi-Fi): the phone
    /// engine's control of them is ended by the next [DeviceService::settle_android_grants].
    pending_android_revokes: Vec<String>,
    /// The connected Android companion phones. They are in no adb or hub listing.
    #[cfg(feature = "native-rust-ios")]
    android_bridge_rows: Vec<DeviceSummary>,
    /// Phones and emulators with an open session that the last complete listings did not show
    /// (service_absence.rs), keyed by `(host_id, upper-case device id)`.
    missing_devices: HashMap<(String, String), service_absence::Absence>,
    /// When each physical Android phone that is no longer listed left the listing (service_reconnect.rs), keyed by
    /// `(host_id, serial)`.
    left_android_phones: HashMap<(String, String), Instant>,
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
    /// Releases `thread_id`'s `screen-cell:<thread_id>` control lease on `device_id` if held
    /// (called on `device.close` and thread shutdown; never touches another owner's lease).
    async fn release_thread_control(&self, _device_id: &str, _thread_id: &str) {}
    /// Propagates an operator pause to the phone engine (recording `PauseSource::Operator`
    /// without spawning an idle sidecar, and fencing any active sidecar/local device epoch) (#6793).
    async fn pause_device(&self, _device_id: &str) {}
    /// Clears only ephemeral transition pause state (never operator pause, human takeover, or
    /// emergency stop) after an emulator/simulator session closes or shuts down (#6793).
    async fn clear_ephemeral_pause(&self, _device_id: &str) {}
    /// Why `device_id` is paused: `operator`, `human_takeover`, `emergency_stop`,
    /// `sidecar_transition` or `unknown`.
    fn pause_source(&self, _device_id: &str) -> Option<&'static str> {
        None
    }
    /// Ends the pause of an emulator or simulator that works, when no person is known to have paused
    /// it. True when it ended. `may_start` allows starting the sidecar for it.
    async fn recover_transition_pause(&self, _device_id: &str, _may_start: bool) -> bool {
        false
    }
    /// The control epoch `thread_id` holds on a companion phone, when the phone engine would let that
    /// thread act on it right now. For host operations that are not phone commands.
    async fn admit_control(&self, _device_id: &str, _thread_id: &str) -> Result<u64, &'static str> {
        Err("phone_engine_unavailable")
    }
}

/// Receives a person's tap (`false`) or typing (`true`) on a device from a live preview, so the
/// phone engine yields agent mutations there; returns true when that opened a new yield episode.
pub type HumanInputSink = Arc<dyn Fn(&str, bool) -> bool + Send + Sync>;

/// Central Stage 1 local iOS Simulator device service.
pub struct DeviceService {
    /// Builds the physical iOS service on first use; tests swap it (`set_physical_ios_factory_for_test`).
    physical_ios_factory: StdRwLock<PhysicalIosFactory>,
    physical_ios_injected: bool,
    #[cfg(feature = "native-rust-ios")]
    shared_phone_daemon: Option<Arc<crate::physical_ios::NativeDaemon>>,
    allow_usbmuxd_auto_poll: std::sync::atomic::AtomicBool,
    phone_guards: service_phone_guards::PhoneGuardState,
    #[cfg(feature = "native-rust-ios")]
    android_bridges: service_android_bridge::AndroidBridges,
    data_dir: PathBuf,
    local_host_base_url: StdMutex<Option<String>>,
    ui_token: String,
    host: Arc<dyn DeviceHost>,
    lifecycle_lock: AsyncMutex<()>,
    hub_restart: service_hub_restart::HubRestartCooldown,
    /// Rate limit of the hub proxy's failure warnings.
    hub_warnings: warn_limit::WarnLimiter,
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
    simulator_probe: StdMutex<SimulatorProbe>,
    /// Waits between two looks at adb while a phone reconnects (service_reconnect.rs).
    reconnect_pause: StdMutex<service_reconnect::ReconnectPause>,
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
    /// Opt-in unused Simulator and emulator cleaner ([DeviceService::clean_unused_devices]);
    /// unit tests get one whose tools all refuse, and tests inject fakes.
    unused_device_cleaner: StdRwLock<Arc<emulator_disk_cleaner::UnusedDeviceCleaner>>,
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

/// The ids of the simulators running now; None when that could not be read.
pub(crate) type SimulatorProbe = Arc<
    dyn Fn() -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Option<std::collections::BTreeSet<String>>> + Send,
            >,
        > + Send
        + Sync,
>;

/// How often the presence watcher looks for attached/detached phones while a client listens or a
/// device session is open.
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

/// Every file name a session's credentials can have: the current one, then the one earlier builds
/// used.
fn physical_ios_agent_config_paths(
    data_dir: &Path,
    thread_id: &str,
    host: &str,
    udid: &str,
) -> [PathBuf; 2] {
    let legacy = agent::legacy_agent_device_session(thread_id, host, udid);
    [
        physical_ios_agent_config_path(data_dir, thread_id, host, udid),
        physical_ios_agent_configs_dir(data_dir).join(format!("physical-ios-{legacy}.json")),
    ]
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
        // A companion phone's grant has its own switch and never goes with an adb phone's.
        if h != host || is_companion_phone(s) {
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

/// Whether the id is an Android companion phone's, which has no adb serial and no adb identity.
fn is_companion_phone(device_id: &str) -> bool {
    #[cfg(feature = "native-rust-ios")]
    return android_bridge_pairing::is_android_bridge_id(device_id);
    #[cfg(not(feature = "native-rust-ios"))]
    {
        let _ = device_id;
        false
    }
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

#[cfg(test)]
mod reconnect_tests;

#[cfg(test)]
mod session_absence_tests;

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
/// (`host:devices`) at the configured server ([android_env::adb_server_addr], #6553). Never spawns `adb`, so the
/// watcher cannot start an adb server.
async fn adb_server_devices() -> std::collections::BTreeSet<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Ok(addr) = android_env::adb_server_addr() else {
        return Default::default();
    };
    let listed = tokio::time::timeout(Duration::from_millis(500), async {
        let mut stream = tokio::net::TcpStream::connect(addr.as_str()).await.ok()?;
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
