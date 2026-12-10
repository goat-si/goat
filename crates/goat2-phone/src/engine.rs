//! Local in-process [`CommandEngine`] and deterministic [`MockPhoneDriver`] for hermetic
//! unit tests and injected [`PhoneDriver`] contracts without spawning an external sidecar.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::task::JoinSet;

use crate::guards::{
    ControlLockDenied, ControlLockLease, ControlLockState, ControlLockTable,
    EmergencyStopDeviceError, EmergencyStopReport, InMemorySecretProvider, NeutralPolicyGuard,
    PixelGuard, PrivacyCurtainGate, TaintTracker, WaitAuthChallenge, WaitAuthController,
    WaitAuthIssue,
};
use crate::protocol::{
    ActionEffect, BatchActionReceipt, BatchActionRequest, BoundingBox, CommandReceipt,
    CommandTarget, CommandVerdict, DeviceCapabilities, DeviceDescriptor, DriverCommand, ElementRef,
    FillSecretMode, LiveInputEvent, LockStateReport, Observation, ObservationMedia,
    ObservedElement, Orientation, PhoneCommand, PhoneDriver, PhoneError, Platform, PolicyContext,
    PolicyDecision, PolicyGuard, SecretAccessScope, SecretProvider, SecretValue, SnapshotId,
};

const ESTOP_OP_TIMEOUT: Duration = Duration::from_millis(80);

/// Deterministic in-process mock phone driver for tests and offline verification.
#[derive(Debug)]
pub struct MockPhoneDriver {
    device_id: String,
    locked: AtomicBool,
    inject_unknown_next: AtomicBool,
    snapshot_seq: AtomicU64,
    release_hid_count: AtomicU64,
    release_hid_transport_fault: AtomicBool,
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
            release_hid_count: AtomicU64::new(0),
            release_hid_transport_fault: AtomicBool::new(false),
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
        }
    }

    pub fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }

    /// Makes the next HID release fail with a transport error after it was dispatched.
    pub fn arm_release_hid_transport_fault(&self) {
        self.release_hid_transport_fault
            .store(true, Ordering::SeqCst);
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
            secure_screen_detected: false,
            has_password_field: false,
            masked_regions: Vec::new(),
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
        if command.is_mutating() && self.inject_unknown_next.swap(false, Ordering::SeqCst) {
            return Ok(ActionEffect::Unknown);
        }
        if let DriverCommand::Tap { target } = &command
            && let Ok(mut guard) = self.tapped_refs.lock()
        {
            guard.push(target.ref_id.clone());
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
}

// ---------------------------------------------------------------------------
// In-process CommandEngine
// ---------------------------------------------------------------------------

struct DeviceSession {
    descriptor: DeviceDescriptor,
    driver: Arc<dyn PhoneDriver>,
    taint: TaintTracker,
    wait_auth: WaitAuthController,
    last_observation: Option<Observation>,
    emergency_stopped: bool,
}

struct EngineState {
    sessions: BTreeMap<String, DeviceSession>,
    locks: ControlLockTable,
    emergency_stopped: bool,
    next_call_id: u64,
}

impl EngineState {
    fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
            locks: ControlLockTable::new(),
            emergency_stopped: false,
            next_call_id: 1,
        }
    }

    fn alloc_call_id(&mut self) -> u64 {
        let id = self.next_call_id;
        self.next_call_id = self.next_call_id.saturating_add(1);
        id
    }
}

/// Default platform capability descriptors advertised by the standalone `agent-iphone` sidecar.
pub fn default_sidecar_capabilities() -> Vec<DeviceCapabilities> {
    vec![
        DeviceCapabilities {
            platform: Platform::PhysicalIos,
            supports_ax_tree: true,
            supports_hevc_stream: true,
            supports_hid_input: true,
            supports_lock_state: true,
            supports_zero_touch_secret: true,
            implemented: true,
        },
        DeviceCapabilities {
            platform: Platform::IosSimulator,
            supports_ax_tree: true,
            supports_hevc_stream: false,
            supports_hid_input: true,
            supports_lock_state: true,
            supports_zero_touch_secret: true,
            implemented: true,
        },
        DeviceCapabilities {
            platform: Platform::PhysicalAndroid,
            supports_ax_tree: true,
            supports_hevc_stream: true,
            supports_hid_input: true,
            supports_lock_state: true,
            supports_zero_touch_secret: true,
            implemented: true,
        },
        DeviceCapabilities {
            platform: Platform::AndroidEmulator,
            supports_ax_tree: true,
            supports_hevc_stream: true,
            supports_hid_input: true,
            supports_lock_state: true,
            supports_zero_touch_secret: true,
            implemented: true,
        },
    ]
}

/// In-process command execution engine enforcing monotonic `control_epoch`,
/// [`PrivacyCurtainGate`], [`TaintTracker`], [`PolicyGuard`], [`WaitAuthController`],
/// and host-side [`SecretProvider`] isolation.
pub struct CommandEngine {
    state: Mutex<EngineState>,
    privacy_curtain: Arc<PrivacyCurtainGate>,
    policy_guard: Arc<dyn PolicyGuard>,
    secret_provider: Option<Arc<dyn SecretProvider>>,
    _pixel_guard: PixelGuard,
}

impl Default for CommandEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandEngine {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(EngineState::new()),
            privacy_curtain: Arc::new(PrivacyCurtainGate::new()),
            policy_guard: Arc::new(NeutralPolicyGuard),
            secret_provider: None,
            _pixel_guard: PixelGuard::default(),
        }
    }

    pub fn with_privacy_curtain(mut self, gate: Arc<PrivacyCurtainGate>) -> Self {
        self.privacy_curtain = gate;
        self
    }

    pub fn with_pixel_guard(mut self, guard: PixelGuard) -> Self {
        self._pixel_guard = guard;
        self
    }

    pub fn with_policy_guard(mut self, policy: Arc<dyn PolicyGuard>) -> Self {
        self.policy_guard = policy;
        self
    }

    pub fn with_secret_provider(mut self, provider: Arc<dyn SecretProvider>) -> Self {
        self.secret_provider = Some(provider);
        self
    }

    pub fn with_mock(driver: Arc<MockPhoneDriver>) -> Self {
        let descriptor = driver.descriptor();
        let dev_id = descriptor.device_id.clone();
        let mut inner = EngineState::new();
        inner.locks.ensure_device(&dev_id);
        inner.sessions.insert(
            dev_id,
            DeviceSession {
                descriptor,
                driver,
                taint: TaintTracker::new(),
                wait_auth: WaitAuthController::new(),
                last_observation: None,
                emergency_stopped: false,
            },
        );
        Self {
            state: Mutex::new(inner),
            privacy_curtain: Arc::new(PrivacyCurtainGate::new()),
            policy_guard: Arc::new(NeutralPolicyGuard),
            secret_provider: Some(Arc::new(
                InMemorySecretProvider::with_default_mock_passcode(),
            )),
            _pixel_guard: PixelGuard::default(),
        }
    }

    pub fn with_mock_default() -> (Self, Arc<MockPhoneDriver>) {
        let driver = Arc::new(MockPhoneDriver::default());
        let engine = Self::with_mock(Arc::clone(&driver));
        (engine, driver)
    }

    pub fn policy_profile(&self) -> &str {
        self.policy_guard.profile_name()
    }

    pub fn privacy_curtain(&self) -> Arc<PrivacyCurtainGate> {
        Arc::clone(&self.privacy_curtain)
    }

    pub async fn has_local_device(&self, device_id: &str) -> bool {
        let state = self.state.lock().await;
        state.sessions.contains_key(device_id)
    }

    pub async fn register_device_driver(
        &self,
        descriptor: DeviceDescriptor,
        driver: Arc<dyn PhoneDriver>,
    ) {
        let mut state = self.state.lock().await;
        let device_id = descriptor.device_id.clone();
        state.locks.ensure_device(&device_id);
        state.sessions.insert(
            device_id,
            DeviceSession {
                descriptor,
                driver,
                taint: TaintTracker::new(),
                wait_auth: WaitAuthController::new(),
                last_observation: None,
                emergency_stopped: false,
            },
        );
    }

    pub async fn list_devices(&self) -> Vec<DeviceDescriptor> {
        let state = self.state.lock().await;
        state
            .sessions
            .values()
            .map(|s| s.descriptor.clone())
            .collect()
    }

    pub async fn default_device_id(&self) -> Result<String, PhoneError> {
        let state = self.state.lock().await;
        state
            .sessions
            .keys()
            .next()
            .cloned()
            .ok_or_else(|| PhoneError::DeviceNotFound("no phone devices registered".to_owned()))
    }

    pub async fn describe_summary(&self, device_id: Option<&str>) -> Value {
        let (devices, locks, mut caps, emergency_stopped) = {
            let state = self.state.lock().await;
            let devices: Vec<DeviceDescriptor> = state
                .sessions
                .values()
                .map(|s| {
                    let mut desc = s.descriptor.clone();
                    if let Some(obs) = s.last_observation.as_ref() {
                        desc.orientation = obs.orientation;
                        desc.locked = obs.locked;
                    }
                    desc
                })
                .filter(|d| device_id.is_none_or(|id| d.device_id == id))
                .collect();
            let locks: Vec<ControlLockState> = devices
                .iter()
                .filter_map(|d| state.locks.get(&d.device_id).cloned())
                .collect();
            let mut caps = default_sidecar_capabilities();
            for s in state.sessions.values() {
                let drv_cap = s.driver.capabilities();
                if !caps.iter().any(|c| c.platform == drv_cap.platform) {
                    caps.push(drv_cap);
                }
            }
            let emergency_stopped = match device_id {
                Some(id) => {
                    state.emergency_stopped
                        || state.sessions.get(id).is_some_and(|s| s.emergency_stopped)
                }
                None => {
                    state.emergency_stopped || state.sessions.values().any(|s| s.emergency_stopped)
                }
            };
            (devices, locks, caps, emergency_stopped)
        };
        let _ = &mut caps;
        let secret_aliases = match &self.secret_provider {
            Some(provider) => provider.list_aliases().await.unwrap_or_default(),
            None => Vec::new(),
        };
        json!({
            "ocrProvider": "sidecar",
            "policyProfile": self.policy_guard.profile_name(),
            "emergencyStopped": emergency_stopped,
            "devices": devices,
            "locks": locks,
            "driverCapabilities": caps,
            "secretProvider": self.secret_provider.as_ref().map(|p| p.provider_id()),
            "secretAliases": secret_aliases,
        })
    }

    pub async fn claim_control(
        &self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let mut state = self.state.lock().await;
        if state.emergency_stopped
            || state
                .sessions
                .get(device_id)
                .is_some_and(|s| s.emergency_stopped)
        {
            return Err(ControlLockDenied::Paused {
                device_id: device_id.to_owned(),
            });
        }
        if !state.sessions.contains_key(device_id) {
            return Err(ControlLockDenied::DeviceNotFound {
                device_id: device_id.to_owned(),
            });
        }
        state.locks.claim(device_id, owner)
    }

    pub async fn grant_control(
        &self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, PhoneError> {
        let mut state = self.state.lock().await;
        if state.emergency_stopped
            || state
                .sessions
                .get(device_id)
                .is_some_and(|s| s.emergency_stopped)
        {
            return Err(PhoneError::ControlLocked(
                "emergency stop is active; resume required".to_owned(),
            ));
        }
        if !state.sessions.contains_key(device_id) {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        state.locks.grant_control(device_id, owner)
    }

    pub async fn renew_control(
        &self,
        device_id: &str,
        owner: &str,
        expected_epoch: u64,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let mut state = self.state.lock().await;
        state.locks.renew(device_id, owner, expected_epoch)
    }

    pub async fn release_control(
        &self,
        device_id: &str,
        owner: Option<&str>,
        expected_epoch: Option<u64>,
    ) -> Result<u64, ControlLockDenied> {
        let (epoch, driver) = {
            let mut state = self.state.lock().await;
            let epoch = state.locks.release(device_id, owner, expected_epoch)?;
            let driver = state.sessions.get(device_id).map(|s| Arc::clone(&s.driver));
            (epoch, driver)
        };
        if let Some(drv) = driver {
            let _ = drv.release_hid_with_options(device_id, false).await;
        }
        Ok(epoch)
    }

    pub async fn revoke_control(&self, device_id: &str) -> Result<u64, PhoneError> {
        self.release_control(device_id, None, None)
            .await
            .map_err(PhoneError::from)
    }

    pub async fn pause(&self, device_id: &str) -> Result<u64, PhoneError> {
        let (epoch, driver) = {
            let mut state = self.state.lock().await;
            let epoch = state.locks.pause(device_id)?;
            let driver = state.sessions.get(device_id).map(|s| Arc::clone(&s.driver));
            (epoch, driver)
        };
        if let Some(drv) = driver {
            let _ = drv.release_hid(device_id).await;
        }
        Ok(epoch)
    }

    pub async fn resume(&self, device_id: &str) -> Result<u64, PhoneError> {
        let mut state = self.state.lock().await;
        let epoch = state.locks.resume(device_id)?;
        if let Some(session) = state.sessions.get_mut(device_id) {
            session.emergency_stopped = false;
        }
        self.privacy_curtain.set_device_curtain(device_id, false);
        // Demote any global emergency stop / global curtain onto the remaining still-paused
        // devices so the resumed device is immediately usable while unresumed devices stay
        // stopped and curtained (SIM-13).
        let still_paused: Vec<String> = state
            .sessions
            .iter()
            .filter(|(id, s)| {
                id.as_str() != device_id
                    && (s.emergency_stopped || state.locks.get(id).is_some_and(|l| l.paused))
            })
            .map(|(id, _)| id.clone())
            .collect();
        let was_global_estop = state.emergency_stopped;
        for other_id in &still_paused {
            if was_global_estop && let Some(other) = state.sessions.get_mut(other_id) {
                other.emergency_stopped = true;
            }
            self.privacy_curtain.set_device_curtain(other_id, true);
        }
        state.emergency_stopped = false;
        self.privacy_curtain.set_global_curtain(false);
        Ok(epoch)
    }

    /// Demotes any global emergency stop onto remaining paused local sessions without resuming them.
    pub async fn demote_global_emergency_stop(&self) {
        let mut state = self.state.lock().await;
        if !state.emergency_stopped {
            return;
        }
        let still_paused: Vec<String> = state
            .sessions
            .iter()
            .filter(|(id, s)| s.emergency_stopped || state.locks.get(id).is_some_and(|l| l.paused))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &still_paused {
            if let Some(session) = state.sessions.get_mut(id) {
                session.emergency_stopped = true;
            }
            self.privacy_curtain.set_device_curtain(id, true);
        }
        state.emergency_stopped = false;
    }

    /// Resumes every local paused or emergency-stopped device and clears their per-device curtains
    /// without touching the shared global privacy curtain (used by [`Goat2PhoneAdapter::resume_all`]
    /// so the global curtain stays raised until sidecar resumes finish).
    pub async fn resume_all_local(&self) -> usize {
        let mut state = self.state.lock().await;
        let ids: Vec<String> = state.sessions.keys().cloned().collect();
        let mut resumed = 0usize;
        for id in &ids {
            let was_stopped = state.emergency_stopped
                || state.sessions.get(id).is_some_and(|s| s.emergency_stopped)
                || state.locks.get(id).is_some_and(|l| l.paused);
            let _ = state.locks.resume(id);
            if let Some(session) = state.sessions.get_mut(id) {
                session.emergency_stopped = false;
            }
            self.privacy_curtain.set_device_curtain(id, false);
            if was_stopped {
                resumed += 1;
            }
        }
        state.emergency_stopped = false;
        resumed
    }

    /// Resumes every local paused or emergency-stopped device and clears global/per-device curtains.
    pub async fn resume_all(&self) -> usize {
        let resumed = self.resume_all_local().await;
        self.privacy_curtain.set_global_curtain(false);
        resumed
    }

    pub async fn lock_state(&self, device_id: &str) -> Option<ControlLockState> {
        let state = self.state.lock().await;
        state.locks.get(device_id).cloned()
    }

    pub async fn is_tainted(&self, device_id: &str) -> Result<bool, PhoneError> {
        let state = self.state.lock().await;
        let session = state
            .sessions
            .get(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        Ok(session.taint.is_tainted())
    }

    pub async fn clear_taint(
        &self,
        device_id: &str,
        observed_snapshot_id: &SnapshotId,
    ) -> Result<(), PhoneError> {
        let mut state = self.state.lock().await;
        let session = state
            .sessions
            .get_mut(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        // Only the session's latest observation can clear taint: an older snapshot may predate the
        // action whose outcome is unknown.
        if session.taint.is_tainted()
            && session.last_observation.as_ref().map(|o| &o.snapshot_id)
                != Some(observed_snapshot_id)
        {
            return Err(PhoneError::StaleSnapshot {
                expected: "the latest post-taint observation".to_owned(),
                got: observed_snapshot_id.as_str().to_owned(),
            });
        }
        session.taint.clear_taint(observed_snapshot_id)
    }

    pub async fn stop_streams(&self, device_id: Option<&str>) -> Result<usize, PhoneError> {
        let targets: Vec<(String, Arc<dyn PhoneDriver>)> = {
            let state = self.state.lock().await;
            if let Some(id) = device_id {
                let s = state
                    .sessions
                    .get(id)
                    .ok_or_else(|| PhoneError::DeviceNotFound(id.to_owned()))?;
                vec![(id.to_owned(), Arc::clone(&s.driver))]
            } else {
                state
                    .sessions
                    .iter()
                    .map(|(id, s)| (id.clone(), Arc::clone(&s.driver)))
                    .collect()
            }
        };
        let mut stopped = 0usize;
        for (id, drv) in targets {
            drv.stop_streams(&id).await?;
            stopped += 1;
        }
        Ok(stopped)
    }

    /// Scoped emergency stop for a single `device_id` (SIM-13): pauses and bumps `control_epoch`
    /// only on `device_id`, raises only that device's privacy curtain, and releases HID/streams
    /// solely for `device_id` without disturbing unrelated devices.
    pub async fn emergency_stop_device_report(&self, device_id: &str) -> EmergencyStopReport {
        let started = Instant::now();
        let (stopped_devices, target) = {
            let mut state = self.state.lock().await;
            self.privacy_curtain.set_device_curtain(device_id, true);
            if let Some(session) = state.sessions.get_mut(device_id) {
                session.emergency_stopped = true;
                let driver = Arc::clone(&session.driver);
                let _ = state.locks.pause(device_id);
                (1usize, Some(driver))
            } else {
                let _ = state.locks.pause(device_id);
                (0usize, None)
            }
        };

        let mut errors = Vec::new();
        if let Some(driver) = target {
            let (hid_res, stream_res) = tokio::join!(
                tokio::time::timeout(ESTOP_OP_TIMEOUT, driver.release_hid(device_id)),
                tokio::time::timeout(ESTOP_OP_TIMEOUT, driver.stop_streams(device_id)),
            );
            if let Ok(Err(e)) = hid_res {
                errors.push(EmergencyStopDeviceError {
                    device_id: device_id.to_owned(),
                    error: format!("release_hid: {e}"),
                });
            } else if hid_res.is_err() {
                errors.push(EmergencyStopDeviceError {
                    device_id: device_id.to_owned(),
                    error: "release_hid timed out".to_owned(),
                });
            }
            if let Ok(Err(e)) = stream_res {
                errors.push(EmergencyStopDeviceError {
                    device_id: device_id.to_owned(),
                    error: format!("stop_streams: {e}"),
                });
            } else if stream_res.is_err() {
                errors.push(EmergencyStopDeviceError {
                    device_id: device_id.to_owned(),
                    error: "stop_streams timed out".to_owned(),
                });
            }
        }
        EmergencyStopReport {
            stopped_devices,
            elapsed_ms: started.elapsed().as_millis() as u64,
            privacy_curtain_active: self.privacy_curtain.is_active(device_id),
            errors,
        }
    }

    pub async fn emergency_stop_all_report(&self) -> EmergencyStopReport {
        let started = Instant::now();
        let (stopped_devices, targets) = {
            let mut state = self.state.lock().await;
            state.emergency_stopped = true;
            for (id, session) in state.sessions.iter_mut() {
                session.emergency_stopped = true;
                self.privacy_curtain.set_device_curtain(id, true);
            }
            self.privacy_curtain.set_global_curtain(true);
            let stopped_devices = state.locks.emergency_stop_all();
            let targets: Vec<(String, Arc<dyn PhoneDriver>)> = state
                .sessions
                .iter()
                .map(|(id, s)| (id.clone(), Arc::clone(&s.driver)))
                .collect();
            (stopped_devices, targets)
        };

        let mut join_set: JoinSet<(String, Vec<String>)> = JoinSet::new();
        for (dev_id, driver) in targets {
            join_set.spawn(async move {
                let (hid_res, stream_res) = tokio::join!(
                    tokio::time::timeout(ESTOP_OP_TIMEOUT, driver.release_hid(&dev_id)),
                    tokio::time::timeout(ESTOP_OP_TIMEOUT, driver.stop_streams(&dev_id)),
                );
                let mut errs = Vec::new();
                if let Ok(Err(e)) = hid_res {
                    errs.push(format!("release_hid: {e}"));
                } else if hid_res.is_err() {
                    errs.push("release_hid timed out".to_owned());
                }
                if let Ok(Err(e)) = stream_res {
                    errs.push(format!("stop_streams: {e}"));
                } else if stream_res.is_err() {
                    errs.push("stop_streams timed out".to_owned());
                }
                (dev_id, errs)
            });
        }
        let mut errors = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            if let Ok((dev_id, errs)) = joined {
                for error in errs {
                    errors.push(EmergencyStopDeviceError {
                        device_id: dev_id.clone(),
                        error,
                    });
                }
            }
        }
        EmergencyStopReport {
            stopped_devices,
            elapsed_ms: started.elapsed().as_millis() as u64,
            privacy_curtain_active: self.privacy_curtain.is_global_curtain(),
            errors,
        }
    }

    pub async fn begin_wait_auth(
        &self,
        device_id: &str,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<WaitAuthIssue, PhoneError> {
        let driver = {
            let state = self.state.lock().await;
            state
                .sessions
                .get(device_id)
                .map(|s| Arc::clone(&s.driver))
                .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?
        };
        let _ = driver.release_hid(device_id).await;
        let mut state = self.state.lock().await;
        let session = state
            .sessions
            .get_mut(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        let fg = session
            .last_observation
            .as_ref()
            .and_then(|o| o.foreground_bundle.clone());
        Ok(session
            .wait_auth
            .begin(device_id, fg.as_deref(), reason, timeout_ms))
    }

    pub async fn pending_wait_auth(
        &self,
        device_id: &str,
    ) -> Result<Option<WaitAuthChallenge>, PhoneError> {
        let state = self.state.lock().await;
        let session = state
            .sessions
            .get(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        Ok(session.wait_auth.pending_challenge().cloned())
    }

    /// Opens a `wait_auth` challenge only when none is pending (`Ok(None)` otherwise), checked and
    /// opened under one lock. Unlike [`Self::begin_wait_auth`] it leaves the HID release to the
    /// caller, so the caller can classify that release's outcome.
    pub async fn try_begin_wait_auth(
        &self,
        device_id: &str,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<Option<WaitAuthIssue>, PhoneError> {
        let mut state = self.state.lock().await;
        let session = state
            .sessions
            .get_mut(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        if session.wait_auth.is_pending() {
            return Ok(None);
        }
        let fg = session
            .last_observation
            .as_ref()
            .and_then(|o| o.foreground_bundle.clone());
        Ok(Some(session.wait_auth.begin(
            device_id,
            fg.as_deref(),
            reason,
            timeout_ms,
        )))
    }

    /// Withdraws the pending challenge `challenge_id` on `device_id` (see
    /// [`WaitAuthController::withdraw`]); `false` when it is no longer pending.
    pub async fn withdraw_wait_auth(&self, device_id: &str, challenge_id: &str) -> bool {
        let mut state = self.state.lock().await;
        state
            .sessions
            .get_mut(device_id)
            .is_some_and(|session| session.wait_auth.withdraw(challenge_id))
    }

    pub async fn resume_wait_auth(
        &self,
        device_id: &str,
        resume_token: &str,
        intent_digest: &str,
    ) -> CommandReceipt {
        let mut state = self.state.lock().await;
        let Some(session) = state.sessions.get_mut(device_id) else {
            return refused(
                None,
                "device_not_found",
                json!({ "method": "phone.resumeAuth", "deviceId": device_id }),
            );
        };
        let active_snapshot = session
            .last_observation
            .as_ref()
            .map(|o| o.snapshot_id.clone());
        match session
            .wait_auth
            .verify_and_consume(resume_token, intent_digest)
        {
            Ok(resumed) => CommandReceipt {
                verdict: CommandVerdict::Confirmed,
                effect: ActionEffect::Done,
                snapshot_id: active_snapshot,
                error_code: None,
                nothing_sent: false,
                detail: json!({
                    "method": "phone.resumeAuth",
                    "deviceId": device_id,
                    "challengeId": resumed.challenge_id,
                    "intentDigest": resumed.intent_digest,
                    "resumedAtMs": resumed.resumed_at_ms,
                }),
            },
            Err(rej) => CommandReceipt {
                verdict: rej.verdict(),
                effect: rej.effect(),
                snapshot_id: active_snapshot,
                error_code: Some(rej.error_code().to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.resumeAuth",
                    "deviceId": device_id,
                    "rejection": rej,
                }),
            },
        }
    }

    pub async fn dispatch_live_input(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
    ) -> Result<ActionEffect, PhoneError> {
        match &event {
            LiveInputEvent::TouchBegin { x, y, .. }
            | LiveInputEvent::TouchMove { x, y, .. }
            | LiveInputEvent::TouchEnd { x, y, .. }
                if !x.is_finite() || !y.is_finite() =>
            {
                return Err(PhoneError::InvalidArgument(
                    "live touch coordinates must be finite".to_owned(),
                ));
            }
            _ => {}
        }
        if self.privacy_curtain.is_active(device_id) {
            return Err(PhoneError::ControlLocked(
                "privacy curtain active; live input blocked".to_owned(),
            ));
        }

        let (driver, platform, last_obs, call_id) = {
            let mut state = self.state.lock().await;
            if state.emergency_stopped
                || state
                    .sessions
                    .get(device_id)
                    .is_some_and(|s| s.emergency_stopped)
            {
                return Err(PhoneError::ControlLocked(
                    "emergency stop is active; resume and re-claim control first".to_owned(),
                ));
            }
            state.locks.validate_epoch(device_id, control_epoch)?;
            let call_id = state.alloc_call_id();
            let session = state
                .sessions
                .get(device_id)
                .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
            if session.taint.is_tainted() {
                return Err(PhoneError::TaintedSession {
                    call_id: 0,
                    reason: "session is tainted; observe and clear_taint before live input"
                        .to_owned(),
                });
            }
            // Lifting a finger stays allowed during a handoff, so a touch already down can end.
            let lifts_touch = matches!(
                event,
                LiveInputEvent::TouchEnd { .. } | LiveInputEvent::TouchCancel { .. }
            );
            if session.wait_auth.is_pending() && !lifts_touch {
                return Err(PhoneError::ControlLocked(
                    "human authentication handoff is pending".to_owned(),
                ));
            }
            if let Some(obs) = session.last_observation.as_ref()
                && (obs.secure_screen_detected || obs.locked == Some(true))
            {
                return Err(PhoneError::ControlLocked(
                    "secure screen or lockscreen active; live input blocked".to_owned(),
                ));
            }
            (
                Arc::clone(&session.driver),
                session.descriptor.platform,
                session.last_observation.clone(),
                call_id,
            )
        };

        let policy_ctx = PolicyContext {
            device_id: device_id.to_owned(),
            platform,
            foreground_bundle: last_obs.as_ref().and_then(|o| o.foreground_bundle.clone()),
            allow_control: true,
            method: "live_input".to_owned(),
            is_mutating: true,
            secret_handle: None,
        };
        match self.policy_guard.evaluate(&policy_ctx) {
            PolicyDecision::Allow | PolicyDecision::RequireSecret { .. } => {}
            PolicyDecision::Deny { code, reason } => {
                return Err(PhoneError::PolicyDenied { code, reason });
            }
            PolicyDecision::RequireHuman { reason, .. } => {
                return Err(PhoneError::ControlLocked(reason));
            }
        }

        if let Some(obs) = last_obs.as_ref() {
            match &event {
                LiveInputEvent::TouchBegin { x, y, .. }
                | LiveInputEvent::TouchMove { x, y, .. }
                | LiveInputEvent::TouchEnd { x, y, .. }
                    if point_hits_secure_element(obs, *x, *y) =>
                {
                    return Err(PhoneError::PolicyDenied {
                        code: "secure_element_blocked".to_owned(),
                        reason: "touch intersects secure element".to_owned(),
                    });
                }
                LiveInputEvent::Text { .. } if has_secure_field(obs) => {
                    return Err(PhoneError::PolicyDenied {
                        code: "secure_field_requires_fill_secret".to_owned(),
                        reason: "secure field visible; use phone.fillSecret".to_owned(),
                    });
                }
                _ => {}
            }
        }

        let active_snapshot = last_obs.as_ref().map(|o| o.snapshot_id.clone());
        let outcome = driver
            .send_live_input(device_id, event, control_epoch)
            .await;
        if matches!(
            outcome,
            Ok(ActionEffect::Unknown) | Err(PhoneError::Transport(_))
        ) {
            let mut state = self.state.lock().await;
            if let Some(session) = state.sessions.get_mut(device_id) {
                session.taint.record_effect(
                    call_id,
                    control_epoch,
                    active_snapshot,
                    ActionEffect::Unknown,
                    "wire outcome unknown during live input",
                );
            }
        }
        outcome
    }

    /// One observation through the engine: the receipt the `Observe` command returns, with the
    /// session's last observation, orientation and lock state updated. Waits poll through this so a
    /// snapshot they return is the engine's current one.
    async fn observe_receipt(&self, device_id: &str, method: &'static str) -> CommandReceipt {
        let driver = {
            let state = self.state.lock().await;
            let Some(session) = state.sessions.get(device_id) else {
                return refused(
                    None,
                    "device_not_found",
                    json!({ "method": method, "deviceId": device_id }),
                );
            };
            Arc::clone(&session.driver)
        };
        match driver.observe(device_id).await {
            Ok(obs) => {
                let curtain_active = self.privacy_curtain.is_active(device_id);
                let snap = obs.snapshot_id.clone();
                let detail = json!({
                    "method": method,
                    "deviceId": obs.device_id,
                    "snapshotId": obs.snapshot_id,
                    "platform": obs.platform,
                    "orientation": obs.orientation,
                    "foregroundBundle": obs.foreground_bundle,
                    "locked": obs.locked,
                    "secureScreenDetected": obs.secure_screen_detected,
                    "privacyCurtainActive": curtain_active,
                    "elements": obs.elements,
                });
                let mut state = self.state.lock().await;
                if let Some(session) = state.sessions.get_mut(device_id) {
                    session.descriptor.orientation = obs.orientation;
                    session.descriptor.locked = obs.locked;
                    session.last_observation = Some(obs);
                }
                CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: Some(snap),
                    error_code: None,
                    nothing_sent: false,
                    detail,
                }
            }
            Err(err) => refused(
                None,
                error_code_for(&err),
                json!({ "method": method, "reason": err.to_string() }),
            ),
        }
    }

    pub async fn execute_one(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
    ) -> CommandReceipt {
        self.execute_one_with_secret_provider(target, command, None)
            .await
    }

    /// [Self::execute_one] with a per-call [`SecretProvider`] for `FillSecret` (a host-held
    /// one-use ref) in place of the engine's own provider. The provider is asked only after every
    /// fence passed, so a refused call never resolves (or spends) the secret.
    pub async fn execute_one_with_secret_provider(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
        secret_override: Option<Arc<dyn SecretProvider>>,
    ) -> CommandReceipt {
        let target = target.into();
        let device_id = target.device_id.as_str();
        let method = command.method_name();

        if let PhoneCommand::Observe = &command {
            return self.observe_receipt(device_id, method).await;
        }

        if let PhoneCommand::ReleaseHid = &command {
            let driver = {
                let state = self.state.lock().await;
                let Some(session) = state.sessions.get(device_id) else {
                    return refused(None, "device_not_found", json!({ "method": method }));
                };
                Arc::clone(&session.driver)
            };
            return match driver.release_hid(device_id).await {
                Ok(()) => CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: None,
                    error_code: None,
                    nothing_sent: false,
                    detail: json!({ "method": method }),
                },
                // Errors raised before anything reached the device are refusals; any other
                // failure (transport, driver) leaves the release's effect unknown.
                Err(
                    err @ (PhoneError::DeviceNotFound(_)
                    | PhoneError::InvalidArgument(_)
                    | PhoneError::Unimplemented(_)
                    | PhoneError::ControlLocked(_)
                    | PhoneError::StaleControlEpoch { .. }
                    | PhoneError::PolicyDenied { .. }),
                ) => refused(
                    None,
                    error_code_for(&err),
                    json!({ "method": method, "reason": err.to_string() }),
                ),
                Err(err) => {
                    // The release may have reached the device: taint the session so later input is
                    // refused until an observation taken after the release clears it.
                    self.record_release_taint(device_id, target.control_epoch.unwrap_or(0))
                        .await;
                    unverifiable(None, error_code_for(&err), method)
                }
            };
        }

        if let PhoneCommand::WaitStable {
            stable_ms,
            timeout_ms,
        } = &command
        {
            let driver = {
                let state = self.state.lock().await;
                let Some(session) = state.sessions.get(device_id) else {
                    return refused(None, "device_not_found", json!({ "method": method }));
                };
                Arc::clone(&session.driver)
            };
            let res = driver
                .send_command(
                    device_id,
                    DriverCommand::WaitStable {
                        stable_ms: *stable_ms,
                        timeout_ms: *timeout_ms,
                    },
                    target.control_epoch.unwrap_or(0),
                )
                .await;
            return match res {
                Ok(ActionEffect::Done) => CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: None,
                    error_code: None,
                    nothing_sent: false,
                    detail: json!({ "method": method, "stableMs": stable_ms }),
                },
                Ok(ActionEffect::NotSent) => {
                    refused(None, "wait_stable_not_sent", json!({ "method": method }))
                }
                Ok(ActionEffect::Unknown) => unverifiable(None, "unknown_outcome", method),
                Err(err) => refused(
                    None,
                    error_code_for(&err),
                    json!({ "method": method, "reason": err.to_string() }),
                ),
            };
        }

        if let PhoneCommand::WaitAuth { reason, timeout_ms } = &command {
            return match self.begin_wait_auth(device_id, reason, *timeout_ms).await {
                Ok(issue) => CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: None,
                    error_code: None,
                    nothing_sent: false,
                    detail: json!({
                        "method": method,
                        "challengeId": issue.challenge.challenge_id,
                        "intentDigest": issue.challenge.intent_digest,
                        "reason": issue.challenge.reason,
                        "timeoutMs": issue.challenge.timeout_ms,
                    }),
                },
                Err(err) => refused(
                    None,
                    error_code_for(&err),
                    json!({ "method": method, "reason": err.to_string() }),
                ),
            };
        }

        if let PhoneCommand::WaitFor { text, timeout_ms }
        | PhoneCommand::WaitGone { text, timeout_ms } = &command
        {
            let mode = if matches!(command, PhoneCommand::WaitFor { .. }) {
                crate::wait::WaitMode::Appear
            } else {
                crate::wait::WaitMode::Gone
            };
            let curtain = Arc::clone(&self.privacy_curtain);
            return crate::wait::wait_for_text(
                method,
                text,
                mode,
                *timeout_ms,
                || self.observe_receipt(device_id, "phone.observe"),
                || curtain.snapshot(device_id),
            )
            .await;
        }

        // Mutating commands below: enforce every safety fence fail-closed.
        let is_fill_secret = matches!(command, PhoneCommand::FillSecret { .. });
        if self.privacy_curtain.is_active(device_id) {
            return refused(
                None,
                "privacy_curtain_active",
                json!({ "method": method, "reason": "privacy curtain is active" }),
            );
        }

        let (driver, platform, last_obs, active_epoch, call_id) = {
            let mut state = self.state.lock().await;
            if state.emergency_stopped
                || state
                    .sessions
                    .get(device_id)
                    .is_some_and(|s| s.emergency_stopped)
            {
                return refused(None, "emergency_stopped", json!({ "method": method }));
            }
            let Some(lock) = state.locks.get(device_id).cloned() else {
                return refused(None, "device_not_found", json!({ "method": method }));
            };
            let active_epoch = if let Some(expected) = target.control_epoch {
                if let Err(denied) = state.locks.validate_epoch_detailed(device_id, expected) {
                    return refused(
                        None,
                        denied.error_code(),
                        json!({ "method": method, "reason": denied.to_string() }),
                    );
                }
                expected
            } else if lock.paused {
                return refused(None, "control_paused", json!({ "method": method }));
            } else if !lock.allow_control {
                return refused(None, "control_locked", json!({ "method": method }));
            } else {
                lock.control_epoch
            };
            let call_id = state.alloc_call_id();
            let Some(session) = state.sessions.get(device_id) else {
                return refused(None, "device_not_found", json!({ "method": method }));
            };
            if session.taint.is_tainted() {
                return refused(None, "tainted_session", json!({ "method": method }));
            }
            if session.wait_auth.is_pending() {
                return refused(None, "wait_auth_pending", json!({ "method": method }));
            }
            (
                Arc::clone(&session.driver),
                session.descriptor.platform,
                session.last_observation.clone(),
                active_epoch,
                call_id,
            )
        };

        let active_snapshot = last_obs.as_ref().map(|o| o.snapshot_id.clone());
        let secret_handle = match &command {
            PhoneCommand::FillSecret { handle, .. } => Some(handle.clone()),
            _ => None,
        };
        let policy_fg = match &command {
            PhoneCommand::OpenApp { bundle_id } => Some(bundle_id.clone()),
            _ => last_obs.as_ref().and_then(|o| o.foreground_bundle.clone()),
        };
        let policy_ctx = PolicyContext {
            device_id: device_id.to_owned(),
            platform,
            foreground_bundle: policy_fg,
            allow_control: true,
            method: method.to_owned(),
            is_mutating: true,
            secret_handle,
        };
        match self.policy_guard.evaluate(&policy_ctx) {
            PolicyDecision::Allow | PolicyDecision::RequireSecret { .. } => {}
            PolicyDecision::Deny { code, reason } => {
                let err_code = if code == "blocked_bundle" {
                    "blocked_bundle"
                } else {
                    "policy_denied"
                };
                return refused(
                    active_snapshot,
                    err_code,
                    json!({ "method": method, "code": code, "reason": reason }),
                );
            }
            PolicyDecision::RequireHuman { reason, .. } => {
                return refused(
                    active_snapshot,
                    "wait_auth_required",
                    json!({ "method": method, "reason": reason }),
                );
            }
        }

        if is_fill_secret {
            let PhoneCommand::FillSecret {
                handle,
                mode,
                snapshot_id,
                ..
            } = command
            else {
                unreachable!()
            };
            let Some(obs) = last_obs.as_ref() else {
                return refused(None, "no_active_snapshot", json!({ "method": method }));
            };
            if let Some(expected) = snapshot_id
                && expected != obs.snapshot_id
            {
                return refused(
                    active_snapshot,
                    "stale_snapshot",
                    json!({ "method": method }),
                );
            }
            let Some(provider) = secret_override.as_ref().or(self.secret_provider.as_ref()) else {
                if obs.locked != Some(true) && !has_secure_field(obs) {
                    return refused(
                        active_snapshot,
                        "no_secure_target_detected",
                        json!({ "method": method }),
                    );
                }
                return refused(
                    active_snapshot,
                    "secret_provider_unavailable",
                    json!({ "method": method }),
                );
            };
            let host_held = provider.requires_unlocked_device();
            if let Err(code) = fill_target_check(obs, host_held) {
                return refused(active_snapshot, code, json!({ "method": method }));
            }
            if host_held && !driver.capabilities().supports_zero_touch_secret {
                return refused(
                    active_snapshot,
                    "secret_fill_unsupported",
                    json!({ "method": method }),
                );
            }
            let _hold = self.privacy_curtain.acquire_device_hold(device_id);
            let scope = SecretAccessScope {
                device_id: device_id.to_owned(),
                platform,
                foreground_bundle: obs.foreground_bundle.clone(),
                operation: "fill_secret".to_owned(),
                target_field: None,
            };
            let secret = match provider.resolve(&handle, &scope).await {
                Ok(s) => s,
                Err(err) => {
                    return refused(
                        active_snapshot,
                        error_code_for(&err),
                        json!({
                            "method": method,
                            "secretHandle": handle.redacted_tag(),
                            "error": err.to_string(),
                        }),
                    );
                }
            };
            if host_held
                && let Err(code) = self
                    .fill_fences_still_hold(device_id, active_epoch, &obs.snapshot_id)
                    .await
            {
                drop(secret);
                return refused(active_snapshot, code, json!({ "method": method }));
            }
            let detail = json!({
                "method": method,
                "secret": handle.redacted_tag(),
                "mode": mode,
                "provider": provider.provider_id(),
            });
            let res = driver
                .fill_secret(device_id, mode, &obs.snapshot_id, &secret, active_epoch)
                .await;
            drop(secret);
            drop(_hold);
            // The driver held the plaintext: its error text never leaves the engine, only its code.
            let res = match res {
                Err(err) if !matches!(err, PhoneError::Transport(_)) => {
                    let code = error_code_for(&err);
                    drop(err);
                    return refused(active_snapshot, code, detail);
                }
                other => other,
            };
            return self
                .finalize_effect(
                    device_id,
                    method,
                    active_epoch,
                    call_id,
                    active_snapshot,
                    detail,
                    res,
                )
                .await;
        }

        let (driver_cmd, detail) = match command {
            PhoneCommand::Tap {
                ref_id,
                snapshot_id,
            } => {
                let (el_ref, el) =
                    match resolve_element(last_obs.as_ref(), &ref_id, snapshot_id.as_ref()) {
                        Ok(pair) => pair,
                        Err(code) => {
                            return refused(active_snapshot, code, json!({ "method": method }));
                        }
                    };
                if el.is_secure {
                    return refused(
                        active_snapshot,
                        "policy_denied",
                        json!({ "method": method, "refId": el_ref.ref_id }),
                    );
                }
                let detail = json!({
                    "method": method,
                    "refId": el_ref.ref_id,
                    "snapshotId": el_ref.snapshot_id,
                });
                (DriverCommand::Tap { target: el_ref }, detail)
            }
            PhoneCommand::Fill {
                ref_id,
                text,
                snapshot_id,
            } => {
                let (el_ref, el) =
                    match resolve_element(last_obs.as_ref(), &ref_id, snapshot_id.as_ref()) {
                        Ok(pair) => pair,
                        Err(code) => {
                            return refused(active_snapshot, code, json!({ "method": method }));
                        }
                    };
                if el.is_secure {
                    return refused(
                        active_snapshot,
                        "policy_denied",
                        json!({ "method": method, "refId": el_ref.ref_id }),
                    );
                }
                let detail = json!({
                    "method": method,
                    "refId": el_ref.ref_id,
                    "snapshotId": el_ref.snapshot_id,
                    "textLength": text.chars().count(),
                });
                (
                    DriverCommand::FillText {
                        target: el_ref,
                        text,
                    },
                    detail,
                )
            }
            PhoneCommand::Swipe {
                start_x,
                start_y,
                end_x,
                end_y,
                duration_ms,
            } => {
                if let Some(obs) = last_obs.as_ref() {
                    if obs.secure_screen_detected {
                        return refused(
                            active_snapshot,
                            "secure_screen_active",
                            json!({ "method": method }),
                        );
                    }
                    if point_hits_secure_element(obs, f64::from(start_x), f64::from(start_y))
                        || point_hits_secure_element(obs, f64::from(end_x), f64::from(end_y))
                    {
                        return refused(
                            active_snapshot,
                            "policy_denied",
                            json!({ "method": method }),
                        );
                    }
                }
                let detail = json!({
                    "method": method,
                    "startX": start_x,
                    "startY": start_y,
                    "endX": end_x,
                    "endY": end_y,
                    "durationMs": duration_ms,
                });
                (
                    DriverCommand::Swipe {
                        start_x,
                        start_y,
                        end_x,
                        end_y,
                        duration_ms,
                    },
                    detail,
                )
            }
            PhoneCommand::PressKey { key } => {
                let detail = json!({ "method": method, "key": key });
                (DriverCommand::PressKey { key }, detail)
            }
            PhoneCommand::Button { button } => {
                let detail = json!({ "method": method, "button": button });
                (DriverCommand::PressButton { button }, detail)
            }
            PhoneCommand::OpenApp { bundle_id } => {
                let detail = json!({ "method": method, "bundleId": bundle_id });
                (DriverCommand::OpenApp { bundle_id }, detail)
            }
            _ => unreachable!("non-mutating commands handled above"),
        };

        let res = driver
            .send_command(device_id, driver_cmd, active_epoch)
            .await;
        self.finalize_effect(
            device_id,
            method,
            active_epoch,
            call_id,
            active_snapshot,
            detail,
            res,
        )
        .await
    }

    /// Re-checks, after a host-held secret was resolved, that nothing changed while it resolved:
    /// no emergency stop, the same live control epoch (not paused, revoked or expired), no taint or
    /// pending wait-auth, and the observation the fill was checked against is still the latest.
    async fn fill_fences_still_hold(
        &self,
        device_id: &str,
        active_epoch: u64,
        snapshot_id: &SnapshotId,
    ) -> Result<(), &'static str> {
        let state = self.state.lock().await;
        if state.emergency_stopped
            || state
                .sessions
                .get(device_id)
                .is_some_and(|s| s.emergency_stopped)
        {
            return Err("emergency_stopped");
        }
        if let Err(denied) = state.locks.validate_epoch_detailed(device_id, active_epoch) {
            return Err(denied.error_code());
        }
        let Some(session) = state.sessions.get(device_id) else {
            return Err("device_not_found");
        };
        if session.taint.is_tainted() {
            return Err("tainted_session");
        }
        if session.wait_auth.is_pending() {
            return Err("wait_auth_pending");
        }
        match &session.last_observation {
            Some(latest) if &latest.snapshot_id == snapshot_id => Ok(()),
            _ => Err("stale_snapshot"),
        }
    }

    #[allow(clippy::too_many_arguments)] // -- internal helper tying effect receipt to taint state
    async fn finalize_effect(
        &self,
        device_id: &str,
        method: &'static str,
        control_epoch: u64,
        call_id: u64,
        active_snapshot: Option<SnapshotId>,
        detail: Value,
        outcome: Result<ActionEffect, PhoneError>,
    ) -> CommandReceipt {
        match outcome {
            Ok(ActionEffect::Done) => CommandReceipt {
                verdict: CommandVerdict::Confirmed,
                effect: ActionEffect::Done,
                snapshot_id: active_snapshot,
                error_code: None,
                nothing_sent: false,
                detail,
            },
            Ok(ActionEffect::NotSent) => refused(active_snapshot, "action_not_sent", detail),
            Ok(ActionEffect::Unknown) => {
                self.record_taint(
                    device_id,
                    call_id,
                    control_epoch,
                    active_snapshot.clone(),
                    "unknown action effect",
                )
                .await;
                unverifiable(active_snapshot, "unknown_action_effect", method)
            }
            Err(PhoneError::Transport(_)) => {
                self.record_taint(
                    device_id,
                    call_id,
                    control_epoch,
                    active_snapshot.clone(),
                    "transport error during command",
                )
                .await;
                unverifiable(active_snapshot, "transport_error", method)
            }
            Err(err) => refused(
                active_snapshot,
                error_code_for(&err),
                json!({ "method": method, "reason": err.to_string() }),
            ),
        }
    }

    async fn record_taint(
        &self,
        device_id: &str,
        call_id: u64,
        control_epoch: u64,
        snapshot_id: Option<SnapshotId>,
        reason: &str,
    ) {
        let mut state = self.state.lock().await;
        if let Some(session) = state.sessions.get_mut(device_id) {
            session.taint.record_effect(
                call_id,
                control_epoch,
                snapshot_id,
                ActionEffect::Unknown,
                reason,
            );
        }
    }

    /// Taints the session after a HID release whose outcome is unknown. The recovery boundary moves
    /// to the session's latest observation even when the session was already tainted, so only an
    /// observation taken after the release clears it.
    async fn record_release_taint(&self, device_id: &str, control_epoch: u64) {
        let mut state = self.state.lock().await;
        let call_id = state.alloc_call_id();
        if let Some(session) = state.sessions.get_mut(device_id) {
            let snapshot_id = session
                .last_observation
                .as_ref()
                .map(|o| o.snapshot_id.clone());
            session.taint.record_effect(
                call_id,
                control_epoch,
                snapshot_id,
                ActionEffect::Unknown,
                "HID release outcome unknown",
            );
        }
    }

    pub async fn execute_batch(
        &self,
        target: impl Into<CommandTarget>,
        request: BatchActionRequest,
    ) -> BatchActionReceipt {
        let target = target.into();
        crate::batch::run_batch_steps(request.steps, request.stop_on_failure, |step| {
            self.execute_one(target.clone(), step)
        })
        .await
    }
}

fn refused(snapshot_id: Option<SnapshotId>, code: &str, detail: Value) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id,
        error_code: Some(code.to_owned()),
        nothing_sent: true,
        detail,
    }
}

fn unverifiable(snapshot_id: Option<SnapshotId>, code: &str, method: &str) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Unverifiable,
        effect: ActionEffect::Unknown,
        snapshot_id,
        error_code: Some(code.to_owned()),
        nothing_sent: false,
        detail: json!({ "method": method, "tainted": true }),
    }
}

fn resolve_element<'a>(
    last_obs: Option<&'a Observation>,
    ref_id: &str,
    snapshot_id: Option<&SnapshotId>,
) -> Result<(ElementRef, &'a ObservedElement), &'static str> {
    let obs = last_obs.ok_or("no_active_snapshot")?;
    if let Some(expected) = snapshot_id
        && expected != &obs.snapshot_id
    {
        return Err("stale_snapshot");
    }
    let el = obs
        .elements
        .iter()
        .find(|e| e.element_ref.ref_id == ref_id)
        .ok_or("element_not_found")?;
    Ok((el.element_ref.clone(), el))
}

fn has_secure_field(obs: &Observation) -> bool {
    obs.elements.iter().any(|e| e.is_secure)
}

/// Foreground apps that render web pages: a host secret typed there could reach any site, past the
/// blocked-host checks the tab path applies to a trusted URL, so host-held fills refuse them.
const BROWSER_BUNDLES: &[&str] = &[
    "com.apple.mobilesafari",
    "com.apple.safariviewservice",
    "com.google.chrome.ios",
    "org.mozilla.ios.firefox",
    "org.mozilla.ios.focus",
    "com.microsoft.msedge",
    "com.brave.ios.browser",
    "com.duckduckgo.mobile.ios",
    "com.opera.operatouch",
    "com.android.chrome",
    "com.chrome.beta",
    "com.chrome.dev",
    "com.chrome.canary",
    "org.mozilla.firefox",
    "org.mozilla.firefox_beta",
    "org.mozilla.focus",
    "com.microsoft.emmx",
    "com.brave.browser",
    "com.duckduckgo.mobile.android",
    "com.opera.browser",
    "com.opera.mini.native",
    "com.sec.android.app.sbrowser",
    "com.vivaldi.browser",
    "com.kiwibrowser.browser",
    "com.google.android.googlequicksearchbox",
];

fn is_browser_bundle(bundle: &str) -> bool {
    let bundle = bundle.to_ascii_lowercase();
    BROWSER_BUNDLES.contains(&bundle.as_str())
}

/// Where a secret fill may go. Device-held aliases: a secure field or the lock-screen keypad.
/// Host-held refs: only an explicitly unlocked device, a secure field, and a known non-browser app.
fn fill_target_check(obs: &Observation, host_held: bool) -> Result<(), &'static str> {
    if !host_held {
        if obs.locked != Some(true) && !has_secure_field(obs) {
            return Err("no_secure_target_detected");
        }
        return Ok(());
    }
    if obs.locked != Some(false) {
        return Err("device_locked");
    }
    if !has_secure_field(obs) {
        return Err("no_secure_target_detected");
    }
    match obs.foreground_bundle.as_deref() {
        Some(bundle) if !bundle.trim().is_empty() && !is_browser_bundle(bundle) => Ok(()),
        _ => Err("secret_destination_refused"),
    }
}

fn point_hits_secure_element(obs: &Observation, x: f64, y: f64) -> bool {
    obs.elements.iter().any(|e| {
        e.is_secure
            && e.bounds.width > 0.0
            && e.bounds.height > 0.0
            && x >= e.bounds.x
            && x <= e.bounds.x + e.bounds.width
            && y >= e.bounds.y
            && y <= e.bounds.y + e.bounds.height
    })
}

fn error_code_for(err: &PhoneError) -> &'static str {
    match err {
        PhoneError::Unimplemented(_) => "unimplemented",
        PhoneError::StaleSnapshot { .. } => "stale_snapshot",
        PhoneError::PolicyDenied { code, .. } if code == "launch_rejected" => "launch_rejected",
        PhoneError::PolicyDenied { .. } => "policy_denied",
        PhoneError::TaintedSession { .. } => "tainted_session",
        PhoneError::ControlLocked(_) => "control_locked",
        PhoneError::StaleControlEpoch { .. } => "stale_control_epoch",
        PhoneError::SecretScopeMismatch { .. } => "secret_scope_mismatch",
        PhoneError::SecretNotFound(_) => "secret_not_found",
        PhoneError::SecretUnavailable(_) => "secret_unavailable",
        PhoneError::DeviceNotFound(_) => "device_not_found",
        PhoneError::InvalidArgument(_) => "invalid_argument",
        PhoneError::Transport(_) => "transport_error",
    }
}
