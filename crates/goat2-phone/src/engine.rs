//! Local in-process [`CommandEngine`] and deterministic [`MockPhoneDriver`] for hermetic
//! unit tests and injected [`PhoneDriver`] contracts without spawning an external sidecar.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::task::JoinSet;

use crate::guards::{
    ControlLockDenied, ControlLockLease, ControlLockState, ControlLockTable, DenylistPolicyGuard,
    EmergencyStopDeviceError, EmergencyStopReport, InMemorySecretProvider, NeutralPolicyGuard,
    PixelGuard, PrivacyCurtainGate, TaintTracker, UrlOpenPolicy, WaitAuthChallenge,
    WaitAuthController, WaitAuthIssue,
};
use crate::protocol::{
    ActionEffect, BatchActionReceipt, BatchActionRequest, BoundingBox, ClipboardCapabilityScope,
    CommandReceipt, CommandTarget, CommandVerdict, DeviceCapabilities, DeviceDescriptor,
    DriverCommand, ElementRef, FillSecretMode, LiveInputEvent, LockStateReport, Observation,
    ObservationMedia, ObservedElement, Orientation, PhoneCommand, PhoneDriver, PhoneError,
    Platform, PolicyContext, PolicyDecision, PolicyGuard, SecretAccessScope, SecretProvider,
    SecretValue, SnapshotId,
};

const ESTOP_OP_TIMEOUT: Duration = Duration::from_millis(80);

mod companion;
mod estop;
mod execution;
mod execution_fill;
mod execution_surface;
mod mock;
mod observation;
mod release;
use release::ReleaseFence;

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
    /// The releases of the finger, and whether one is still owed. No input runs before that.
    release: Arc<ReleaseFence>,
    /// A companion phone that connects to this host. Its session outlives the connection.
    companion: bool,
    /// False while a companion phone is away.
    online: bool,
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

    /// Tells the device's driver which control epoch may still reach the phone. Called in the
    /// critical section of every epoch change.
    fn sync_fence(&self, device_id: &str) {
        if let Some(session) = self.sessions.get(device_id) {
            let live = self
                .locks
                .get(device_id)
                .filter(|l| l.allow_control && !l.paused && !session.emergency_stopped)
                .map(|l| l.control_epoch);
            session.driver.fence_control(device_id, live);
        }
    }

    /// The refusal for a companion phone that is away, with the cause.
    fn away(&self, device_id: &str) -> Option<PhoneError> {
        let session = self.sessions.get(device_id)?;
        let cause = session.driver.disconnect_cause()?;
        Some(PhoneError::Disconnected { cause })
    }

    fn sync_all_fences(&self) {
        for id in self.sessions.keys() {
            self.sync_fence(id);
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
    sensitive_denylist: StdMutex<DenylistPolicyGuard>,
    url_policy: StdMutex<UrlOpenPolicy>,
    clipboard_scope: StdMutex<ClipboardCapabilityScope>,
    secret_provider: Option<Arc<dyn SecretProvider>>,
    paused_devices: StdMutex<BTreeSet<String>>,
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
            sensitive_denylist: StdMutex::new(DenylistPolicyGuard::default_sensitive()),
            url_policy: StdMutex::new(UrlOpenPolicy::default()),
            clipboard_scope: StdMutex::new(ClipboardCapabilityScope::None),
            secret_provider: None,
            paused_devices: StdMutex::new(BTreeSet::new()),
            _pixel_guard: PixelGuard::default(),
        }
    }

    pub(crate) fn note_device_paused(&self, device_id: &str, paused: bool) {
        let key = device_id.trim().to_ascii_lowercase();
        let mut set = self
            .paused_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if paused {
            set.insert(key);
        } else {
            set.remove(&key);
        }
    }

    pub(crate) fn clear_all_paused_devices(&self) {
        self.paused_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Synchronous lock-free check of whether `device_id` is currently paused in this engine's
    /// control lock table.
    pub fn is_device_paused(&self, device_id: &str) -> bool {
        let key = device_id.trim().to_ascii_lowercase();
        self.paused_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key)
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

    pub fn with_sensitive_denylist(self, denylist: DenylistPolicyGuard) -> Self {
        self.set_sensitive_denylist(denylist);
        self
    }

    pub fn set_sensitive_denylist(&self, denylist: DenylistPolicyGuard) {
        *self
            .sensitive_denylist
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = denylist;
    }

    pub fn is_protected_app(&self, bundle_id: &str) -> bool {
        self.sensitive_denylist
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_denied(bundle_id)
    }

    pub fn with_url_policy(self, url_policy: UrlOpenPolicy) -> Self {
        self.set_url_policy(url_policy);
        self
    }

    pub fn set_url_policy(&self, url_policy: UrlOpenPolicy) {
        *self.url_policy.lock().unwrap_or_else(|e| e.into_inner()) = url_policy;
    }

    pub fn with_clipboard_scope(self, scope: ClipboardCapabilityScope) -> Self {
        self.set_clipboard_scope(scope);
        self
    }

    pub fn set_clipboard_scope(&self, scope: ClipboardCapabilityScope) {
        *self
            .clipboard_scope
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = scope;
    }

    pub fn clipboard_scope(&self) -> ClipboardCapabilityScope {
        *self
            .clipboard_scope
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn url_policy(&self) -> UrlOpenPolicy {
        self.url_policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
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
                release: Arc::default(),
                companion: false,
                online: true,
            },
        );
        Self {
            state: Mutex::new(inner),
            privacy_curtain: Arc::new(PrivacyCurtainGate::new()),
            policy_guard: Arc::new(NeutralPolicyGuard),
            sensitive_denylist: StdMutex::new(DenylistPolicyGuard::default_sensitive()),
            url_policy: StdMutex::new(UrlOpenPolicy::default()),
            clipboard_scope: StdMutex::new(ClipboardCapabilityScope::None),
            secret_provider: Some(Arc::new(
                InMemorySecretProvider::with_default_mock_passcode(),
            )),
            paused_devices: StdMutex::new(BTreeSet::new()),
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
                release: Arc::default(),
                companion: false,
                online: true,
            },
        );
    }

    pub async fn list_devices(&self) -> Vec<DeviceDescriptor> {
        let state = self.state.lock().await;
        state
            .sessions
            .values()
            .filter(|s| s.online)
            .map(|s| s.descriptor.clone())
            .collect()
    }

    pub async fn default_device_id(&self) -> Result<String, PhoneError> {
        let state = self.state.lock().await;
        state
            .sessions
            .iter()
            .find(|(_, s)| !s.companion)
            .map(|(id, _)| id.clone())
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
        let lease = state.locks.claim(device_id, owner)?;
        state.sync_fence(device_id);
        Ok(lease)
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
        let lease = state.locks.grant_control(device_id, owner)?;
        state.sync_fence(device_id);
        Ok(lease)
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
            state.sync_fence(device_id);
            let driver = state.sessions.get(device_id).map(|s| {
                (
                    Arc::clone(&s.driver),
                    Arc::clone(&s.release),
                    s.release.owe(),
                )
            });
            (epoch, driver)
        };
        if let Some((drv, release, debt)) = driver {
            // When it fails, the next input makes up for it.
            let _ = release.settle_and_keep_awake(drv, device_id, debt).await;
        }
        Ok(epoch)
    }

    pub async fn revoke_control(&self, device_id: &str) -> Result<u64, PhoneError> {
        self.release_control(device_id, None, None)
            .await
            .map_err(PhoneError::from)
    }

    pub async fn pause(&self, device_id: &str) -> Result<u64, PhoneError> {
        let epoch = {
            let mut state = self.state.lock().await;
            let epoch = state.locks.pause(device_id)?;
            self.privacy_curtain.count_stop(Some(device_id));
            state.sync_fence(device_id);
            self.note_device_paused(device_id, true);
            if let Some(session) = state.sessions.get_mut(device_id) {
                session.release.owe();
            }
            epoch
        };
        self.settle_release(device_id).await;
        Ok(epoch)
    }

    pub async fn resume(&self, device_id: &str) -> Result<u64, PhoneError> {
        let mut state = self.state.lock().await;
        let epoch = state.locks.resume(device_id)?;
        self.note_device_paused(device_id, false);
        if let Some(session) = state.sessions.get_mut(device_id) {
            session.emergency_stopped = false;
        }
        state.sync_fence(device_id);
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

    /// Resumes `device_id` if present in this local engine, clearing any stale `paused_devices`
    /// entry and demoting any global emergency stop onto still-paused local devices. Returns
    /// `Ok(true)` when a local lock existed and was resumed, `Ok(false)` when not registered here.
    pub async fn resume_if_present(&self, device_id: &str) -> Result<bool, PhoneError> {
        match self.resume(device_id).await {
            Ok(_) => Ok(true),
            Err(PhoneError::DeviceNotFound(_)) => {
                self.note_device_paused(device_id, false);
                self.demote_global_emergency_stop().await;
                Ok(false)
            }
            Err(err) => Err(err),
        }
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
    /// without touching the shared global privacy curtain (used by [`crate::Goat2PhoneAdapter::resume_all`]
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
        state.sync_all_fences();
        self.clear_all_paused_devices();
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
}

mod helpers;
use helpers::*;
