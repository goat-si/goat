//! Physical iOS service and protocol primitives.

mod agent_apps;
mod backend;
mod control;
mod discovery;
mod error;
pub mod hevc;
pub mod idle;
mod lifecycle;
#[cfg(feature = "native-rust-ios")]
pub mod native_backend;
#[cfg(feature = "native-rust-ios")]
mod native_backend_map;
#[cfg(feature = "native-rust-ios")]
mod native_backend_media;
#[cfg(all(test, feature = "native-rust-ios"))]
mod native_backend_tests;
#[cfg(feature = "native-rust-ios")]
mod native_backend_uds;
#[cfg(feature = "native-rust-ios")]
mod native_daemon;
#[cfg(all(test, unix, feature = "native-rust-ios"))]
mod native_daemon_tests;
#[cfg(feature = "native-rust-ios")]
mod native_input;
pub mod phone_use;
pub mod protocol;
mod revocation;
mod screenshot_flight;
#[cfg(feature = "native-rust-ios")]
mod service_lease;
pub mod sidecar;
mod stream_end;
pub mod stream_proxy;
mod tailnet;
#[cfg(test)]
mod tailnet_tests;
#[cfg(test)]
mod tests;

pub use backend::*;
use control::ActiveLiveTouch;
use error::HEVC_UNAVAILABLE;
pub use error::{PhysicalIosError, PhysicalIosRecovery};
pub use hevc::*;
pub use idle::*;
#[cfg(feature = "native-rust-ios")]
pub use native_backend::NativeRustIosBackend;
#[cfg(feature = "native-rust-ios")]
pub use native_daemon::{DaemonConfig, NativeDaemon};
pub use phone_use::*;
pub use protocol::*;
pub use revocation::Revocations;
pub use sidecar::*;
pub use stream_proxy::*;
pub use tailnet::{PairWifiRequest, TailnetGate, VerifiedWifiHost};

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use goat2_host_kit::locked::Locked as _;
use tokio::sync::{Mutex, RwLock, watch};

/// Whether the pure-Rust [`NativeRustIosBackend`] serves physical iPhones (it needs the
/// `native-rust-ios` feature, on by default).
///
/// It is the runtime default on Unix hosts with a pinned agent-iphone release. `GOAT2_LEGACY_PYTHON_IOS=1` or
/// `GOAT2_NATIVE_RUST_IOS=0` selects the Python sidecar instead; Windows keeps the Python sidecar
/// unless `GOAT2_NATIVE_RUST_IOS=1` (agent-iphone's daemon speaks a Unix socket), and so does any
/// Unix host without a pinned agent-iphone release (for example an Intel Mac).
pub fn native_rust_ios_enabled() -> bool {
    #[cfg(feature = "native-rust-ios")]
    {
        native_rust_ios_selected(
            std::env::var(NATIVE_RUST_IOS_ENV).ok().as_deref(),
            std::env::var(LEGACY_PYTHON_IOS_ENV).ok().as_deref(),
            cfg!(unix) && goat2_phone::TargetPlatform::current().is_some(),
        )
    }
    #[cfg(not(feature = "native-rust-ios"))]
    {
        false
    }
}

/// `1` forces the native backend, `0` forces the Python sidecar.
pub const NATIVE_RUST_IOS_ENV: &str = "GOAT2_NATIVE_RUST_IOS";
/// `1` selects the Python sidecar (wins over [`NATIVE_RUST_IOS_ENV`]).
pub const LEGACY_PYTHON_IOS_ENV: &str = "GOAT2_LEGACY_PYTHON_IOS";

#[cfg(feature = "native-rust-ios")]
pub(crate) fn native_rust_ios_selected(
    native: Option<&str>,
    legacy_python: Option<&str>,
    unix_host: bool,
) -> bool {
    if legacy_python.map(str::trim) == Some("1") {
        return false;
    }
    match native.map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => unix_host,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DevicePolicy {
    pub allow_control: bool,
    pub paused: bool,
    /// The control came from the USB default (not a person's Enable): it ends when the device leaves
    /// USB and comes back when it returns on USB, unless a person changed it meanwhile.
    pub auto_usb: bool,
    /// How often the device was paused, so that a resume under way notices a new pause.
    pub pauses: u64,
}

/// Whether a physical iPhone or iPad on USB gets agent control without a person's grant (its UDID).
pub type UsbControlDefault = Arc<dyn Fn(&str) -> bool + Send + Sync>;

#[derive(Clone, Copy)]
struct ControlGuard<'a> {
    owner: &'a str,
    start_agent_epoch: u64,
    start_epoch: u64,
    source: InputSource,
    control_lease_id: Option<&'a str>,
    now: Instant,
}

pub struct PhysicalIosService {
    backend: Arc<dyn PhysicalIosBackend>,
    policies: StdMutex<HashMap<String, DevicePolicy>>,
    usb_control_default: StdMutex<Option<UsbControlDefault>>,
    wifi_hosts: StdMutex<BoundedWifiHosts>,
    tailnet: TailnetGate,
    /// Per device, how often a person turned its tailnet address off.
    tailnet_turned_off: StdMutex<HashMap<String, u64>>,
    control_epochs: StdMutex<HashMap<String, u64>>,
    locks: StdMutex<HashMap<String, Arc<Mutex<()>>>>,
    screenshot_locks: StdMutex<HashMap<String, Arc<Mutex<()>>>>,
    screenshots: screenshot_flight::ScreenshotFlights,
    operator_screenshots: screenshot_flight::ScreenshotFlights,
    idle: IdleReclaimer,
    leases: StdMutex<ControlLockTable>,
    observations: StdMutex<HashMap<String, ObserveResult>>,
    active_live_touches: StdMutex<HashMap<(String, u8), ActiveLiveTouch>>,
    extra_blocked: Vec<String>,
    block_sensitive_apps: AtomicBool,
    protected_apps: std::sync::RwLock<goat2_contracts::PhoneProtectedApps>,
    revocations: revocation::RevocationHub,
    /// Complete listings in a row each known device has been missing from.
    missing_listings: StdMutex<HashMap<String, u8>>,
    /// Devices whose control ended here but whose sidecar has not confirmed it yet.
    pending_revokes: StdMutex<std::collections::HashSet<String>>,
    agent_revocation_epoch: AtomicU64,
    shutting_down: AtomicBool,
    last_list_activity: StdMutex<Option<Instant>>,
    list_idle_close_after: Duration,
    has_device_activity: AtomicBool,
    activity_gate: RwLock<()>,
}

impl PhysicalIosService {
    pub fn new(backend: Arc<dyn PhysicalIosBackend>) -> Self {
        Self::with_config(backend, IdleReclaimConfig::default(), vec![])
    }

    pub fn with_config(
        backend: Arc<dyn PhysicalIosBackend>,
        config: IdleReclaimConfig,
        extra_blocked: Vec<String>,
    ) -> Self {
        let list_idle_close_after = config.tunnel_close_after;
        Self {
            backend,
            policies: StdMutex::new(HashMap::new()),
            usb_control_default: StdMutex::new(None),
            wifi_hosts: StdMutex::new(BoundedWifiHosts::default()),
            tailnet: TailnetGate::default(),
            tailnet_turned_off: StdMutex::default(),
            control_epochs: StdMutex::new(HashMap::new()),
            locks: StdMutex::new(HashMap::new()),
            screenshot_locks: StdMutex::new(HashMap::new()),
            screenshots: screenshot_flight::ScreenshotFlights::default(),
            operator_screenshots: screenshot_flight::ScreenshotFlights::default(),
            idle: IdleReclaimer::new(config),
            leases: StdMutex::new(ControlLockTable::default()),
            observations: StdMutex::new(HashMap::new()),
            active_live_touches: StdMutex::new(HashMap::new()),
            extra_blocked,
            block_sensitive_apps: AtomicBool::new(false),
            protected_apps: Default::default(),
            revocations: revocation::RevocationHub::new(),
            missing_listings: StdMutex::new(HashMap::new()),
            pending_revokes: StdMutex::new(std::collections::HashSet::new()),
            agent_revocation_epoch: AtomicU64::new(0),
            shutting_down: AtomicBool::new(false),
            last_list_activity: StdMutex::new(None),
            list_idle_close_after,
            has_device_activity: AtomicBool::new(false),
            activity_gate: RwLock::new(()),
        }
    }

    fn lock(&self, id: &str) -> Arc<Mutex<()>> {
        self.locks.locked().entry(id.into()).or_default().clone()
    }

    fn screenshot_lock(&self, id: &str) -> Arc<Mutex<()>> {
        self.screenshot_locks
            .locked()
            .entry(id.into())
            .or_default()
            .clone()
    }

    fn ensure(&self, id: &str, control: bool) -> Result<(), PhysicalIosError> {
        self.ensure_for(id, control, InputSource::Agent)
    }

    fn ensure_for(
        &self,
        id: &str,
        control: bool,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(PhysicalIosError::SidecarUnavailable("shutting down".into()));
        }
        let p = self.device_policy(id);
        if p.paused || (source == InputSource::Agent && self.backend.is_privacy_curtain_active(id))
        {
            return Err(PhysicalIosError::DevicePaused);
        }
        if control && !p.allow_control {
            return Err(PhysicalIosError::ControlDisabled);
        }
        Ok(())
    }

    fn paused_or_control_disabled(&self, id: &str) -> PhysicalIosError {
        if self.device_policy(id).paused {
            PhysicalIosError::DevicePaused
        } else {
            PhysicalIosError::ControlDisabled
        }
    }

    fn ensure_control_epoch(&self, id: &str, expected: u64) -> Result<(), PhysicalIosError> {
        if self.control_epoch(id) != expected {
            return Err(self.paused_or_control_disabled(id));
        }
        Ok(())
    }

    fn verify_control_guard(
        &self,
        id: &str,
        guard: ControlGuard<'_>,
    ) -> Result<(), PhysicalIosError> {
        self.ensure_agent_not_revoked(guard.owner, guard.start_agent_epoch)?;
        self.ensure_control_epoch(id, guard.start_epoch)?;
        self.ensure_for(id, true, guard.source)?;
        self.leases
            .locked()
            .verify_holder_at(id, guard.owner, guard.control_lease_id, guard.now)
    }

    fn control_epoch(&self, id: &str) -> u64 {
        self.control_epochs.locked().get(id).copied().unwrap_or(0)
    }

    fn bump_control_epoch(&self, id: &str) -> u64 {
        let mut epochs = self.control_epochs.locked();
        let entry = epochs.entry(id.into()).or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }

    fn revoke(&self) {
        self.revocations.revoke_all();
    }

    fn revoke_device(&self, id: &str) {
        self.revocations.revoke_device(id);
    }

    fn clear_active_live_touches_for_device(&self, id: &str) {
        self.active_live_touches
            .locked()
            .retain(|(udid, _), _| udid != id);
    }

    fn clear_all_active_live_touches(&self) {
        self.active_live_touches.locked().clear();
    }

    pub(crate) fn revoke_sessions(&self) {
        self.revoke();
    }

    pub(crate) fn agent_revocation_epoch(&self) -> u64 {
        self.agent_revocation_epoch.load(Ordering::Acquire)
    }

    pub(crate) async fn revoke_agent_sessions_and_fence(&self) {
        let fenced: Vec<(String, u64)> = {
            let mut leases = self.leases.locked();
            self.agent_revocation_epoch.fetch_add(1, Ordering::AcqRel);
            self.clear_all_active_live_touches();
            self.revoke();
            let mut ids = std::collections::BTreeSet::new();
            ids.extend(self.policies.locked().keys().cloned());
            ids.extend(self.control_epochs.locked().keys().cloned());
            ids.extend(self.locks.locked().keys().cloned());
            ids.into_iter()
                .map(|udid| {
                    let epoch = self.bump_control_epoch(&udid);
                    leases.revoke_udid(&udid);
                    (udid, epoch)
                })
                .collect()
        };
        futures_util::future::join_all(
            fenced
                .iter()
                .map(|(udid, epoch)| self.backend.revoke_control(udid, *epoch)),
        )
        .await;
    }

    pub(crate) fn ensure_agent_not_revoked(
        &self,
        owner: &str,
        epoch: u64,
    ) -> Result<(), PhysicalIosError> {
        if owner != "operator" && self.agent_revocation_epoch.load(Ordering::Acquire) != epoch {
            return Err(PhysicalIosError::Unauthorized);
        }
        Ok(())
    }

    fn ensure_running(&self) -> Result<(), PhysicalIosError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(PhysicalIosError::SidecarUnavailable("shutting down".into()));
        }
        Ok(())
    }

    pub fn subscribe_revocations(&self) -> watch::Receiver<u64> {
        self.revocations.subscribe_all()
    }

    /// Signals that end this device's sockets: its own (pause, control off, unplug) and the
    /// service-wide ones. `id` must be canonical (`validate_udid`).
    pub fn subscribe_device_revocations(&self, id: &str) -> Revocations {
        self.revocations.subscribe(id)
    }

    pub fn block_sensitive_apps(&self) -> bool {
        self.block_sensitive_apps.load(Ordering::Acquire)
    }

    pub fn set_block_sensitive_apps(&self, enabled: bool) {
        self.block_sensitive_apps.store(enabled, Ordering::Release);
        self.clear_all_active_live_touches();
        self.backend.set_block_sensitive_apps(enabled);
    }

    /// Sets who decides whether a USB device gets agent control on discovery (the device service: on
    /// unless a person revoked it). Without it every device starts read-only, as before.
    pub fn set_usb_control_default(&self, decide: UsbControlDefault) {
        *self.usb_control_default.locked() = Some(decide);
    }

    pub fn device_policy(&self, id: &str) -> DevicePolicy {
        self.policies.locked().get(id).copied().unwrap_or_default()
    }
}
