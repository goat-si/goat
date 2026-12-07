use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex as StdMutex};

use phone_android::{AndroidDriver, AndroidDriverConfig};
use phone_daemon::engine::{CommandEngine, CommandTarget};
use phone_daemon::{
    ControlLockDenied, ControlLockLease, ControlLockState, EmergencyStopReport, MockPhoneDriver,
    PrivacyCurtainGate, default_ocr_provider,
};
use phone_guards::{PixelGuard, WaitAuthChallenge, WaitAuthIssue};
use phone_ios::{IosDriverConfig, PhysicalIosDriver};
use phone_protocol::{
    ActionEffect, BatchActionReceipt, BatchActionRequest, CommandReceipt, CommandVerdict,
    DeviceCapabilities, DeviceDescriptor, DigitizerEdge, LiveInputEvent, PhoneCommand, PhoneDriver,
    PhoneError, Platform, PolicyGuard, SecretProvider, SnapshotId, SwipeMotion,
};
use phone_sim::{SimDriver, SimDriverConfig};
use phone_vision::{OcrProvider, VisionPipeline};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::swipe::{
    CachedObservationGuard, build_paced_swipe_events, parse_cached_observation, point_in_box,
    swipe_error_code,
};

/// Configuration for [`Goat2PhoneAdapter`].
pub struct Goat2PhoneConfig {
    pub ios: IosDriverConfig,
    pub sim: SimDriverConfig,
    pub android: AndroidDriverConfig,
    pub pixel_guard: PixelGuard,
    pub policy_guard: Option<Arc<dyn PolicyGuard>>,
    pub secret_provider: Option<Arc<dyn SecretProvider>>,
    pub ocr_provider: Option<Arc<dyn OcrProvider>>,
    pub privacy_curtain: Option<Arc<PrivacyCurtainGate>>,
}

impl Default for Goat2PhoneConfig {
    fn default() -> Self {
        Self {
            ios: IosDriverConfig {
                enable_usb: true,
                enable_wifi_rsd: true,
                ..IosDriverConfig::default()
            },
            sim: SimDriverConfig::default(),
            android: AndroidDriverConfig::default(),
            pixel_guard: PixelGuard::default(),
            policy_guard: None,
            secret_provider: None,
            ocr_provider: None,
            privacy_curtain: None,
        }
    }
}

impl fmt::Debug for Goat2PhoneConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Goat2PhoneConfig")
            .field("ios", &self.ios)
            .field("sim", &self.sim)
            .field("android", &self.android)
            .field(
                "policy_guard",
                &self.policy_guard.as_ref().map(|g| g.profile_name()),
            )
            .field(
                "secret_provider",
                &self.secret_provider.as_ref().map(|p| p.provider_id()),
            )
            .field(
                "ocr_provider",
                &self.ocr_provider.as_ref().map(|p| p.provider_id()),
            )
            .finish()
    }
}

/// Non-fatal per-platform error recorded during [`Goat2PhoneAdapter::discover_devices`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformDiscoveryError {
    pub platform: Platform,
    pub error: String,
}

/// Aggregated device discovery and capability report across all configured platforms.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDiscoveryReport {
    pub devices: Vec<DeviceDescriptor>,
    pub capabilities: Vec<DeviceCapabilities>,
    #[serde(default)]
    pub errors: Vec<PlatformDiscoveryError>,
}

/// Typed swipe request supporting 60Hz host-paced kinematics (`Flick` vs `Place`) and
/// system edge origin hints (`DigitizerEdge`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwipeRequest {
    pub start_x: f64,
    pub start_y: f64,
    pub end_x: f64,
    pub end_y: f64,
    pub duration_ms: u64,
    #[serde(default)]
    pub motion: SwipeMotion,
    #[serde(default)]
    pub edge: DigitizerEdge,
}

/// Alias matching the GOAT 2 Tier-1 runtime naming in PR-11 specs.
pub type Goat2PhoneRuntime = Goat2PhoneAdapter;

/// Thread-safe Layer-2 adapter bridging GOAT 2 host subsystems to `agent-iphone`.
pub struct Goat2PhoneAdapter {
    engine: Arc<CommandEngine>,
    privacy_curtain: Arc<PrivacyCurtainGate>,
    ios_driver: Arc<PhysicalIosDriver>,
    sim_driver: Arc<SimDriver>,
    android_driver: Arc<AndroidDriver>,
    vision: VisionPipeline<Arc<dyn OcrProvider>>,
    /// Fail-closed taint shadow for multi-step paced swipes interrupted after `TouchBegin`.
    adapter_tainted: StdMutex<BTreeMap<String, Option<SnapshotId>>>,
    /// Latest observation summary cached on `observe()` for pre-TouchBegin secure-screen
    /// and endpoint AX hit-test screening.
    last_observed: StdMutex<BTreeMap<String, CachedObservationGuard>>,
}

impl fmt::Debug for Goat2PhoneAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Goat2PhoneAdapter")
            .field("policy_profile", &self.engine.policy_profile())
            .field("ocr_provider", &self.vision.provider().provider_id())
            .field("global_curtain", &self.privacy_curtain.is_global_curtain())
            .finish()
    }
}

impl Default for Goat2PhoneAdapter {
    fn default() -> Self {
        Self::new(Goat2PhoneConfig::default())
    }
}

impl Goat2PhoneAdapter {
    /// Builds a production [`Goat2PhoneAdapter`] with physical iOS, Simulator, Android,
    /// and platform Vision OCR drivers ready for discovery and execution.
    pub fn new(config: Goat2PhoneConfig) -> Self {
        let ios_driver = Arc::new(PhysicalIosDriver::new(config.ios.clone()));
        Self::with_ios_driver(config, ios_driver)
    }

    /// Builds a [`Goat2PhoneAdapter`] using an explicitly injected [`PhysicalIosDriver`]
    /// (e.g., backed by a contract or mock `IosTransport` in tests).
    pub fn with_ios_driver(config: Goat2PhoneConfig, ios_driver: Arc<PhysicalIosDriver>) -> Self {
        let privacy_curtain = config
            .privacy_curtain
            .unwrap_or_else(|| Arc::new(PrivacyCurtainGate::new()));
        let ocr_provider = config.ocr_provider.unwrap_or_else(default_ocr_provider);
        let vision = VisionPipeline::new(Arc::clone(&ocr_provider));

        let mut engine = CommandEngine::new()
            .with_privacy_curtain(Arc::clone(&privacy_curtain))
            .with_pixel_guard(config.pixel_guard);
        if let Some(policy) = config.policy_guard {
            engine = engine.with_policy_guard(policy);
        }
        if let Some(secrets) = config.secret_provider {
            engine = engine.with_secret_provider(secrets);
        }

        let sim_driver = Arc::new(SimDriver::new(config.sim));
        let android_driver = Arc::new(AndroidDriver::new(config.android));

        Self {
            engine: Arc::new(engine),
            privacy_curtain,
            ios_driver,
            sim_driver,
            android_driver,
            vision,
            adapter_tainted: StdMutex::new(BTreeMap::new()),
            last_observed: StdMutex::new(BTreeMap::new()),
        }
    }

    /// Creates a deterministic adapter backed by the provided [`MockPhoneDriver`].
    pub fn with_mock(driver: Arc<MockPhoneDriver>) -> Self {
        let engine = CommandEngine::with_mock(driver);
        let privacy_curtain = engine.privacy_curtain();
        let ocr_provider = default_ocr_provider();
        Self {
            engine: Arc::new(engine),
            privacy_curtain,
            ios_driver: Arc::new(PhysicalIosDriver::new(IosDriverConfig::default())),
            sim_driver: Arc::new(SimDriver::new(SimDriverConfig::default())),
            android_driver: Arc::new(AndroidDriver::new(AndroidDriverConfig::default())),
            vision: VisionPipeline::new(ocr_provider),
            adapter_tainted: StdMutex::new(BTreeMap::new()),
            last_observed: StdMutex::new(BTreeMap::new()),
        }
    }

    /// Creates a deterministic adapter with a default [`MockPhoneDriver`] and returns both.
    pub fn with_mock_default() -> (Self, Arc<MockPhoneDriver>) {
        let driver = Arc::new(MockPhoneDriver::default());
        let adapter = Self::with_mock(Arc::clone(&driver));
        (adapter, driver)
    }

    /// Replaces the active OCR provider inside the underlying [`CommandEngine`].
    pub async fn set_ocr_provider(&self, provider: Arc<dyn OcrProvider>) {
        self.engine.set_ocr_provider(provider).await;
    }

    /// Registers an explicit device descriptor and [`PhoneDriver`] into the runtime.
    pub async fn register_device_driver(
        &self,
        descriptor: DeviceDescriptor,
        driver: Arc<dyn PhoneDriver>,
    ) {
        self.engine.register_device_driver(descriptor, driver).await;
    }

    /// Discovers connected devices across Physical iOS, iOS Simulator, and Android in parallel,
    /// registering every discovered device into [`CommandEngine`] so callers can immediately
    /// observe, claim control, and act on them.
    pub async fn discover_devices(&self) -> DeviceDiscoveryReport {
        let (ios_res, sim_res, android_res) = tokio::join!(
            self.ios_driver.list_devices(),
            self.sim_driver.list_devices(),
            self.android_driver.list_devices(),
        );

        let mut errors = Vec::new();

        match ios_res {
            Ok(devices) => {
                for desc in devices {
                    let drv: Arc<dyn PhoneDriver> =
                        Arc::clone(&self.ios_driver) as Arc<dyn PhoneDriver>;
                    self.engine.register_device_driver(desc, drv).await;
                }
            }
            Err(err) => errors.push(PlatformDiscoveryError {
                platform: Platform::PhysicalIos,
                error: err.to_string(),
            }),
        }

        match sim_res {
            Ok(devices) => {
                for desc in devices {
                    let drv: Arc<dyn PhoneDriver> =
                        Arc::clone(&self.sim_driver) as Arc<dyn PhoneDriver>;
                    self.engine.register_device_driver(desc, drv).await;
                }
            }
            Err(err) => errors.push(PlatformDiscoveryError {
                platform: Platform::IosSimulator,
                error: err.to_string(),
            }),
        }

        match android_res {
            Ok(devices) => {
                for desc in devices {
                    let drv: Arc<dyn PhoneDriver> =
                        Arc::clone(&self.android_driver) as Arc<dyn PhoneDriver>;
                    self.engine.register_device_driver(desc, drv).await;
                }
            }
            Err(err) => errors.push(PlatformDiscoveryError {
                platform: Platform::PhysicalAndroid,
                error: err.to_string(),
            }),
        }

        DeviceDiscoveryReport {
            devices: self.engine.list_devices().await,
            capabilities: self.capabilities(),
            errors,
        }
    }

    /// Lists all currently registered devices in deterministic ID order.
    pub async fn list_devices(&self) -> Vec<DeviceDescriptor> {
        self.engine.list_devices().await
    }

    /// Returns the default registered device ID when a single target is implied.
    pub async fn default_device_id(&self) -> Result<String, PhoneError> {
        self.engine.default_device_id().await
    }

    /// Returns honest capability descriptors for the built-in Layer-1 drivers.
    pub fn capabilities(&self) -> Vec<DeviceCapabilities> {
        vec![
            self.ios_driver.capabilities(),
            self.sim_driver.capabilities(),
            self.android_driver.capabilities(),
        ]
    }

    /// Builds a structured capability, device, lock, policy, and secret-alias summary.
    pub async fn describe_summary(&self, device_id: Option<&str>) -> Value {
        self.engine.describe_summary(device_id).await
    }

    /// Claims exclusive control on `device_id` when unheld (fails closed if another owner holds it).
    pub async fn claim_control(
        &self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        self.engine.claim_control(device_id, owner).await
    }

    /// Grants exclusive control on `device_id` to `owner` (preempting any prior holder).
    pub async fn grant_control(
        &self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, PhoneError> {
        self.engine.grant_control(device_id, owner).await
    }

    /// Renews an active control lease for `owner` at `expected_epoch`.
    pub async fn renew_control(
        &self,
        device_id: &str,
        owner: &str,
        expected_epoch: u64,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        self.engine
            .renew_control(device_id, owner, expected_epoch)
            .await
    }

    /// Releases an active control lease on `device_id`.
    pub async fn release_control(
        &self,
        device_id: &str,
        owner: Option<&str>,
        expected_epoch: Option<u64>,
    ) -> Result<u64, ControlLockDenied> {
        self.engine
            .release_control(device_id, owner, expected_epoch)
            .await
    }

    /// Revokes control on `device_id`, returning it to read-only mode.
    pub async fn revoke_control(&self, device_id: &str) -> Result<u64, PhoneError> {
        self.engine.revoke_control(device_id).await
    }

    /// Pauses `device_id` and bumps `control_epoch` to fence any in-flight writers.
    pub async fn pause(&self, device_id: &str) -> Result<u64, PhoneError> {
        self.engine.pause(device_id).await
    }

    /// Resumes a paused device (stays read-only until control is re-granted).
    pub async fn resume(&self, device_id: &str) -> Result<u64, PhoneError> {
        self.engine.resume(device_id).await
    }

    /// Returns the current [`ControlLockState`] for `device_id`.
    pub async fn lock_state(&self, device_id: &str) -> Option<ControlLockState> {
        self.engine.lock_state(device_id).await
    }

    fn is_adapter_tainted(&self, device_id: &str) -> bool {
        self.adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(device_id)
    }

    fn mark_adapter_tainted(&self, device_id: &str) {
        let snap = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .and_then(|o| o.snapshot_id.clone());
        self.adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned(), snap);
    }

    /// Returns whether `device_id` is tainted after an [`ActionEffect::Unknown`].
    pub async fn is_tainted(&self, device_id: &str) -> Result<bool, PhoneError> {
        let engine_tainted = self.engine.is_tainted(device_id).await?;
        Ok(engine_tainted || self.is_adapter_tainted(device_id))
    }

    /// Clears session taint only when presented with a fresh post-taint [`SnapshotId`].
    pub async fn clear_taint(
        &self,
        device_id: &str,
        observed_snapshot_id: &SnapshotId,
    ) -> Result<(), PhoneError> {
        {
            let tainted = self
                .adapter_tainted
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(tainted_at) = tainted.get(device_id)
                && tainted_at.as_ref() == Some(observed_snapshot_id)
            {
                return Err(PhoneError::StaleSnapshot {
                    expected: "fresh post-taint observation snapshot".to_owned(),
                    got: observed_snapshot_id.as_str().to_owned(),
                });
            }
        }
        self.engine
            .clear_taint(device_id, observed_snapshot_id)
            .await?;
        self.adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(device_id);
        Ok(())
    }

    /// Atomically emergency-stops every registered device: bumps epochs, activates the
    /// global Privacy Curtain, releases HID, and stops active streams concurrently.
    pub async fn emergency_stop_all(&self) -> EmergencyStopReport {
        self.engine.emergency_stop_all_report().await
    }

    /// Stops active media streams on a single device (or all devices when `None`).
    pub async fn stop_streams(&self, device_id: Option<&str>) -> Result<usize, PhoneError> {
        self.engine.stop_streams(device_id).await
    }

    /// Opens a host-owned `wait_auth` handoff challenge on `device_id`, releasing HID first.
    pub async fn begin_wait_auth(
        &self,
        device_id: &str,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<WaitAuthIssue, PhoneError> {
        self.engine
            .begin_wait_auth(device_id, reason, timeout_ms)
            .await
    }

    /// Returns the pending [`WaitAuthChallenge`] metadata for `device_id`, if any.
    pub async fn pending_wait_auth(
        &self,
        device_id: &str,
    ) -> Result<Option<WaitAuthChallenge>, PhoneError> {
        self.engine.pending_wait_auth(device_id).await
    }

    /// Verifies and consumes a one-time host `resume_token` bound to `intent_digest`.
    pub async fn resume_wait_auth(
        &self,
        device_id: &str,
        resume_token: &str,
        intent_digest: &str,
    ) -> CommandReceipt {
        self.engine
            .resume_wait_auth(device_id, resume_token, intent_digest)
            .await
    }

    /// Captures a fresh observation with `PixelGuard`, `VisionPipeline` OCR fusion,
    /// secure-screen scrubbing, and Privacy Curtain enforcement.
    pub async fn observe(&self, target: impl Into<CommandTarget>) -> CommandReceipt {
        let target = target.into();
        let device_id = target.device_id.clone();
        let receipt = self.engine.execute_one(target, PhoneCommand::Observe).await;
        if receipt.verdict == CommandVerdict::Confirmed {
            let guard = parse_cached_observation(&receipt);
            self.last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(device_id, guard);
        }
        receipt
    }

    /// Executes a single [`PhoneCommand`] with full epoch, taint, policy, and secret guards.
    pub async fn act(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
    ) -> CommandReceipt {
        let target = target.into();
        if command.is_mutating() && self.is_adapter_tainted(&target.device_id) {
            return CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("tainted_session".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": command.method_name(),
                    "reason": "session is tainted; observe and clear_taint before mutating",
                }),
            };
        }
        let device_id = target.device_id.clone();
        let is_observe = matches!(command, PhoneCommand::Observe);
        let receipt = self.engine.execute_one(target, command).await;
        if is_observe && receipt.verdict == CommandVerdict::Confirmed {
            let guard = parse_cached_observation(&receipt);
            self.last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(device_id, guard);
        }
        receipt
    }

    /// Executes an ordered fail-closed batch of [`PhoneCommand`] steps.
    pub async fn act_batch(
        &self,
        target: impl Into<CommandTarget>,
        request: BatchActionRequest,
    ) -> BatchActionReceipt {
        let target = target.into();
        if request.steps.iter().any(PhoneCommand::is_mutating)
            && self.is_adapter_tainted(&target.device_id)
        {
            return BatchActionReceipt {
                completed_steps: 0,
                total_steps: request.steps.len(),
                halted: true,
                final_verdict: CommandVerdict::Refused,
                receipts: vec![CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("tainted_session".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.batch",
                        "reason": "session is tainted; observe and clear_taint before batch",
                    }),
                }],
            };
        }
        self.engine.execute_batch(target, request).await
    }

    /// Executes a swipe with explicit 60Hz `sleep_until` kinematics (`SwipeMotion::Flick`
    /// or `SwipeMotion::Place`) and [`DigitizerEdge`] origin hints.
    ///
    /// Edge/place swipes route strictly through [`CommandEngine::dispatch_live_input`] so
    /// every step enforces `PolicyGuard`, `PrivacyCurtainGate`, `secure_screen_detected`,
    /// `wait_auth`, `incoming_call_active`, `emergency_stopped`, `control_epoch`, cached AX
    /// hit-testing, and mandatory fail-closed tainting on `ActionEffect::Unknown`.
    pub async fn swipe_with_options(
        &self,
        target: impl Into<CommandTarget>,
        request: SwipeRequest,
    ) -> CommandReceipt {
        let target = target.into();
        if ![
            request.start_x,
            request.start_y,
            request.end_x,
            request.end_y,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("invalid_argument".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.swipe",
                    "reason": "swipe coordinates must be finite",
                }),
            };
        }

        if self.is_adapter_tainted(&target.device_id) {
            return CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("tainted_session".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.swipe",
                    "reason": "session is tainted; observe and clear_taint before swipe",
                }),
            };
        }

        if request.edge != DigitizerEdge::None || request.motion != SwipeMotion::Flick {
            let Some(lock) = self.engine.lock_state(&target.device_id).await else {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("device_not_found".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.swipe",
                        "reason": "device lock state unavailable",
                    }),
                };
            };
            if lock.paused || !lock.allow_control {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some(if lock.paused {
                        "device_paused".to_owned()
                    } else {
                        "control_locked".to_owned()
                    }),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.swipe",
                        "controlEpoch": lock.control_epoch,
                    }),
                };
            }
            let active_epoch = match target.control_epoch {
                Some(expected) if expected != lock.control_epoch => {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("stale_control_epoch".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.swipe",
                            "expectedEpoch": expected,
                            "currentEpoch": lock.control_epoch,
                        }),
                    };
                }
                Some(expected) => expected,
                None => lock.control_epoch,
            };

            if let Some(cached) = self
                .last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&target.device_id)
                .cloned()
            {
                if cached.secure_screen_detected || cached.locked == Some(true) {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: cached.snapshot_id,
                        error_code: Some("control_locked".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.swipe",
                            "reason": "secure screen or lockscreen active; swipe blocked",
                        }),
                    };
                }
                for (px, py) in [
                    (request.start_x, request.start_y),
                    (request.end_x, request.end_y),
                ] {
                    if cached.secure_boxes.iter().any(|b| point_in_box(px, py, b)) {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: cached.snapshot_id,
                            error_code: Some("policy_denied".to_owned()),
                            nothing_sent: true,
                            detail: json!({
                                "method": "phone.swipe",
                                "reason": "swipe endpoint intersects a secure element; blocked",
                            }),
                        };
                    }
                }
            }

            let duration_ms = request.duration_ms.clamp(60, 5_000);
            let start_instant = tokio::time::Instant::now();

            match self
                .engine
                .dispatch_live_input(
                    &target.device_id,
                    active_epoch,
                    LiveInputEvent::TouchBegin {
                        contact_id: 0,
                        x: request.start_x,
                        y: request.start_y,
                        edge: request.edge,
                    },
                )
                .await
            {
                Ok(ActionEffect::Done) => {}
                Ok(ActionEffect::NotSent) => {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("swipe_not_sent".to_owned()),
                        nothing_sent: true,
                        detail: json!({ "method": "phone.swipe" }),
                    };
                }
                Ok(ActionEffect::Unknown) => {
                    self.mark_adapter_tainted(&target.device_id);
                    return CommandReceipt {
                        verdict: CommandVerdict::Unverifiable,
                        effect: ActionEffect::Unknown,
                        snapshot_id: None,
                        error_code: Some("swipe_effect_unknown".to_owned()),
                        nothing_sent: false,
                        detail: json!({ "method": "phone.swipe" }),
                    };
                }
                Err(PhoneError::Unimplemented(_)) => {
                    return self
                        .engine
                        .execute_one(
                            target,
                            PhoneCommand::Swipe {
                                start_x: request.start_x.round() as i32,
                                start_y: request.start_y.round() as i32,
                                end_x: request.end_x.round() as i32,
                                end_y: request.end_y.round() as i32,
                                duration_ms,
                            },
                        )
                        .await;
                }
                Err(PhoneError::Transport(reason)) => {
                    self.mark_adapter_tainted(&target.device_id);
                    return CommandReceipt {
                        verdict: CommandVerdict::Unverifiable,
                        effect: ActionEffect::Unknown,
                        snapshot_id: None,
                        error_code: Some("transport_error".to_owned()),
                        nothing_sent: false,
                        detail: json!({
                            "method": "phone.swipe",
                            "reason": reason,
                        }),
                    };
                }
                Err(err) => {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some(swipe_error_code(&err).to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.swipe",
                            "reason": err.to_string(),
                        }),
                    };
                }
            }

            let move_events = build_paced_swipe_events(&request, duration_ms);

            for (due, event) in move_events {
                tokio::time::sleep_until(start_instant + due).await;
                match self
                    .engine
                    .dispatch_live_input(&target.device_id, active_epoch, event)
                    .await
                {
                    Ok(ActionEffect::Done) => {}
                    other => {
                        let _ = self
                            .engine
                            .dispatch_live_input(
                                &target.device_id,
                                active_epoch,
                                LiveInputEvent::TouchCancel { contact_id: 0 },
                            )
                            .await;
                        self.mark_adapter_tainted(&target.device_id);
                        let reason = match other {
                            Ok(ActionEffect::Unknown) => {
                                "wire outcome unknown mid-swipe; touch cancelled".to_owned()
                            }
                            Ok(ActionEffect::NotSent) => {
                                "mid-swipe step refused after touch began; touch cancelled"
                                    .to_owned()
                            }
                            Ok(ActionEffect::Done) => unreachable!(),
                            Err(err) => err.to_string(),
                        };
                        return CommandReceipt {
                            verdict: CommandVerdict::Unverifiable,
                            effect: ActionEffect::Unknown,
                            snapshot_id: None,
                            error_code: Some("swipe_effect_unknown".to_owned()),
                            nothing_sent: false,
                            detail: json!({
                                "method": "phone.swipe",
                                "reason": reason,
                            }),
                        };
                    }
                }
            }

            return CommandReceipt {
                verdict: CommandVerdict::Confirmed,
                effect: ActionEffect::Done,
                snapshot_id: None,
                error_code: None,
                nothing_sent: false,
                detail: json!({
                    "method": "phone.swipe",
                    "motion": request.motion,
                    "edge": request.edge,
                    "durationMs": duration_ms,
                }),
            };
        }

        self.engine
            .execute_one(
                target,
                PhoneCommand::Swipe {
                    start_x: request.start_x.round() as i32,
                    start_y: request.start_y.round() as i32,
                    end_x: request.end_x.round() as i32,
                    end_y: request.end_y.round() as i32,
                    duration_ms: request.duration_ms.clamp(60, 5_000),
                },
            )
            .await
    }

    /// Dispatches a low-latency 60Hz interactive live input event (`touchBegin`/`touchMove`/
    /// `touchEnd`/`touchCancel`/`button`/`text`) enforcing `control_epoch`,
    /// [`PrivacyCurtainGate`], [`PolicyGuard`], taint, and cached AX hit-test without
    /// triggering per-event full AX or LockState scans.
    pub async fn send_live_input(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
    ) -> Result<ActionEffect, PhoneError> {
        if self.is_adapter_tainted(device_id) {
            return Err(PhoneError::TaintedSession {
                call_id: 0,
                reason: "session is tainted; observe and clear_taint before live input".to_owned(),
            });
        }
        self.engine
            .dispatch_live_input(device_id, control_epoch, event)
            .await
    }

    /// Returns a handle to the shared [`PrivacyCurtainGate`].
    pub fn privacy_curtain(&self) -> Arc<PrivacyCurtainGate> {
        Arc::clone(&self.privacy_curtain)
    }

    /// Returns a reference to the underlying [`PhysicalIosDriver`].
    pub fn physical_ios_driver(&self) -> &Arc<PhysicalIosDriver> {
        &self.ios_driver
    }

    /// Returns a reference to the underlying [`SimDriver`].
    pub fn sim_driver(&self) -> &Arc<SimDriver> {
        &self.sim_driver
    }

    /// Returns a reference to the underlying [`AndroidDriver`].
    pub fn android_driver(&self) -> &Arc<AndroidDriver> {
        &self.android_driver
    }

    /// Returns a reference to the active [`VisionPipeline`].
    pub fn vision_pipeline(&self) -> &VisionPipeline<Arc<dyn OcrProvider>> {
        &self.vision
    }

    /// Returns a reference to the wrapped [`CommandEngine`].
    pub fn command_engine(&self) -> &Arc<CommandEngine> {
        &self.engine
    }
}
