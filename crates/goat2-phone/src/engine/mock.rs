//! Deterministic in-process phone driver.

use super::*;

/// Deterministic in-process mock phone driver for tests and offline verification.
#[derive(Debug)]
pub struct MockPhoneDriver {
    device_id: String,
    locked: AtomicBool,
    inject_unknown_next: AtomicBool,
    snapshot_seq: AtomicU64,
    command_count: AtomicU64,
    release_hid_count: AtomicU64,
    release_hid_transport_fault: AtomicBool,
    release_hid_busy: AtomicBool,
    release_hid_hold: StdMutex<Option<Arc<tokio::sync::Semaphore>>>,
    stop_streams_count: AtomicU64,
    keep_awake_active: AtomicBool,
    stop_keep_awake_count: AtomicU64,
    filled_secret_sha256s: StdMutex<Vec<String>>,
    live_input_events: StdMutex<Vec<LiveInputEvent>>,
    live_input_instants: StdMutex<Vec<Instant>>,
    tapped_refs: StdMutex<Vec<String>>,
    custom_elements: StdMutex<Option<Vec<ObservedElement>>>,
    custom_foreground: StdMutex<Option<String>>,
    orientation: StdMutex<Orientation>,
    echo_secret_in_fill_error: AtomicBool,
    scale_factor_estimated: AtomicBool,
    secure_screen_detected: AtomicBool,
    url_handlers: StdMutex<BTreeMap<String, String>>,
    fail_url_handler_resolution: AtomicBool,
    opened_urls: StdMutex<Vec<String>>,
    clipboard_text: StdMutex<String>,
    clipboard_writes: StdMutex<Vec<String>>,
    /// The code pictures are refused with. None: this driver takes no pictures.
    picture_refusal: StdMutex<Option<String>>,
}

impl Default for MockPhoneDriver {
    fn default() -> Self {
        Self::new("mock-ios-01")
    }
}

impl MockPhoneDriver {
    pub fn new(device_id: impl Into<String>) -> Self {
        Self {
            device_id: device_id.into(),
            locked: AtomicBool::new(true),
            inject_unknown_next: AtomicBool::new(false),
            snapshot_seq: AtomicU64::new(0),
            command_count: AtomicU64::new(0),
            release_hid_count: AtomicU64::new(0),
            release_hid_transport_fault: AtomicBool::new(false),
            release_hid_busy: AtomicBool::new(false),
            release_hid_hold: StdMutex::new(None),
            stop_streams_count: AtomicU64::new(0),
            keep_awake_active: AtomicBool::new(false),
            stop_keep_awake_count: AtomicU64::new(0),
            filled_secret_sha256s: StdMutex::new(Vec::new()),
            live_input_events: StdMutex::new(Vec::new()),
            live_input_instants: StdMutex::new(Vec::new()),
            tapped_refs: StdMutex::new(Vec::new()),
            custom_elements: StdMutex::new(None),
            custom_foreground: StdMutex::new(None),
            orientation: StdMutex::new(Orientation::Portrait),
            echo_secret_in_fill_error: AtomicBool::new(false),
            scale_factor_estimated: AtomicBool::new(false),
            secure_screen_detected: AtomicBool::new(false),
            url_handlers: StdMutex::new(BTreeMap::new()),
            fail_url_handler_resolution: AtomicBool::new(false),
            opened_urls: StdMutex::new(Vec::new()),
            clipboard_text: StdMutex::new(String::new()),
            clipboard_writes: StdMutex::new(Vec::new()),
            picture_refusal: StdMutex::new(None),
        }
    }

    pub fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }

    /// Marks the descriptor's `scale_factor` as estimated rather than measured.
    pub fn set_scale_factor_estimated(&self, estimated: bool) {
        self.scale_factor_estimated
            .store(estimated, Ordering::SeqCst);
    }

    /// Makes the next HID release fail with a transport error after it was dispatched.
    pub fn arm_release_hid_transport_fault(&self) {
        self.release_hid_transport_fault
            .store(true, Ordering::SeqCst);
    }

    /// Refuses the next HID release before anything is sent.
    pub fn arm_release_hid_busy(&self) {
        self.release_hid_busy.store(true, Ordering::SeqCst);
    }

    /// Makes each HID release wait for a permit.
    pub fn hold_release_hid(&self, permits: Arc<tokio::sync::Semaphore>) {
        if let Ok(mut hold) = self.release_hid_hold.lock() {
            *hold = Some(permits);
        }
    }

    pub fn arm_unknown_fault(&self) {
        self.inject_unknown_next.store(true, Ordering::SeqCst);
    }

    pub fn set_custom_elements(&self, elements: Option<Vec<ObservedElement>>) {
        if let Ok(mut guard) = self.custom_elements.lock() {
            *guard = elements;
        }
    }

    /// Reports this foreground bundle in observations instead of the lock-state default.
    pub fn set_foreground_bundle(&self, bundle: Option<String>) {
        if let Ok(mut guard) = self.custom_foreground.lock() {
            *guard = bundle;
        }
    }

    /// Sets the orientation reported by subsequent `observe()` calls.
    pub fn set_orientation(&self, orientation: Orientation) {
        if let Ok(mut guard) = self.orientation.lock() {
            *guard = orientation;
        }
    }

    /// Toggles `secure_screen_detected` on subsequent observations.
    pub fn set_secure_screen_detected(&self, secure: bool) {
        self.secure_screen_detected.store(secure, Ordering::SeqCst);
    }

    /// Registers a simulated URL handler bundle ID for a URL prefix or exact URL.
    pub fn register_url_handler(
        &self,
        url_prefix: impl Into<String>,
        bundle_id: impl Into<String>,
    ) {
        if let Ok(mut guard) = self.url_handlers.lock() {
            guard.insert(url_prefix.into(), bundle_id.into());
        }
    }

    /// Forces `resolve_url_handler` to fail so tests can verify fail-closed behavior.
    pub fn set_fail_url_handler_resolution(&self, fail: bool) {
        self.fail_url_handler_resolution
            .store(fail, Ordering::SeqCst);
    }

    /// Returns every URL dispatched to `DriverCommand::OpenUrl`.
    pub fn opened_urls(&self) -> Vec<String> {
        self.opened_urls
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Seeds the mock device clipboard contents.
    pub fn set_clipboard_text(&self, text: impl Into<String>) {
        if let Ok(mut guard) = self.clipboard_text.lock() {
            *guard = text.into();
        }
    }

    /// Makes every picture fail with `code`, as a companion phone does.
    pub fn refuse_pictures(&self, code: &str) {
        *self
            .picture_refusal
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(code.to_owned());
    }

    /// Returns every clipboard write delivered to the mock device.
    pub fn clipboard_writes(&self) -> Vec<String> {
        self.clipboard_writes
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Makes the next secret fills fail with an error whose text holds the secret, like a careless
    /// driver would, so tests can prove the engine never passes driver error text on.
    pub fn echo_secret_in_fill_error(&self, on: bool) {
        self.echo_secret_in_fill_error.store(on, Ordering::SeqCst);
    }

    pub fn filled_secret_sha256s(&self) -> Vec<String> {
        self.filled_secret_sha256s
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn live_input_events(&self) -> Vec<LiveInputEvent> {
        self.live_input_events
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// When each live input event in [`Self::live_input_events`] arrived, in the same order.
    pub fn live_input_instants(&self) -> Vec<Instant> {
        self.live_input_instants
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn tapped_refs(&self) -> Vec<String> {
        self.tapped_refs
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// How many commands reached the device.
    pub fn command_count(&self) -> u64 {
        self.command_count.load(Ordering::SeqCst)
    }

    pub fn release_hid_count(&self) -> u64 {
        self.release_hid_count.load(Ordering::SeqCst)
    }

    pub fn stop_streams_count(&self) -> u64 {
        self.stop_streams_count.load(Ordering::SeqCst)
    }

    pub fn descriptor(&self) -> DeviceDescriptor {
        DeviceDescriptor {
            device_id: self.device_id.clone(),
            host_id: "local".to_owned(),
            platform: Platform::Mock,
            name: "Mock iPhone (Simulated)".to_owned(),
            os_version: "18.0-mock".to_owned(),
            transport: "mock_inproc".to_owned(),
            locked: Some(self.locked.load(Ordering::SeqCst)),
            orientation: Orientation::Portrait,
            scale_factor: 3.0,
            scale_factor_estimated: self.scale_factor_estimated.load(Ordering::SeqCst),
        }
    }

    fn next_snapshot_id(&self) -> SnapshotId {
        let seq = self.snapshot_seq.fetch_add(1, Ordering::SeqCst) + 1;
        SnapshotId(format!("snap_mock_{seq:04}"))
    }
}

#[async_trait]
impl PhoneDriver for MockPhoneDriver {
    fn platform(&self) -> Platform {
        Platform::Mock
    }

    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            platform: Platform::Mock,
            supports_ax_tree: true,
            supports_hevc_stream: false,
            supports_hid_input: true,
            supports_lock_state: true,
            supports_zero_touch_secret: true,
            implemented: true,
        }
    }

    async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        Ok(vec![self.descriptor()])
    }

    async fn lock_state(&self, device_id: &str) -> Result<LockStateReport, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        Ok(if self.locked.load(Ordering::SeqCst) {
            LockStateReport::Locked
        } else {
            LockStateReport::Unlocked
        })
    }

    async fn observe(&self, device_id: &str) -> Result<Observation, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        let snapshot_id = self.next_snapshot_id();
        let locked = self.locked.load(Ordering::SeqCst);
        let custom = self
            .custom_elements
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        let elements = if let Some(mut custom_els) = custom {
            for el in &mut custom_els {
                el.element_ref.snapshot_id = snapshot_id.clone();
            }
            custom_els
        } else if locked {
            vec![
                ObservedElement {
                    element_ref: ElementRef::new(snapshot_id.clone(), "@e1")?,
                    role: "button".to_owned(),
                    label: "Enter Passcode".to_owned(),
                    value: None,
                    bounds: BoundingBox {
                        x: 120.0,
                        y: 520.0,
                        width: 160.0,
                        height: 44.0,
                    },
                    enabled: true,
                    is_secure: false,
                },
                ObservedElement {
                    element_ref: ElementRef::new(snapshot_id.clone(), "@e2")?,
                    role: "secure_text_field".to_owned(),
                    label: "Passcode Field".to_owned(),
                    value: None,
                    bounds: BoundingBox {
                        x: 60.0,
                        y: 420.0,
                        width: 270.0,
                        height: 48.0,
                    },
                    enabled: true,
                    is_secure: true,
                },
            ]
        } else {
            vec![
                ObservedElement {
                    element_ref: ElementRef::new(snapshot_id.clone(), "@e1")?,
                    role: "static_text".to_owned(),
                    label: "SMS Verification Code".to_owned(),
                    value: Some("482910".to_owned()),
                    bounds: BoundingBox {
                        x: 24.0,
                        y: 160.0,
                        width: 340.0,
                        height: 60.0,
                    },
                    enabled: true,
                    is_secure: false,
                },
                ObservedElement {
                    element_ref: ElementRef::new(snapshot_id.clone(), "@e2")?,
                    role: "button".to_owned(),
                    label: "Confirm Checkout".to_owned(),
                    value: None,
                    bounds: BoundingBox {
                        x: 40.0,
                        y: 700.0,
                        width: 310.0,
                        height: 52.0,
                    },
                    enabled: true,
                    is_secure: false,
                },
            ]
        };
        let custom_foreground = self
            .custom_foreground
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        let orientation = self
            .orientation
            .lock()
            .map(|g| *g)
            .unwrap_or(Orientation::Portrait);
        let (viewport_width, viewport_height) = match orientation {
            Orientation::LandscapeLeft | Orientation::LandscapeRight => (Some(844.0), Some(390.0)),
            Orientation::Portrait | Orientation::PortraitUpsideDown => (Some(390.0), Some(844.0)),
        };
        Ok(Observation {
            device_id: self.device_id.clone(),
            snapshot_id,
            platform: Platform::Mock,
            orientation,
            foreground_bundle: Some(custom_foreground.unwrap_or_else(|| {
                if locked {
                    "com.apple.springboard".to_owned()
                } else {
                    "com.apple.MobileSMS".to_owned()
                }
            })),
            locked: Some(locked),
            secure_screen_detected: self.secure_screen_detected.load(Ordering::SeqCst),
            has_password_field: false,
            masked_regions: Vec::new(),
            viewport_width,
            viewport_height,
            keyboard_summary: None,
            elements,
        })
    }

    async fn send_command(
        &self,
        device_id: &str,
        command: DriverCommand,
        _control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.command_count.fetch_add(1, Ordering::SeqCst);
        if command.is_mutating() && self.inject_unknown_next.swap(false, Ordering::SeqCst) {
            return Ok(ActionEffect::Unknown);
        }
        if let DriverCommand::Tap { target } = &command
            && let Ok(mut guard) = self.tapped_refs.lock()
        {
            guard.push(target.ref_id.clone());
        }
        if let DriverCommand::OpenUrl { url } = &command
            && let Ok(mut guard) = self.opened_urls.lock()
        {
            guard.push(url.clone());
        }
        if matches!(command, DriverCommand::FillSecret { .. }) {
            self.locked.store(false, Ordering::SeqCst);
        }
        Ok(ActionEffect::Done)
    }

    async fn fill_secret(
        &self,
        device_id: &str,
        _mode: FillSecretMode,
        _snapshot_id: &SnapshotId,
        secret: &SecretValue,
        _control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        if secret.expose_for_driver().is_empty() {
            return Err(PhoneError::InvalidArgument(
                "resolved secret must not be empty".to_owned(),
            ));
        }
        if self.echo_secret_in_fill_error.load(Ordering::SeqCst) {
            return Err(PhoneError::InvalidArgument(format!(
                "field rejected {}",
                secret.expose_for_driver()
            )));
        }
        if self.inject_unknown_next.swap(false, Ordering::SeqCst) {
            return Ok(ActionEffect::Unknown);
        }
        if let Ok(mut guard) = self.filled_secret_sha256s.lock() {
            guard.push(secret.sha256_hex());
        }
        self.locked.store(false, Ordering::SeqCst);
        Ok(ActionEffect::Done)
    }

    async fn send_live_input(
        &self,
        device_id: &str,
        event: LiveInputEvent,
        _control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        if self.inject_unknown_next.swap(false, Ordering::SeqCst) {
            return Ok(ActionEffect::Unknown);
        }
        if let Ok(mut guard) = self.live_input_events.lock() {
            guard.push(event);
        }
        if let Ok(mut guard) = self.live_input_instants.lock() {
            guard.push(Instant::now());
        }
        Ok(ActionEffect::Done)
    }

    async fn release_hid(&self, device_id: &str) -> Result<(), PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.release_hid_count.fetch_add(1, Ordering::SeqCst);
        let hold = self.release_hid_hold.lock().ok().and_then(|h| h.clone());
        if let Some(hold) = hold {
            let _ = hold.acquire().await.map(|permit| permit.forget());
        }
        if self.release_hid_busy.swap(false, Ordering::SeqCst) {
            return Err(PhoneError::Busy {
                code: "busy".to_owned(),
                reason: "another client is using the phone".to_owned(),
            });
        }
        if self
            .release_hid_transport_fault
            .swap(false, Ordering::SeqCst)
        {
            return Err(PhoneError::Transport(
                "connection reset after release".to_owned(),
            ));
        }
        if self.keep_awake_active.swap(false, Ordering::SeqCst) {
            self.stop_keep_awake_count.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }

    async fn stop_streams(&self, device_id: &str) -> Result<(), PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.stop_streams_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn start_keep_awake(&self, device_id: &str) -> Result<bool, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.keep_awake_active.store(true, Ordering::SeqCst);
        Ok(true)
    }

    async fn stop_keep_awake(&self, device_id: &str) -> Result<(), PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.keep_awake_active.store(false, Ordering::SeqCst);
        self.stop_keep_awake_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn capture_observation_media(
        &self,
        device_id: &str,
    ) -> Result<Option<ObservationMedia>, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        Ok(None)
    }

    async fn capture_screen_image(&self, _device_id: &str) -> Result<Option<Vec<u8>>, PhoneError> {
        let refusal = self
            .picture_refusal
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        match refusal {
            None => Ok(None),
            Some(code) => Err(PhoneError::PolicyDenied {
                code,
                reason: "no picture".to_owned(),
            }),
        }
    }

    async fn resolve_url_handler(
        &self,
        device_id: &str,
        url: &str,
    ) -> Result<Option<String>, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        if self.fail_url_handler_resolution.load(Ordering::SeqCst) {
            return Err(PhoneError::PolicyDenied {
                code: "url_handler_blocked".to_owned(),
                reason: "handler resolution unavailable".to_owned(),
            });
        }
        let guard = self.url_handlers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(exact) = guard.get(url) {
            return Ok(Some(exact.clone()));
        }
        Ok(guard
            .iter()
            .find(|(prefix, _)| url.starts_with(prefix.as_str()))
            .map(|(_, bundle)| bundle.clone()))
    }

    async fn read_clipboard(&self, device_id: &str) -> Result<String, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        Ok(self
            .clipboard_text
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    async fn write_clipboard(
        &self,
        device_id: &str,
        text: &str,
        _control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        if device_id != self.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        if self.inject_unknown_next.swap(false, Ordering::SeqCst) {
            return Ok(ActionEffect::Unknown);
        }
        *self
            .clipboard_text
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = text.to_owned();
        self.clipboard_writes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(text.to_owned());
        Ok(ActionEffect::Done)
    }
}
