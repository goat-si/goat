//! Pure-Rust physical iOS backend backed by [`goat2_phone::Goat2PhoneAdapter`].
//!
//! The runtime default on Unix hosts (see [`super::native_rust_ios_enabled`]). Production
//! instances supervise their own `agent-iphone serve` daemon ([`super::native_daemon`]) and attach
//! the adapter to its socket; live video is its loopback `/stream` WebSocket, live input its
//! `/input` WebSocket ([`super::native_input`]), and the newer UDS methods live in
//! [`super::native_backend_uds`].
//! Zero `idevice::*` wire types appear anywhere in this module.

mod backend;
mod discovery;
mod input;
mod observe;

use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex as StdMutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[cfg(test)]
use goat2_phone::LockStateReport;
use goat2_phone::{
    DeviceDescriptor, Goat2PhoneAdapter, Goat2PhoneConfig, PhoneDriver, SidecarConfig, SnapshotId,
};

use super::native_backend_map::{CachedViewport, classify_descriptor, map_phone_error};
use super::native_daemon::{DaemonConfig, DaemonWsEndpoint, NativeDaemon};
use super::native_input::DaemonInputChannels;
use super::service_lease::{self, Fences};
use super::{DeviceClass, PhysicalIosError};

#[cfg(test)]
pub(crate) struct TestObserveCapture {
    pub(crate) secure_screen_detected: bool,
    pub(crate) lock_state: LockStateReport,
    pub(crate) screenshot_png: Option<Vec<u8>>,
}

#[cfg(test)]
pub(super) type TestCaptureHook = Arc<dyn Fn(&str) -> TestObserveCapture + Send + Sync>;

#[derive(Default)]
struct NativeState {
    udid_map: HashMap<String, String>,
    viewports: HashMap<String, CachedViewport>,
    last_snapshots: HashMap<String, SnapshotId>,
    keep_awake: HashSet<String>,
    developer_mode_disabled: HashSet<String>,
    fingerprints: HashMap<String, super::native_backend_uds::ScreenFingerprint>,
    #[cfg(test)]
    test_observe_capture: Option<TestCaptureHook>,
}

/// Where the agent-iphone daemon's loopback WebSocket comes from.
pub(super) enum DaemonLink {
    /// Production: this backend's own supervised daemon.
    Supervised(Arc<NativeDaemon>),
    /// Tests: a fixed endpoint served by an in-process fake.
    #[cfg(all(test, unix))]
    Fixed(DaemonWsEndpoint),
}

/// Answers whether usbmuxd lists an attached iPhone (`None` when usbmuxd cannot be reached).
pub(super) type UsbmuxdProbe =
    fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send>>;

fn system_usbmuxd_probe()
-> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send>> {
    Box::pin(crate::device::usbmuxd_attached_ios_devices())
}

/// [`super::PhysicalIosBackend`] implementation backed by [`Goat2PhoneAdapter`].
///
/// Supports both the default `PhysicalIosDriver` (via [`Self::new`] / [`Self::with_config`])
/// and injected mock or contract [`PhoneDriver`] instances (via [`Self::from_adapter`] /
/// [`Self::with_driver`]) for deterministic host-handler and router tests.
pub struct NativeRustIosBackend {
    adapter: Arc<Goat2PhoneAdapter>,
    auto_discover: bool,
    direct_ios_driver: bool,
    /// The adapter talks to an agent-iphone daemon over UDS (supervised or attached), so the
    /// daemon-only methods (lock state, keep-awake, wait_auth, apps, pairing, video) are used.
    uds: bool,
    pub(super) link: Option<DaemonLink>,
    pub(super) input: Arc<DaemonInputChannels>,
    state: StdMutex<NativeState>,
    fences: Fences,
    block_sensitive_apps: AtomicBool,
    shutting_down: AtomicBool,
    obs_seq: AtomicU64,
    /// The real usbmuxd probe; tests swap in a fixed answer.
    usbmuxd_probe: UsbmuxdProbe,
}

impl Default for NativeRustIosBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeRustIosBackend {
    pub(super) fn build(
        adapter: Arc<Goat2PhoneAdapter>,
        auto_discover: bool,
        direct_ios_driver: bool,
        uds: bool,
        link: Option<DaemonLink>,
    ) -> Self {
        Self {
            adapter,
            auto_discover,
            direct_ios_driver,
            uds,
            link,
            input: Arc::new(DaemonInputChannels::default()),
            state: StdMutex::new(NativeState::default()),
            fences: Fences::default(),
            block_sensitive_apps: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
            obs_seq: AtomicU64::new(0),
            usbmuxd_probe: system_usbmuxd_probe,
        }
    }

    /// Answers the no-daemon listing gate from `probe` instead of the real usbmuxd. Unix only, like
    /// `native_daemon_tests`, its one caller (unused on Windows, which Windows cross-lint refuses).
    #[cfg(all(test, unix))]
    pub(super) fn with_usbmuxd_probe(mut self, probe: UsbmuxdProbe) -> Self {
        self.usbmuxd_probe = probe;
        self
    }

    pub fn new() -> Self {
        Self::with_config(Goat2PhoneConfig::default())
    }

    /// Production backend whose provisioning cache lives under `data_dir`
    /// (`<data_dir>/tools/agent-iphone/...`).
    pub fn with_data_dir(data_dir: std::path::PathBuf) -> Self {
        let mut config = Goat2PhoneConfig::default();
        config.sidecar.data_dir = Some(data_dir);
        Self::with_config(config)
    }

    /// Attaches to `config.sidecar`'s socket when it names an existing daemon; otherwise
    /// supervises a private daemon and attaches to that.
    pub fn with_config(mut config: Goat2PhoneConfig) -> Self {
        if config.sidecar.attach_existing_socket {
            return Self::build(
                Arc::new(Goat2PhoneAdapter::new(config)),
                true,
                true,
                true,
                None,
            );
        }
        let daemon = Arc::new(NativeDaemon::new(DaemonConfig::from_sidecar(
            &config.sidecar,
        )));
        config.privacy_curtain = Some(daemon.privacy_curtain());
        config.sidecar = SidecarConfig {
            socket_path: Some(daemon.socket_path().to_path_buf()),
            attach_existing_socket: true,
            ..config.sidecar
        };
        Self::build(
            Arc::new(Goat2PhoneAdapter::new(config)),
            true,
            true,
            true,
            Some(DaemonLink::Supervised(daemon)),
        )
    }

    pub fn from_adapter(adapter: Arc<Goat2PhoneAdapter>) -> Self {
        Self::build(adapter, false, false, false, None)
    }

    pub async fn with_driver(descriptor: DeviceDescriptor, driver: Arc<dyn PhoneDriver>) -> Self {
        let adapter = Arc::new(Goat2PhoneAdapter::new(Goat2PhoneConfig::default()));
        adapter.register_device_driver(descriptor, driver).await;
        Self::from_adapter(adapter)
    }

    pub fn adapter(&self) -> &Arc<Goat2PhoneAdapter> {
        &self.adapter
    }

    pub(super) fn update_fingerprint(
        &self,
        dev_id: &str,
        fp: super::native_backend_uds::ScreenFingerprint,
    ) -> Option<super::native_backend_uds::ScreenFingerprint> {
        self.lock_state().fingerprints.insert(dev_id.to_owned(), fp)
    }

    pub(crate) fn uses_daemon_uds(&self) -> bool {
        self.uds
    }

    pub(super) fn direct_ios_driver(&self) -> bool {
        self.direct_ios_driver
    }

    pub(super) fn mapped_device_id(&self, upper: &str) -> Option<String> {
        self.lock_state().udid_map.get(upper).cloned()
    }

    pub(super) fn cached_device_id(&self, udid: &str) -> String {
        self.mapped_device_id(&udid.to_ascii_uppercase())
            .unwrap_or_else(|| udid.to_owned())
    }

    pub(super) fn cached_device_ids(&self) -> Vec<String> {
        self.lock_state().udid_map.values().cloned().collect()
    }

    /// Ready to serve a request: not shutting down, and the supervised daemon (if any) running.
    pub(super) async fn ready(&self) -> Result<(), PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        if let Some(DaemonLink::Supervised(daemon)) = &self.link {
            daemon.ensure_running().await?;
        }
        Ok(())
    }

    /// `false` only when a supervised daemon is not running: cleanup then has nothing to undo
    /// and must not start one.
    pub(super) async fn daemon_alive(&self) -> bool {
        match &self.link {
            Some(DaemonLink::Supervised(daemon)) => daemon.current().await.is_some(),
            _ => true,
        }
    }

    pub(super) async fn ws_endpoint(&self) -> Result<Option<DaemonWsEndpoint>, PhysicalIosError> {
        match &self.link {
            Some(DaemonLink::Supervised(daemon)) => {
                self.ensure_not_shutting_down()?;
                daemon.ensure_running().await.map(Some)
            }
            #[cfg(all(test, unix))]
            Some(DaemonLink::Fixed(ep)) => Ok(Some(ep.clone())),
            None => Ok(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_observe_capture(&self, hook: Option<TestCaptureHook>) {
        self.lock_state().test_observe_capture = hook;
    }

    #[cfg(test)]
    pub(super) fn test_observe_capture_hook(&self) -> Option<TestCaptureHook> {
        self.lock_state().test_observe_capture.clone()
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, NativeState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn ensure_not_shutting_down(&self) -> Result<(), PhysicalIosError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(PhysicalIosError::SidecarUnavailable("shutting down".into()));
        }
        Ok(())
    }

    fn cache_descriptors(&self, devices: &[DeviceDescriptor]) {
        let mut st = self.lock_state();
        for desc in devices {
            st.udid_map
                .insert(desc.device_id.to_ascii_uppercase(), desc.device_id.clone());
            let class = classify_descriptor(desc);
            st.viewports.insert(
                desc.device_id.clone(),
                CachedViewport::for_class(class, desc.scale_factor),
            );
        }
    }

    pub(super) async fn resolve_device_id(&self, udid: &str) -> String {
        let upper = udid.to_ascii_uppercase();
        if let Some(found) = self.lock_state().udid_map.get(&upper).cloned() {
            return found;
        }
        let devices = self.adapter.list_devices().await;
        self.cache_descriptors(&devices);
        self.lock_state()
            .udid_map
            .get(&upper)
            .cloned()
            .unwrap_or_else(|| udid.to_owned())
    }

    /// A cached UDID survives a daemon restart. Refresh its video evidence once per
    /// stream negotiation, without adding a discovery RPC to each input or frame.
    pub(super) async fn resolve_stream_device_id(
        &self,
        udid: &str,
    ) -> Result<String, PhysicalIosError> {
        if !self.uds {
            return Ok(self.resolve_device_id(udid).await);
        }
        let devices = self
            .adapter
            .try_list_devices()
            .await
            .map_err(map_phone_error)?;
        self.cache_descriptors(&devices);
        Ok(devices
            .into_iter()
            .find(|d| d.device_id.eq_ignore_ascii_case(udid))
            .map_or_else(|| udid.to_owned(), |d| d.device_id))
    }

    pub(super) fn viewport_for(&self, dev_id: &str) -> CachedViewport {
        self.lock_state()
            .viewports
            .get(dev_id)
            .copied()
            .unwrap_or_else(|| CachedViewport::for_class(DeviceClass::Iphone, 3.0))
    }

    /// A control status read for `dev_id`: settles a service lease still owed a release (see
    /// [`service_lease::reconcile`]). `true` when `lock` reports a lease being released.
    pub(super) fn reconcile_service_lease(
        &self,
        dev_id: &str,
        lock: &goat2_phone::ControlLockState,
    ) -> bool {
        service_lease::reconcile(&self.adapter, &self.fences, dev_id, lock)
    }

    /// Service lease tasks still running (idle waits and release retries).
    #[cfg(all(test, unix))]
    pub(super) fn service_lease_tasks(&self) -> usize {
        Arc::strong_count(&self.fences) - 1
    }

    /// Curtain epoch to compare after a capture, or why pixels must not be taken now: the backend
    /// is shutting down (`sidecar_unavailable`) or a privacy curtain is up
    /// (`privacy_curtain_active`, retryable). Never `control_disabled`: control is a separate
    /// setting the person owns.
    pub(super) fn pixel_epoch(
        &self,
        dev_id: &str,
    ) -> Result<goat2_phone::CurtainEpoch, PhysicalIosError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(PhysicalIosError::SidecarUnavailable("shutting down".into()));
        }
        let snap = self.adapter.privacy_curtain().snapshot(dev_id);
        if snap.active {
            return Err(PhysicalIosError::PrivacyCurtainActive);
        }
        Ok(snap.epoch)
    }

    /// `true` when no curtain transition of this device or of all (raise, clear, or both) and no
    /// shutdown happened since [`Self::pixel_epoch`] returned `epoch`, so pixels captured meanwhile
    /// may be released. The snapshot is atomic with every curtain transition and is the release's
    /// linearization point; shutdown also raises the global curtain (`seal_shutdown`), so it moves
    /// the epoch.
    pub(super) fn pixels_still_allowed(
        &self,
        dev_id: &str,
        epoch: goat2_phone::CurtainEpoch,
    ) -> bool {
        let snap = self.adapter.privacy_curtain().snapshot(dev_id);
        !self.shutting_down.load(Ordering::Acquire) && !snap.active && snap.epoch == epoch
    }

    /// Why pixels captured since [`Self::pixel_epoch`] returned `epoch` may not be released:
    /// shutdown or a curtain still up, else a curtain transition during the capture (retryable).
    fn withheld_pixels_error(&self, dev_id: &str) -> PhysicalIosError {
        self.pixel_epoch(dev_id)
            .err()
            .unwrap_or(PhysicalIosError::PrivacyCurtainActive)
    }

    fn record_developer_mode(&self, udid: &str, enabled: bool) {
        let key = udid.to_ascii_uppercase();
        let mut st = self.lock_state();
        if enabled {
            st.developer_mode_disabled.remove(&key);
        } else {
            st.developer_mode_disabled.insert(key);
        }
    }

    fn is_developer_mode_disabled(&self, udid: &str) -> bool {
        self.lock_state()
            .developer_mode_disabled
            .contains(&udid.to_ascii_uppercase())
    }
}

/// A capability that needs the agent-iphone daemon, asked of an in-process driver backend.
pub(super) fn native_unavailable(what: &str) -> PhysicalIosError {
    PhysicalIosError::SidecarUnavailable(format!(
        "{what} needs the agent-iphone daemon, which this backend does not run"
    ))
}
