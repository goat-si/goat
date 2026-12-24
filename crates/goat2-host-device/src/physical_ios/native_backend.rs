//! Pure-Rust physical iOS backend backed by [`goat2_phone::Goat2PhoneAdapter`].
//!
//! The runtime default on Unix hosts (see [`super::native_rust_ios_enabled`]). Production
//! instances supervise their own `agent-iphone serve` daemon ([`super::native_daemon`]) and attach
//! the adapter to its socket; live video is its loopback `/stream` WebSocket, live input its
//! `/input` WebSocket ([`super::native_input`]), and the newer UDS methods live in
//! [`super::native_backend_uds`].
//! Zero `idevice::*` wire types appear anywhere in this module.

use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex as StdMutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use async_trait::async_trait;
use base64::Engine as _;
use goat2_phone::{
    CommandTarget, CommandVerdict, DeviceDescriptor, DigitizerEdge, Goat2PhoneAdapter,
    Goat2PhoneConfig, LiveInputEvent, LockStateReport, PhoneCommand, PhoneDriver, PhoneError,
    Platform, SidecarConfig, SnapshotId, SwipeMotion, SwipeRequest,
};
use serde_json::{Value, json};

use super::native_backend_map::{
    CachedViewport, classify_descriptor, descriptor_to_info, edge_swipe_request,
    elements_from_detail, lock_known_unlocked, map_live_effect, map_observe_receipt_error,
    map_phone_error, map_receipt_error, orientation_from_detail, to_live_input_event,
};
use super::native_daemon::{DaemonConfig, DaemonWsEndpoint, NativeDaemon};
use super::native_input::DaemonInputChannels;
use super::service_lease::{self, Fences, SERVICE_OWNER, ServiceInput};
use super::{
    DeviceClass, ForegroundState, InputSource, InstalledAppInfo, ObserveOptions, ObserveResult,
    Orientation, PairWifiResult, PhysicalDeviceInfo, PhysicalInputCommand, PhysicalIosBackend,
    PhysicalIosError, PhysicalLiveTouchEvent, ScreenGeometry, SidecarWsEndpoint,
    SpringBoardIconState, WaitAuthOptions, WaitAuthResult, WaitStableOptions, WaitStableResult,
    normalize_physical_button_name, normalize_physical_input_command, transform_hid_point,
    validate_bundle_id,
};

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

/// How long a physical coordinate tap holds the touch down before lifting it. iOS HID drops a
/// touch whose begin and end arrive back to back as a no-op; matches `PHONE_TAP_DWELL`.
const PHYSICAL_TAP_DWELL: std::time::Duration = std::time::Duration::from_millis(80);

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

/// [`PhysicalIosBackend`] implementation backed by [`Goat2PhoneAdapter`].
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

    /// One live input event: the daemon's `/input` WebSocket when there is one (the daemon has
    /// no UDS `live_input`), else the adapter (in-process drivers).
    async fn send_live(
        &self,
        dev_id: &str,
        adapter_epoch: u64,
        event: LiveInputEvent,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        if source == InputSource::Agent && self.adapter.privacy_curtain().is_active(dev_id) {
            return Err(PhysicalIosError::ControlDisabled);
        }
        match self.ws_endpoint().await? {
            Some(ep) => map_live_effect(self.input.send(&ep, dev_id, adapter_epoch, &event).await),
            None => map_live_effect(
                self.adapter
                    .send_live_input(dev_id, adapter_epoch, event)
                    .await,
            ),
        }
    }

    /// Without an attached device, a supervised daemon that is not running yet stays down:
    /// listing must not provision (download) or spawn agent-iphone on hosts with no iPhone.
    /// An unreachable usbmuxd is an error, not "no iPhone"; on Linux it names the usbmuxd step.
    async fn should_list_from_daemon(&self) -> Result<bool, PhysicalIosError> {
        match &self.link {
            Some(DaemonLink::Supervised(daemon)) if daemon.current().await.is_none() => {
                (self.usbmuxd_probe)()
                    .await
                    .ok_or_else(|| PhysicalIosError::usbmuxd_unreachable(std::env::consts::OS))
            }
            _ => Ok(true),
        }
    }

    pub async fn with_driver(descriptor: DeviceDescriptor, driver: Arc<dyn PhoneDriver>) -> Self {
        let adapter = Arc::new(Goat2PhoneAdapter::new(Goat2PhoneConfig::default()));
        adapter.register_device_driver(descriptor, driver).await;
        Self::from_adapter(adapter)
    }

    pub fn adapter(&self) -> &Arc<Goat2PhoneAdapter> {
        &self.adapter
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

    /// The daemon lease for the person's input (see [`service_lease`]). The returned
    /// [`ServiceInput`] must live until the input is done.
    async fn ensure_adapter_control(
        &self,
        udid: &str,
        service_epoch: u64,
        source: InputSource,
    ) -> Result<(String, u64, ServiceInput), PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let input = ServiceInput::begin(self.adapter.clone(), self.fences.clone(), &dev_id);
        // The person can answer a pending authentication challenge, and an unknown challenge
        // outcome holds agents only: the person sees the screen and may keep going.
        if match source {
            InputSource::Agent => self.auth_refuses_mutation(&dev_id),
            InputSource::Operator => false,
        } {
            return Err(PhysicalIosError::ControlDisabled);
        }
        // After an unknown outcome both callers wait for HID release and a fresh observation.
        if self.input.is_tainted(&dev_id) {
            self.recover_live_input(&dev_id).await?;
            self.input.clear_taint(&dev_id);
            return Err(PhysicalIosError::StaleScreen);
        }
        let cached = input.fence();
        if service_epoch < cached.revoked_service_epoch {
            return Err(PhysicalIosError::DevicePaused);
        }
        if source == InputSource::Agent && self.adapter.privacy_curtain().is_active(&dev_id) {
            return Err(PhysicalIosError::ControlDisabled);
        }
        if let Some(lock) = self.adapter.lock_state(&dev_id).await {
            if lock.paused {
                return Err(PhysicalIosError::DevicePaused);
            }
            // Reuse the cached lease only while the daemon still reports it as the service's.
            if cached.granted_service_epoch == Some(service_epoch)
                && lock.allow_control
                && lock.owner.as_deref() == Some(SERVICE_OWNER)
                && lock.control_epoch == cached.adapter_epoch
            {
                return Ok((dev_id, cached.adapter_epoch, input));
            }
        }
        let lease = self
            .adapter
            .grant_control(&dev_id, SERVICE_OWNER)
            .await
            .map_err(map_phone_error)?;
        // A revocation that landed meanwhile: the new lease is released in the background.
        if !input.record_grant(service_epoch, lease.control_epoch) {
            return Err(PhysicalIosError::DevicePaused);
        }
        Ok((dev_id, lease.control_epoch, input))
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
    /// shutdown happened since
    /// [`Self::pixel_epoch`] returned `epoch`, so pixels captured meanwhile may be released.
    /// The snapshot is atomic with every curtain transition and is the release's linearization
    /// point; shutdown also raises the global curtain (`seal_shutdown`), so it moves the epoch.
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

    /// Operator HID commands use the daemon lease directly. They never run an agent's
    /// foreground, taint or privacy state machine and never lift its curtain.
    async fn operator_hid(
        &self,
        target: &CommandTarget,
        command: PhoneCommand,
    ) -> Result<(), PhysicalIosError> {
        let receipt = self
            .adapter
            .sidecar_transport()
            .act_with_foreground(target, &command, None)
            .await
            .map_err(map_phone_error)?;
        map_receipt_error(&receipt)
    }

    async fn dispatch_swipe(
        &self,
        dev_id: &str,
        adapter_epoch: u64,
        req: SwipeRequest,
        operator_hid: bool,
    ) -> Result<(), PhysicalIosError> {
        let target = CommandTarget::with_epoch(dev_id, adapter_epoch);
        if self.direct_ios_driver && !operator_hid {
            return map_receipt_error(&self.adapter.swipe_with_options(target, req).await);
        }
        let command = PhoneCommand::Swipe {
            start_x: req.start_x.round() as i32,
            start_y: req.start_y.round() as i32,
            end_x: req.end_x.round() as i32,
            end_y: req.end_y.round() as i32,
            duration_ms: req.duration_ms.clamp(60, 5_000),
            motion: req.motion,
            edge: req.edge,
        };
        if operator_hid {
            return self.operator_hid(&target, command).await;
        }
        let receipt = self.adapter.act(target, command).await;
        map_receipt_error(&receipt)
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

fn developer_mode_from_status(val: &Value, dev_id: &str) -> Option<bool> {
    if let Some(flag) = goat2_phone::parse_developer_mode_value(val) {
        return Some(flag);
    }
    val.get("devices")
        .and_then(Value::as_array)?
        .iter()
        .find(|row| {
            row.get("deviceId")
                .or_else(|| row.get("device_id"))
                .or_else(|| row.get("udid"))
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(dev_id))
        })
        .and_then(goat2_phone::parse_developer_mode_value)
}

#[async_trait]
impl PhysicalIosBackend for NativeRustIosBackend {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        if !self.should_list_from_daemon().await? {
            return Ok(Vec::new());
        }
        self.ready().await?;
        let raw = if self.auto_discover {
            let report = self.adapter.discover_devices().await;
            // A daemon that cannot answer is an error, not "no iPhone attached".
            if let Some(err) = report
                .errors
                .iter()
                .find(|e| e.platform == Platform::PhysicalIos)
            {
                return Err(PhysicalIosError::SidecarUnavailable(err.error.clone()));
            }
            report
                .devices
                .into_iter()
                .filter(|d| d.platform == Platform::PhysicalIos)
                .collect::<Vec<_>>()
        } else {
            self.adapter
                .list_devices()
                .await
                .into_iter()
                .filter(|d| matches!(d.platform, Platform::PhysicalIos | Platform::Mock))
                .collect::<Vec<_>>()
        };
        self.cache_descriptors(&raw);
        let mut present_keys = HashSet::with_capacity(raw.len());
        let mut infos = Vec::with_capacity(raw.len());
        for desc in raw {
            let raw_id = desc.device_id.clone();
            let mut info = descriptor_to_info(desc);
            let canonical = info.udid.to_ascii_uppercase();
            present_keys.insert(canonical);
            match self.adapter.cached_developer_mode(&raw_id) {
                Some(flag) => {
                    self.record_developer_mode(&info.udid, flag);
                    info.developer_mode = Some(flag);
                }
                None if self.is_developer_mode_disabled(&info.udid) => {
                    info.developer_mode = Some(false);
                }
                None => {}
            }
            infos.push(info);
        }
        self.lock_state()
            .developer_mode_disabled
            .retain(|k| present_keys.contains(k));
        Ok(infos)
    }

    async fn can_reclaim_stale_service_lease(&self, udid: &str) -> bool {
        if self.shutting_down.load(Ordering::Acquire) {
            return false;
        }
        let dev_id = self.resolve_device_id(udid).await;
        let Some(lock) = self.adapter.lock_state(&dev_id).await else {
            return false;
        };
        service_lease::can_reclaim_stale_service_lease(
            &self.fences,
            &dev_id,
            &lock,
            std::time::Instant::now(),
        )
    }

    async fn check_open_readiness(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        if !self.uds {
            if self.is_developer_mode_disabled(udid) {
                return Err(PhysicalIosError::DeveloperModeDisabled);
            }
            if let Some(flag) = self.adapter.cached_developer_mode(&dev_id) {
                self.record_developer_mode(udid, flag);
                if !flag {
                    return Err(PhysicalIosError::DeveloperModeDisabled);
                }
            }
            return Ok(());
        }
        // Always probe the live daemon so a device whose person just enabled Developer Mode
        // recovers immediately instead of staying locked out behind a stale cached flag (#6351).
        let probe = self
            .uds_call_optional(
                "lock_state",
                json!({ "deviceId": dev_id }),
                super::native_backend_uds::LOCK_STATE_TIMEOUT,
            )
            .await;
        match probe {
            Err(PhysicalIosError::DeveloperModeDisabled) => {
                self.record_developer_mode(udid, false);
                return Err(PhysicalIosError::DeveloperModeDisabled);
            }
            Ok(Some(val)) => {
                if goat2_phone::parse_developer_mode_value(&val) == Some(false) {
                    self.record_developer_mode(udid, false);
                    return Err(PhysicalIosError::DeveloperModeDisabled);
                }
                self.record_developer_mode(udid, true);
            }
            // The device list can be older than an unplug: the daemon's answer wins.
            Err(PhysicalIosError::NotFound) => return Err(PhysicalIosError::NotFound),
            Ok(None) => match self
                .uds_call_optional(
                    "status",
                    json!({ "deviceId": dev_id }),
                    super::native_backend_uds::LOCK_STATE_TIMEOUT,
                )
                .await
            {
                Err(PhysicalIosError::DeveloperModeDisabled) => {
                    self.record_developer_mode(udid, false);
                    return Err(PhysicalIosError::DeveloperModeDisabled);
                }
                Err(PhysicalIosError::NotFound) => return Err(PhysicalIosError::NotFound),
                Ok(Some(val)) => {
                    if developer_mode_from_status(&val, &dev_id) == Some(false) {
                        self.record_developer_mode(udid, false);
                        return Err(PhysicalIosError::DeveloperModeDisabled);
                    }
                    self.record_developer_mode(udid, true);
                }
                Ok(None) | Err(_) => {
                    if self.is_developer_mode_disabled(udid)
                        || self.adapter.cached_developer_mode(&dev_id) == Some(false)
                    {
                        self.record_developer_mode(udid, false);
                        return Err(PhysicalIosError::DeveloperModeDisabled);
                    }
                }
            },
            Err(_) => {
                if self.is_developer_mode_disabled(udid)
                    || self.adapter.cached_developer_mode(&dev_id) == Some(false)
                {
                    self.record_developer_mode(udid, false);
                    return Err(PhysicalIosError::DeveloperModeDisabled);
                }
            }
        }
        Ok(())
    }

    async fn foreground_state(&self, udid: &str) -> Result<ForegroundState, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let receipt = self.adapter.observe(CommandTarget::new(&dev_id)).await;
        if let Err(err) = map_receipt_error(&receipt) {
            if matches!(err, PhysicalIosError::DeveloperModeDisabled) {
                self.record_developer_mode(udid, false);
            }
            return Err(err);
        }
        self.record_developer_mode(udid, true);
        if let Some(snap) = receipt.snapshot_id.clone() {
            self.lock_state()
                .last_snapshots
                .insert(dev_id.clone(), snap);
        }
        self.foreground_for_input(&dev_id, &receipt.detail).await
    }

    async fn operator_stream_endpoint(
        &self,
        udid: &str,
        format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.native_stream_endpoint(udid, format, InputSource::Operator)
            .await
    }

    async fn operator_screenshot(
        &self,
        udid: &str,
    ) -> Result<super::PhysicalScreenshot, PhysicalIosError> {
        self.ready().await?;
        if !self.uds {
            return self.screenshot_png(udid).await.map(|png| (png, None));
        }
        let dev_id = self.resolve_device_id(udid).await;
        let shot = self.daemon_operator_capture(&dev_id).await?;
        self.ensure_not_shutting_down()?;
        Ok(shot)
    }

    async fn input_foreground(
        &self,
        udid: &str,
        source: InputSource,
    ) -> Result<ForegroundState, PhysicalIosError> {
        if source == InputSource::Agent || !self.uds {
            return self.foreground_state(udid).await;
        }
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        // The agent adapter curtains observations. Only request the call and bundle hints here.
        let receipt = self
            .uds_call(
                "observe",
                json!({"deviceId": dev_id}),
                super::native_backend_uds::UDS_CALL_TIMEOUT,
            )
            .await?;
        let receipt = serde_json::from_value::<goat2_phone::CommandReceipt>(receipt)
            .map_err(|_| PhysicalIosError::UpstreamError("invalid foreground receipt".into()))?;
        // A screen refusal can still carry call and bundle hints. Leave all other
        // refusals intact, including a paused device or a stale lease.
        if !matches!(
            receipt.error_code.as_deref(),
            Some(
                "device_locked"
                    | "secure_screen_active"
                    | "lock_state_unknown"
                    | "privacy_curtain_active"
            )
        ) {
            map_receipt_error(&receipt)?;
        }
        Ok(super::native_backend_map::foreground_from_detail(
            &receipt.detail,
        ))
    }

    async fn screenshot_png(&self, udid: &str) -> Result<Vec<u8>, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let epoch = self.pixel_epoch(&dev_id)?;
        if self.uds {
            let png = self.daemon_capture_png(&dev_id).await?;
            // The curtain may have moved while the capture was in flight: never release it then.
            if !self.pixels_still_allowed(&dev_id, epoch) {
                return Err(self.withheld_pixels_error(&dev_id));
            }
            return Ok(png);
        }
        if self.direct_ios_driver {
            let cap = self
                .adapter
                .physical_ios_driver()
                .observe_capture(&dev_id, true)
                .await
                .map_err(map_phone_error)?;
            if cap.lock_state == LockStateReport::Locked || cap.observation.secure_screen_detected {
                return Err(PhysicalIosError::DeviceLocked);
            }
            if cap.lock_state != LockStateReport::Unlocked {
                return Err(PhysicalIosError::LockStateUnknown);
            }
            let png = cap
                .screenshot_png
                .ok_or_else(|| PhysicalIosError::UpstreamError("screenshot unavailable".into()))?;
            // The curtain may have moved while the capture was in flight: never release it then.
            if !self.pixels_still_allowed(&dev_id, epoch) {
                return Err(self.withheld_pixels_error(&dev_id));
            }
            return Ok(png);
        }
        if self.foreground_state(udid).await?.locked {
            return Err(PhysicalIosError::DeviceLocked);
        }
        Err(PhysicalIosError::UpstreamError(
            "screenshot capture unavailable for custom driver".into(),
        ))
    }

    async fn observe(
        &self,
        udid: &str,
        options: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let receipt = self.adapter.observe(CommandTarget::new(&dev_id)).await;
        if let Err(err) = map_observe_receipt_error(&receipt) {
            if matches!(err, PhysicalIosError::DeveloperModeDisabled) {
                self.record_developer_mode(udid, false);
            }
            return Err(err);
        }
        self.record_developer_mode(udid, true);
        let (prev_obs, observation_id) = {
            let mut st = self.lock_state();
            let prev = st
                .last_snapshots
                .get(&dev_id)
                .map(|s| s.as_str().to_owned());
            let obs_id = match receipt.snapshot_id.clone() {
                Some(snap) => {
                    st.last_snapshots.insert(dev_id.clone(), snap.clone());
                    snap.0
                }
                None => format!(
                    "obs-native-{}",
                    self.obs_seq.fetch_add(1, Ordering::Relaxed) + 1
                ),
            };
            (prev, obs_id)
        };
        let fg = self.foreground_fail_closed(&dev_id, &receipt.detail).await;
        let orientation = orientation_from_detail(&receipt.detail);
        let viewport = self.viewport_for(&dev_id);
        let (point_width, point_height) = viewport.oriented_points(orientation);
        let secure_screen_detected = receipt
            .detail
            .get("secureScreenDetected")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let allow_image = options.include_image
            && !fg.locked
            && lock_known_unlocked(&receipt.detail)
            && !self.adapter.privacy_curtain().is_active(&dev_id)
            && !secure_screen_detected;
        let image_png_base64 = if allow_image {
            self.capture_observe_png(&dev_id)
                .await
                .map(|b| base64::engine::general_purpose::STANDARD.encode(b))
        } else {
            None
        };
        Ok(ObserveResult {
            observation_id,
            geometry: ScreenGeometry {
                width: (point_width * viewport.scale).round().max(1.0) as u32,
                height: (point_height * viewport.scale).round().max(1.0) as u32,
                point_width,
                point_height,
                scale: viewport.scale,
                scale_estimated: false,
                orientation,
                device_class: viewport.device_class,
            },
            screen_diff: self.screen_diff(&dev_id, &receipt.detail, point_height, prev_obs),
            elements: elements_from_detail(&receipt.detail, point_width, point_height),
            ocr_available: true,
            incoming_call_detected: fg.incoming_call_detected,
            top_banner_detected: fg.top_banner_detected,
            foreground_bundle_id: fg.bundle_id,
            locked: fg.locked,
            image_png_base64,
        })
    }

    async fn wait_stable(
        &self,
        udid: &str,
        options: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        if self.uds {
            let (_, point_height) = self
                .viewport_for(&dev_id)
                .oriented_points(Orientation::Portrait);
            return self
                .daemon_wait_stable(&dev_id, point_height, options)
                .await;
        }
        let started = std::time::Instant::now();
        let receipt = self
            .adapter
            .act(
                CommandTarget::new(&dev_id),
                PhoneCommand::WaitStable {
                    stable_ms: options.stable_ms,
                    timeout_ms: options.timeout_ms,
                },
            )
            .await;
        Ok(WaitStableResult {
            settled: receipt.verdict == CommandVerdict::Confirmed,
            elapsed_ms: started.elapsed().as_millis() as u64,
            frames_checked: 1,
            final_diff_ratio: 0.0,
        })
    }

    async fn wait_auth(
        &self,
        udid: &str,
        options: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        if self.uds {
            let (_, point_height) = self
                .viewport_for(&dev_id)
                .oriented_points(Orientation::Portrait);
            return self.daemon_wait_auth(&dev_id, point_height, options).await;
        }
        let _ = self
            .adapter
            .begin_wait_auth(
                &dev_id,
                "Authentication required on device",
                options.timeout_ms,
            )
            .await
            .map_err(map_phone_error)?;
        let fg = self.foreground_state(udid).await?;
        Ok(WaitAuthResult {
            settled: !fg.locked,
            elapsed_ms: 0,
            locked: fg.locked,
            non_status_bar_diff_ratio: 0.0,
        })
    }

    async fn pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let host = wifi_host.map(super::VerifiedWifiHost::lan).transpose()?;
        self.native_pair_wifi(udid, host.as_ref()).await
    }
    async fn pair_verified_wifi(
        &self,
        udid: &str,
        host: Option<&super::VerifiedWifiHost>,
        _renew_trust: bool,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        self.native_pair_wifi(udid, host).await
    }
    fn forget_tailnet_host(&self, _udid: &str) -> bool {
        // The helper keeps the address it verified, and has no command to drop it.
        false
    }

    async fn list_apps(&self, udid: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        self.native_list_apps(udid).await
    }

    async fn springboard_icons(
        &self,
        udid: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        self.native_springboard_icons(udid).await
    }

    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        self.send_input_for(
            udid,
            command,
            control_epoch,
            orientation,
            InputSource::Agent,
        )
        .await
    }
    async fn send_input_for(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        let (dev_id, adapter_epoch, _input) = self
            .ensure_adapter_control(udid, control_epoch, source)
            .await?;
        let (w, h) = self.viewport_for(&dev_id).oriented_points(orientation);
        let target = CommandTarget::with_epoch(&dev_id, adapter_epoch);
        let last_snap = self.lock_state().last_snapshots.get(&dev_id).cloned();

        let operator_hid = source == InputSource::Operator && self.uds;
        match normalize_physical_input_command(command) {
            PhysicalInputCommand::Tap { x, y } => {
                transform_hid_point(x, y, Orientation::Portrait)?;
                let (lx, ly) = (x * w, y * h);
                let ep = self.ws_endpoint().await?;
                let begin = LiveInputEvent::TouchBegin {
                    contact_id: 1,
                    x: lx,
                    y: ly,
                    edge: DigitizerEdge::None,
                };
                if source == InputSource::Agent && self.adapter.privacy_curtain().is_active(&dev_id)
                {
                    return Err(PhysicalIosError::ControlDisabled);
                }
                match ep.as_ref() {
                    Some(ep) => {
                        map_live_effect(self.input.send(ep, &dev_id, adapter_epoch, &begin).await)
                    }
                    None => map_live_effect(
                        self.adapter
                            .send_live_input(&dev_id, adapter_epoch, begin)
                            .await,
                    ),
                }?;
                // TouchBegin already landed on the wire. Hold, then lift, in a spawned task so
                // cancelling the caller during the dwell still lifts the touch instead of leaving
                // it down on the device while holding the service lease alive until lift completes.
                let adapter = Arc::clone(&self.adapter);
                let input_channels = Arc::clone(&self.input);
                let lift_dev_id = dev_id.clone();
                let end = LiveInputEvent::TouchEnd {
                    contact_id: 1,
                    x: lx,
                    y: ly,
                };
                tokio::spawn(async move {
                    let _keep_lease = _input;
                    tokio::time::sleep(PHYSICAL_TAP_DWELL).await;
                    match ep {
                        Some(ep) => map_live_effect(
                            input_channels
                                .send(&ep, &lift_dev_id, adapter_epoch, &end)
                                .await,
                        ),
                        None => map_live_effect(
                            adapter
                                .send_live_input(&lift_dev_id, adapter_epoch, end)
                                .await,
                        ),
                    }
                })
                .await
                .map_err(|_| {
                    PhysicalIosError::UpstreamError("tap release task terminated".into())
                })?
            }
            PhysicalInputCommand::TapRef { ref_id } => {
                let cmd = PhoneCommand::Tap {
                    ref_id,
                    snapshot_id: last_snap,
                };
                map_receipt_error(&self.adapter.act(target, cmd).await)
            }
            PhysicalInputCommand::Swipe {
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => {
                transform_hid_point(x1, y1, Orientation::Portrait)?;
                transform_hid_point(x2, y2, Orientation::Portrait)?;
                let req = SwipeRequest {
                    start_x: x1 * w,
                    start_y: y1 * h,
                    end_x: x2 * w,
                    end_y: y2 * h,
                    duration_ms,
                    motion: SwipeMotion::Flick,
                    edge: DigitizerEdge::None,
                };
                if operator_hid {
                    return self.dispatch_swipe(&dev_id, adapter_epoch, req, true).await;
                }
                map_receipt_error(&self.adapter.swipe_with_options(target, req).await)
            }
            PhysicalInputCommand::TypeText { text, .. } => {
                self.send_live(
                    &dev_id,
                    adapter_epoch,
                    LiveInputEvent::Text { text },
                    source,
                )
                .await
            }
            PhysicalInputCommand::KeyPress { key, .. } if operator_hid => {
                self.operator_hid(&target, PhoneCommand::PressKey { key })
                    .await
            }
            PhysicalInputCommand::KeyPress { key, .. } => map_receipt_error(
                &self
                    .adapter
                    .act(target, PhoneCommand::PressKey { key })
                    .await,
            ),
            PhysicalInputCommand::Button { name } => {
                let canonical = normalize_physical_button_name(&name)
                    .ok_or_else(|| PhysicalIosError::InvalidInput("unsupported button".into()))?;
                if let Some(req) = edge_swipe_request(canonical, w, h) {
                    return self
                        .dispatch_swipe(&dev_id, adapter_epoch, req, operator_hid)
                        .await;
                }
                let button = match canonical {
                    "volume-up" => "volume_up",
                    "volume-down" => "volume_down",
                    other => other,
                };
                let cmd = PhoneCommand::Button {
                    button: button.to_owned(),
                };
                if operator_hid {
                    return self.operator_hid(&target, cmd).await;
                }
                map_receipt_error(&self.adapter.act(target, cmd).await)
            }
            PhysicalInputCommand::LaunchApp { bundle_id } => {
                self.launch_app(udid, &bundle_id, control_epoch).await
            }
            PhysicalInputCommand::AxPress { ref_id, .. } => {
                let ref_id = ref_id.ok_or_else(|| {
                    PhysicalIosError::InvalidInput("ax_press requires refId in native mode".into())
                })?;
                let cmd = PhoneCommand::Tap {
                    ref_id,
                    snapshot_id: last_snap,
                };
                map_receipt_error(&self.adapter.act(target, cmd).await)
            }
        }
    }

    async fn send_live_touch(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        self.send_live_touch_for(udid, event, control_epoch, orientation, InputSource::Agent)
            .await
    }
    async fn send_live_touch_for(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        event.validate()?;
        let (dev_id, adapter_epoch, input) = self
            .ensure_adapter_control(udid, control_epoch, source)
            .await?;
        let (w, h) = self.viewport_for(&dev_id).oriented_points(orientation);
        let live_event = to_live_input_event(event.clone(), w, h)?;
        input.before_touch(&event);
        let sent = self
            .send_live(&dev_id, adapter_epoch, live_event, source)
            .await;
        input.after_touch(&event, sent.is_ok());
        sent
    }

    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
    ) -> Result<(), PhysicalIosError> {
        self.launch_app_for(udid, bundle_id, control_epoch, InputSource::Agent)
            .await
    }

    async fn launch_app_for(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        let canonical = validate_bundle_id(bundle_id)?;
        let (dev_id, adapter_epoch, _input) = self
            .ensure_adapter_control(udid, control_epoch, source)
            .await?;
        let target = CommandTarget::with_epoch(&dev_id, adapter_epoch);
        let cmd = PhoneCommand::OpenApp {
            bundle_id: canonical,
        };
        map_receipt_error(&self.adapter.act(target, cmd).await)
    }

    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError> {
        let dev_id = self.resolve_device_id(udid).await;
        service_lease::revoke(&self.fences, &dev_id, epoch);
        if !self.daemon_alive().await {
            return Ok(());
        }
        match self.adapter.revoke_control(&dev_id).await {
            Ok(_) | Err(PhoneError::DeviceNotFound(_)) => Ok(()),
            Err(err) => Err(map_phone_error(err)),
        }
    }

    async fn ax_elements(&self, udid: &str) -> Result<Value, PhysicalIosError> {
        self.ready().await?;
        let dev_id = self.resolve_device_id(udid).await;
        let receipt = self.adapter.observe(CommandTarget::new(&dev_id)).await;
        map_receipt_error(&receipt)?;
        let elems = receipt.detail.get("elements").cloned().unwrap_or(json!([]));
        Ok(json!({ "elements": elems }))
    }

    async fn release_hid(&self, udid: &str) -> Result<(), PhysicalIosError> {
        if !self.daemon_alive().await {
            return Ok(());
        }
        let dev_id = self.resolve_device_id(udid).await;
        service_lease::clear_contacts(&self.fences, &dev_id);
        let receipt = self
            .adapter
            .act(CommandTarget::new(&dev_id), PhoneCommand::ReleaseHid)
            .await;
        if receipt.verdict == CommandVerdict::Confirmed
            || receipt.error_code.as_deref() == Some("device_not_found")
        {
            Ok(())
        } else {
            map_receipt_error(&receipt)
        }
    }

    async fn stop_media_stream(&self, udid: &str, stop_all: bool) -> Result<(), PhysicalIosError> {
        if !self.daemon_alive().await {
            return Ok(());
        }
        let dev_id = self.resolve_device_id(udid).await;
        // On UDS-backed daemons, `daemon_stop_video` stops DisplayService video directly and
        // reports transport/daemon failures honestly (avoiding a duplicate `stop_video` RPC).
        if self.uds {
            self.daemon_stop_video(&dev_id).await?;
            return Ok(());
        }
        let target = (!stop_all).then_some(dev_id.as_str());
        match self.adapter.stop_streams(target).await {
            Ok(_) | Err(PhoneError::DeviceNotFound(_)) => Ok(()),
            Err(err) => Err(map_phone_error(err)),
        }
    }

    async fn close_tunnel(&self, udid: &str) -> Result<(), PhysicalIosError> {
        if !self.daemon_alive().await {
            return Ok(());
        }
        let dev_id = self.resolve_device_id(udid).await;
        // Every step runs even when an earlier one fails, and the first failure is reported so the
        // idle pass tries again. A device the daemon no longer knows has nothing left to release.
        let mut failed = None;
        let mut note = |res: Result<(), PhysicalIosError>| {
            if let Err(err) = res
                && err != PhysicalIosError::NotFound
            {
                failed.get_or_insert(err);
            }
        };
        if self.uds {
            note(self.daemon_keep_awake(&dev_id, false).await.map(|_| ()));
            note(self.daemon_stop_video(&dev_id).await);
        } else if self.direct_ios_driver {
            note(
                self.adapter
                    .physical_ios_driver()
                    .stop_keep_awake(&dev_id)
                    .await
                    .map(|_| ())
                    .map_err(map_phone_error),
            );
        } else {
            self.lock_state().keep_awake.remove(&dev_id);
        }
        note(
            self.adapter
                .stop_streams(Some(&dev_id))
                .await
                .map(|_| ())
                .map_err(map_phone_error),
        );
        failed.map_or(Ok(()), Err)
    }

    fn set_protected_apps(&self, apps: goat2_contracts::PhoneProtectedApps) {
        let toggles = self.adapter.guard_toggles();
        toggles.set_protected_apps(goat2_phone::ProtectedAppsConfig {
            added: apps.added,
            excluded: apps.excluded,
            ..Default::default()
        });
    }
    fn set_block_sensitive_apps(&self, enabled: bool) {
        self.block_sensitive_apps.store(enabled, Ordering::Release);
    }

    fn is_privacy_curtain_active(&self, udid: &str) -> bool {
        self.native_is_privacy_curtain_active(udid)
    }

    async fn pause_device(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.native_pause_device(udid).await
    }

    async fn resume_device(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.native_resume_device(udid).await
    }

    fn seal_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        service_lease::close(&self.fences);
        if !matches!(&self.link, Some(DaemonLink::Supervised(d)) if d.is_shared()) {
            self.adapter.privacy_curtain().set_global_curtain(true);
        }
    }

    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError> {
        let _ = self.adapter.stop_streams(None).await;
        self.input.clear();
        if let Some(DaemonLink::Supervised(daemon)) = &self.link
            && !daemon
                .stop_from_backend(self.shutting_down.load(Ordering::Acquire))
                .await
        {
            return Err(PhysicalIosError::SidecarUnavailable(
                "shared daemon active for screen.phone".into(),
            ));
        }
        Ok(())
    }

    async fn stream_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.stream_ws_endpoint_for_format(udid, "hvcc").await
    }

    async fn stream_ws_endpoint_for_format(
        &self,
        udid: &str,
        format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.native_stream_endpoint(udid, format, InputSource::Agent)
            .await
    }

    async fn input_ws_endpoint(&self, _udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Err(PhysicalIosError::SidecarUnavailable(
            "native-rust-ios handles live input in-process".into(),
        ))
    }

    async fn set_keep_awake(&self, udid: &str, enabled: bool) -> Result<bool, PhysicalIosError> {
        if self.uds {
            if !enabled && !self.daemon_alive().await {
                // A stopped daemon already dropped every power assertion it held.
                return Ok(false);
            }
            if enabled {
                self.ready().await?;
            }
            let dev_id = self.resolve_device_id(udid).await;
            return self.daemon_keep_awake(&dev_id, enabled).await;
        }
        self.ensure_not_shutting_down()?;
        let dev_id = self.resolve_device_id(udid).await;
        if self.direct_ios_driver {
            if enabled {
                self.adapter
                    .physical_ios_driver()
                    .start_keep_awake(&dev_id, None);
            } else {
                let _ = self
                    .adapter
                    .physical_ios_driver()
                    .stop_keep_awake(&dev_id)
                    .await;
            }
            return Ok(enabled);
        }
        let mut st = self.lock_state();
        if enabled {
            st.keep_awake.insert(dev_id);
        } else {
            st.keep_awake.remove(&dev_id);
        }
        Ok(enabled)
    }
}

/// A capability that needs the agent-iphone daemon, asked of an in-process driver backend.
pub(super) fn native_unavailable(what: &str) -> PhysicalIosError {
    PhysicalIosError::SidecarUnavailable(format!(
        "{what} needs the agent-iphone daemon, which this backend does not run"
    ))
}
