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

mod execution;
mod mock;
mod observation;

pub use mock::MockPhoneDriver;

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

    pub(crate) async fn supports_hevc_stream(&self, device_id: &str) -> Option<bool> {
        let state = self.state.lock().await;
        let session = state.sessions.get(device_id)?;
        Some(session.driver.capabilities().supports_hevc_stream)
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
}

mod helpers;
use helpers::*;
