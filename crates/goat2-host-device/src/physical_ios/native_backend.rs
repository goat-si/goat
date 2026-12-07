//! Pure-Rust physical iOS backend backed by [`goat2_phone::Goat2PhoneAdapter`].
//!
//! Compiled by default (`native-rust-ios` feature); selected at runtime only with
//! `GOAT2_NATIVE_RUST_IOS=1`. It stays opt-in until the pinned `agent-iphone` can start iOS
//! live video (v0.1.0-alpha.1 only subscribes `/stream` viewers, it never starts the pump).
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
    Platform, SnapshotId, SwipeMotion, SwipeRequest,
};
use serde_json::{Value, json};

use super::native_backend_map::{
    CachedViewport, classify_descriptor, descriptor_to_info, edge_swipe_request,
    elements_from_detail, foreground_from_detail, lock_known_unlocked, map_live_effect,
    map_phone_error, map_receipt_error, orientation_from_detail, to_live_input_event,
};
use super::{
    DeviceClass, ForegroundState, InstalledAppInfo, ObserveOptions, ObserveResult, Orientation,
    PairWifiResult, PhysicalDeviceInfo, PhysicalInputCommand, PhysicalIosBackend, PhysicalIosError,
    PhysicalLiveTouchEvent, ScreenDiff, ScreenGeometry, SidecarWsEndpoint, SpringBoardIconState,
    WaitAuthOptions, WaitAuthResult, WaitStableOptions, WaitStableResult,
    normalize_physical_button_name, normalize_physical_input_command, transform_hid_point,
    validate_bundle_id, validate_lan_wifi_host, validate_udid,
};

#[derive(Debug, Clone, Copy, Default)]
struct EpochFence {
    revoked_service_epoch: u64,
    granted_service_epoch: Option<u64>,
    adapter_epoch: u64,
}

#[cfg(test)]
pub(crate) struct TestObserveCapture {
    pub(crate) secure_screen_detected: bool,
    pub(crate) lock_state: LockStateReport,
    pub(crate) screenshot_png: Option<Vec<u8>>,
}

#[cfg(test)]
type TestCaptureHook = Arc<dyn Fn(&str) -> TestObserveCapture + Send + Sync>;

#[derive(Default)]
struct NativeState {
    udid_map: HashMap<String, String>,
    epochs: HashMap<String, EpochFence>,
    viewports: HashMap<String, CachedViewport>,
    last_snapshots: HashMap<String, SnapshotId>,
    keep_awake: HashSet<String>,
    #[cfg(test)]
    test_observe_capture: Option<TestCaptureHook>,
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
    state: StdMutex<NativeState>,
    block_sensitive_apps: AtomicBool,
    shutting_down: AtomicBool,
    obs_seq: AtomicU64,
}

impl Default for NativeRustIosBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeRustIosBackend {
    fn build(
        adapter: Arc<Goat2PhoneAdapter>,
        auto_discover: bool,
        direct_ios_driver: bool,
    ) -> Self {
        Self {
            adapter,
            auto_discover,
            direct_ios_driver,
            state: StdMutex::new(NativeState::default()),
            block_sensitive_apps: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
            obs_seq: AtomicU64::new(0),
        }
    }

    pub fn new() -> Self {
        Self::with_config(Goat2PhoneConfig::default())
    }

    pub fn with_config(config: Goat2PhoneConfig) -> Self {
        Self::build(Arc::new(Goat2PhoneAdapter::new(config)), true, true)
    }

    pub fn from_adapter(adapter: Arc<Goat2PhoneAdapter>) -> Self {
        Self::build(adapter, false, false)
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

    async fn resolve_device_id(&self, udid: &str) -> String {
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

    fn viewport_for(&self, dev_id: &str) -> CachedViewport {
        self.lock_state()
            .viewports
            .get(dev_id)
            .copied()
            .unwrap_or_else(|| CachedViewport::for_class(DeviceClass::Iphone, 3.0))
    }

    async fn ensure_adapter_control(
        &self,
        udid: &str,
        service_epoch: u64,
    ) -> Result<(String, u64), PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        let dev_id = self.resolve_device_id(udid).await;
        let cached = self
            .lock_state()
            .epochs
            .get(&dev_id)
            .copied()
            .unwrap_or_default();
        if service_epoch < cached.revoked_service_epoch {
            return Err(PhysicalIosError::DevicePaused);
        }
        if self.adapter.privacy_curtain().is_active(&dev_id) {
            return Err(PhysicalIosError::ControlDisabled);
        }
        if let Some(lock) = self.adapter.lock_state(&dev_id).await {
            if lock.paused {
                return Err(PhysicalIosError::DevicePaused);
            }
            if cached.granted_service_epoch == Some(service_epoch) && lock.allow_control {
                return Ok((dev_id, lock.control_epoch));
            }
        }
        let lease = self
            .adapter
            .grant_control(&dev_id, "physical-ios-service")
            .await
            .map_err(map_phone_error)?;
        let mut st = self.lock_state();
        let entry = st.epochs.entry(dev_id.clone()).or_default();
        if service_epoch < entry.revoked_service_epoch {
            return Err(PhysicalIosError::DevicePaused);
        }
        entry.granted_service_epoch = Some(service_epoch);
        entry.adapter_epoch = lease.control_epoch;
        Ok((dev_id, lease.control_epoch))
    }

    /// Curtain epoch to compare after a capture, or `None` when pixels must not be taken now
    /// (curtain active or shutting down).
    fn pixel_epoch(&self, dev_id: &str) -> Option<u64> {
        let snap = self.adapter.privacy_curtain().snapshot(dev_id);
        (!self.shutting_down.load(Ordering::Acquire) && !snap.active).then_some(snap.epoch)
    }

    /// `true` when no curtain transition (raise, clear, or both) and no shutdown happened since
    /// [`Self::pixel_epoch`] returned `epoch`, so pixels captured meanwhile may be released.
    /// The snapshot is atomic with every curtain transition and is the release's linearization
    /// point; shutdown also raises the global curtain (`seal_shutdown`), so it moves the epoch.
    fn pixels_still_allowed(&self, dev_id: &str, epoch: u64) -> bool {
        let snap = self.adapter.privacy_curtain().snapshot(dev_id);
        !self.shutting_down.load(Ordering::Acquire) && !snap.active && snap.epoch == epoch
    }

    async fn capture_observe_png(&self, dev_id: &str) -> Option<Vec<u8>> {
        let epoch = self.pixel_epoch(dev_id)?;
        let png = self.capture_observe_png_raw(dev_id).await?;
        self.pixels_still_allowed(dev_id, epoch).then_some(png)
    }

    async fn capture_observe_png_raw(&self, dev_id: &str) -> Option<Vec<u8>> {
        #[cfg(test)]
        if let Some(hook) = self.lock_state().test_observe_capture.clone() {
            return Some(hook(dev_id))
                .filter(|c| !c.secure_screen_detected && c.lock_state == LockStateReport::Unlocked)
                .and_then(|c| c.screenshot_png);
        }
        if !self.direct_ios_driver {
            return None;
        }
        self.adapter
            .physical_ios_driver()
            .observe_capture(dev_id, true)
            .await
            .ok()
            .filter(|c| {
                !c.observation.secure_screen_detected && c.lock_state == LockStateReport::Unlocked
            })
            .and_then(|c| c.screenshot_png)
    }

    async fn dispatch_edge_swipe(
        &self,
        dev_id: &str,
        adapter_epoch: u64,
        req: SwipeRequest,
    ) -> Result<(), PhysicalIosError> {
        let target = CommandTarget::with_epoch(dev_id, adapter_epoch);
        let receipt = if self.direct_ios_driver {
            self.adapter.swipe_with_options(target, req).await
        } else {
            self.adapter
                .act(
                    target,
                    PhoneCommand::Swipe {
                        start_x: req.start_x.round() as i32,
                        start_y: req.start_y.round() as i32,
                        end_x: req.end_x.round() as i32,
                        end_y: req.end_y.round() as i32,
                        duration_ms: req.duration_ms.clamp(60, 5_000),
                    },
                )
                .await
        };
        map_receipt_error(&receipt)
    }
}

#[async_trait]
impl PhysicalIosBackend for NativeRustIosBackend {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        let raw = if self.auto_discover {
            self.adapter
                .discover_devices()
                .await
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
        Ok(raw.into_iter().map(descriptor_to_info).collect())
    }

    async fn foreground_state(&self, udid: &str) -> Result<ForegroundState, PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        let dev_id = self.resolve_device_id(udid).await;
        let receipt = self.adapter.observe(CommandTarget::new(&dev_id)).await;
        map_receipt_error(&receipt)?;
        if let Some(snap) = receipt.snapshot_id.clone() {
            self.lock_state().last_snapshots.insert(dev_id, snap);
        }
        Ok(foreground_from_detail(&receipt.detail))
    }

    async fn screenshot_png(&self, udid: &str) -> Result<Vec<u8>, PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        let dev_id = self.resolve_device_id(udid).await;
        let Some(epoch) = self.pixel_epoch(&dev_id) else {
            return Err(PhysicalIosError::ControlDisabled);
        };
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
                return Err(PhysicalIosError::UpstreamError(
                    "lock state unknown; screenshot withheld".into(),
                ));
            }
            let png = cap
                .screenshot_png
                .ok_or_else(|| PhysicalIosError::UpstreamError("screenshot unavailable".into()))?;
            // The curtain may have moved while the capture was in flight: never release it then.
            if !self.pixels_still_allowed(&dev_id, epoch) {
                return Err(PhysicalIosError::ControlDisabled);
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
        self.ensure_not_shutting_down()?;
        let dev_id = self.resolve_device_id(udid).await;
        let receipt = self.adapter.observe(CommandTarget::new(&dev_id)).await;
        map_receipt_error(&receipt)?;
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
        let fg = foreground_from_detail(&receipt.detail);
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
            screen_diff: ScreenDiff {
                changed: true,
                diff_ratio: 0.0,
                previous_observation_id: prev_obs,
            },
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
        self.ensure_not_shutting_down()?;
        let dev_id = self.resolve_device_id(udid).await;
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
        self.ensure_not_shutting_down()?;
        let dev_id = self.resolve_device_id(udid).await;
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
        self.ensure_not_shutting_down()?;
        let canonical = validate_udid(udid)?;
        let validated = wifi_host.map(validate_lan_wifi_host).transpose()?;
        Ok(PairWifiResult {
            udid: canonical,
            paired: true,
            address: validated,
        })
    }

    async fn list_apps(&self, udid: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        let _ = validate_udid(udid)?;
        Ok(Vec::new())
    }

    async fn springboard_icons(
        &self,
        udid: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        let _ = validate_udid(udid)?;
        Ok(SpringBoardIconState {
            pages: json!([]),
            dock: json!([]),
        })
    }

    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        let (dev_id, adapter_epoch) = self.ensure_adapter_control(udid, control_epoch).await?;
        let (w, h) = self.viewport_for(&dev_id).oriented_points(orientation);
        let target = CommandTarget::with_epoch(&dev_id, adapter_epoch);
        let last_snap = self.lock_state().last_snapshots.get(&dev_id).cloned();

        match normalize_physical_input_command(command) {
            PhysicalInputCommand::Tap { x, y } => {
                transform_hid_point(x, y, Orientation::Portrait)?;
                let (lx, ly) = (x * w, y * h);
                let begin = LiveInputEvent::TouchBegin {
                    contact_id: 0,
                    x: lx,
                    y: ly,
                    edge: DigitizerEdge::None,
                };
                let end = LiveInputEvent::TouchEnd {
                    contact_id: 0,
                    x: lx,
                    y: ly,
                };
                map_live_effect(
                    self.adapter
                        .send_live_input(&dev_id, adapter_epoch, begin)
                        .await,
                )?;
                map_live_effect(
                    self.adapter
                        .send_live_input(&dev_id, adapter_epoch, end)
                        .await,
                )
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
                map_receipt_error(&self.adapter.swipe_with_options(target, req).await)
            }
            PhysicalInputCommand::TypeText { text, .. } => map_live_effect(
                self.adapter
                    .send_live_input(&dev_id, adapter_epoch, LiveInputEvent::Text { text })
                    .await,
            ),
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
                    return self.dispatch_edge_swipe(&dev_id, adapter_epoch, req).await;
                }
                let button = match canonical {
                    "volume-up" => "volume_up",
                    "volume-down" => "volume_down",
                    other => other,
                };
                let cmd = PhoneCommand::Button {
                    button: button.to_owned(),
                };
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
        event.validate()?;
        let (dev_id, adapter_epoch) = self.ensure_adapter_control(udid, control_epoch).await?;
        let (w, h) = self.viewport_for(&dev_id).oriented_points(orientation);
        let live_event = to_live_input_event(event, w, h)?;
        map_live_effect(
            self.adapter
                .send_live_input(&dev_id, adapter_epoch, live_event)
                .await,
        )
    }

    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
    ) -> Result<(), PhysicalIosError> {
        let canonical = validate_bundle_id(bundle_id)?;
        let (dev_id, adapter_epoch) = self.ensure_adapter_control(udid, control_epoch).await?;
        let target = CommandTarget::with_epoch(&dev_id, adapter_epoch);
        let cmd = PhoneCommand::OpenApp {
            bundle_id: canonical,
        };
        map_receipt_error(&self.adapter.act(target, cmd).await)
    }

    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError> {
        let dev_id = self.resolve_device_id(udid).await;
        {
            let mut st = self.lock_state();
            let entry = st.epochs.entry(dev_id.clone()).or_default();
            entry.revoked_service_epoch = entry.revoked_service_epoch.max(epoch);
            entry.granted_service_epoch = None;
        }
        match self.adapter.revoke_control(&dev_id).await {
            Ok(_) | Err(PhoneError::DeviceNotFound(_)) => Ok(()),
            Err(err) => Err(map_phone_error(err)),
        }
    }

    async fn ax_elements(&self, udid: &str) -> Result<Value, PhysicalIosError> {
        self.ensure_not_shutting_down()?;
        let dev_id = self.resolve_device_id(udid).await;
        let receipt = self.adapter.observe(CommandTarget::new(&dev_id)).await;
        map_receipt_error(&receipt)?;
        let elems = receipt.detail.get("elements").cloned().unwrap_or(json!([]));
        Ok(json!({ "elements": elems }))
    }

    async fn release_hid(&self, udid: &str) -> Result<(), PhysicalIosError> {
        let dev_id = self.resolve_device_id(udid).await;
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
        let dev_id = self.resolve_device_id(udid).await;
        let target = (!stop_all).then_some(dev_id.as_str());
        match self.adapter.stop_streams(target).await {
            Ok(_) | Err(PhoneError::DeviceNotFound(_)) => Ok(()),
            Err(err) => Err(map_phone_error(err)),
        }
    }

    async fn close_tunnel(&self, udid: &str) -> Result<(), PhysicalIosError> {
        let dev_id = self.resolve_device_id(udid).await;
        if self.direct_ios_driver {
            let _ = self
                .adapter
                .physical_ios_driver()
                .stop_keep_awake(&dev_id)
                .await;
        } else {
            self.lock_state().keep_awake.remove(&dev_id);
        }
        let _ = self.adapter.stop_streams(Some(&dev_id)).await;
        Ok(())
    }

    fn set_block_sensitive_apps(&self, enabled: bool) {
        self.block_sensitive_apps.store(enabled, Ordering::Release);
    }

    fn seal_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        self.adapter.privacy_curtain().set_global_curtain(true);
    }

    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError> {
        let _ = self.adapter.stop_streams(None).await;
        Ok(())
    }

    async fn stream_ws_endpoint(&self, _udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Err(native_live_video_unavailable())
    }

    async fn stream_ws_endpoint_for_format(
        &self,
        _udid: &str,
        _format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Err(native_live_video_unavailable())
    }

    async fn input_ws_endpoint(&self, _udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Err(PhysicalIosError::SidecarUnavailable(
            "native-rust-ios handles live input in-process".into(),
        ))
    }

    async fn set_keep_awake(&self, udid: &str, enabled: bool) -> Result<bool, PhysicalIosError> {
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

/// The pinned agent-iphone (v0.1.0-alpha.1) only subscribes `/stream` viewers to a frame channel
/// and never starts the iOS DisplayService video pump, so a native stream would stay black.
fn native_live_video_unavailable() -> PhysicalIosError {
    PhysicalIosError::SidecarUnavailable(
        "native-rust-ios: the pinned agent-iphone cannot start iOS live video yet; \
         unset GOAT2_NATIVE_RUST_IOS to use the default sidecar"
            .into(),
    )
}
