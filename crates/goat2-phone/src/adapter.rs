use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};

use serde_json::{Value, json};

pub use crate::adapter_helpers::{
    DeviceDiscoveryReport, PlatformDiscoveryError, SwipeRequest, select_preferred_device_id,
};
use crate::adapter_helpers::{redact_batch_receipts, sidecar_error_receipt};
use crate::cover::CoverRecheck;
use crate::engine::{CommandEngine, MockPhoneDriver, default_sidecar_capabilities};
use crate::guards::{
    ControlLockDenied, ControlLockLease, ControlLockState, DenylistPolicyGuard,
    EmergencyStopReport, PixelGuard, PrivacyCurtainGate, WaitAuthChallenge, WaitAuthIssue,
};
use crate::protocol::{
    ActionEffect, BatchActionReceipt, BatchActionRequest, CommandReceipt, CommandTarget,
    CommandVerdict, DeviceCapabilities, DeviceDescriptor, DigitizerEdge, LiveInputEvent,
    PhoneCommand, PhoneDriver, PhoneError, Platform, PolicyContext, PolicyDecision, PolicyGuard,
    SecretAccessScope, SecretProvider, SnapshotId, SwipeMotion,
};
use crate::sidecar::{
    PhysicalIosSidecarHandle, SidecarConfig, SidecarDaemonProvider, SidecarTransport,
};
use crate::swipe::{
    CachedObservationGuard, apply_cached_observation_to_describe, build_paced_swipe_events,
    parse_cached_observation, point_in_box, swipe_error_code,
};

/// Configuration for [`Goat2PhoneAdapter`].
#[derive(Default)]
pub struct Goat2PhoneConfig {
    pub sidecar: SidecarConfig,
    pub pixel_guard: PixelGuard,
    pub policy_guard: Option<Arc<dyn PolicyGuard>>,
    pub secret_provider: Option<Arc<dyn SecretProvider>>,
    pub privacy_curtain: Option<Arc<PrivacyCurtainGate>>,
}

impl fmt::Debug for Goat2PhoneConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Goat2PhoneConfig")
            .field("sidecar", &self.sidecar)
            .field(
                "policy_guard",
                &self.policy_guard.as_ref().map(|g| g.profile_name()),
            )
            .field(
                "secret_provider",
                &self.secret_provider.as_ref().map(|p| p.provider_id()),
            )
            .finish()
    }
}

/// Alias matching the GOAT 2 Tier-1 runtime naming in PR-11 specs.
pub type Goat2PhoneRuntime = Goat2PhoneAdapter;

/// Thread-safe Layer-2 adapter bridging GOAT 2 host subsystems to the standalone `agent-iphone`
/// sidecar over UDS JSON-RPC, with a hermetic in-process [`CommandEngine`] for mock and
/// injected [`PhoneDriver`] contracts.
pub struct Goat2PhoneAdapter {
    engine: Arc<CommandEngine>,
    privacy_curtain: Arc<PrivacyCurtainGate>,
    policy_guard: Arc<dyn PolicyGuard>,
    sidecar: Arc<SidecarTransport>,
    ios_handle: PhysicalIosSidecarHandle,
    /// Fail-closed taint shadow for multi-step paced swipes interrupted after `TouchBegin`.
    adapter_tainted: StdMutex<BTreeMap<String, Option<SnapshotId>>>,
    /// Latest observation summary cached on `observe()` for pre-TouchBegin secure-screen
    /// and endpoint AX hit-test screening.
    last_observed: StdMutex<BTreeMap<String, CachedObservationGuard>>,
    /// Sidecar device IDs observed/listed/claimed through this adapter so `emergency_stop_all`
    /// followed by a per-device `resume` can demote the global curtain onto still-stopped devices.
    known_sidecar_devices: StdMutex<BTreeSet<String>>,
    /// Sidecar device IDs currently stopped via `emergency_stop_device` or `emergency_stop_all`.
    sidecar_stopped_devices: StdMutex<BTreeSet<String>>,
    /// Open `wait_auth` handoffs for sidecar devices (in-process devices keep theirs in the engine).
    sidecar_wait_auth: StdMutex<BTreeMap<String, crate::guards::WaitAuthController>>,
    /// Cached probe of whether the attached sidecar advertises `capabilities.foregroundBinding`.
    sidecar_fg_binding_cap: StdMutex<Option<bool>>,
    /// When true, mutating sidecar calls fail closed unless the sidecar explicitly advertises
    /// `capabilities.foregroundBinding: true` (Wave 3 `AI-4` strict enforcement mode).
    require_device_foreground_binding: bool,
}

impl fmt::Debug for Goat2PhoneAdapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Goat2PhoneAdapter")
            .field("policy_profile", &self.engine.policy_profile())
            .field("sidecar", &self.sidecar)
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
    /// Builds a production [`Goat2PhoneAdapter`] backed by the lazy supervised `agent-iphone`
    /// sidecar transport (and local [`CommandEngine`] for any explicitly registered drivers).
    pub fn new(config: Goat2PhoneConfig) -> Self {
        let privacy_curtain = config
            .privacy_curtain
            .unwrap_or_else(|| Arc::new(PrivacyCurtainGate::new()));
        let policy_guard: Arc<dyn PolicyGuard> = config
            .policy_guard
            .unwrap_or_else(|| Arc::new(DenylistPolicyGuard::default_sensitive()));
        let mut engine = CommandEngine::new()
            .with_privacy_curtain(Arc::clone(&privacy_curtain))
            .with_pixel_guard(config.pixel_guard)
            .with_policy_guard(Arc::clone(&policy_guard));
        if let Some(secrets) = config.secret_provider {
            engine = engine.with_secret_provider(secrets);
        }
        let sidecar = Arc::new(SidecarTransport::new(config.sidecar));
        let ios_handle = PhysicalIosSidecarHandle::new(Arc::clone(&sidecar));
        Self {
            engine: Arc::new(engine),
            privacy_curtain,
            policy_guard,
            sidecar,
            ios_handle,
            adapter_tainted: StdMutex::new(BTreeMap::new()),
            last_observed: StdMutex::new(BTreeMap::new()),
            known_sidecar_devices: StdMutex::new(BTreeSet::new()),
            sidecar_stopped_devices: StdMutex::new(BTreeSet::new()),
            sidecar_wait_auth: StdMutex::new(BTreeMap::new()),
            sidecar_fg_binding_cap: StdMutex::new(None),
            require_device_foreground_binding: false,
        }
    }

    /// Requires the sidecar to explicitly advertise `capabilities.foregroundBinding: true` before
    /// any mutating sidecar action is dispatched; fails closed with `foreground_binding_unsupported`
    /// otherwise.
    pub fn with_require_device_foreground_binding(mut self, required: bool) -> Self {
        self.require_device_foreground_binding = required;
        self
    }

    /// Builds a host-rooted adapter configured with `<data_dir>/tools/agent-iphone/...`
    /// and SHA-256-verified sidecar auto-install enabled by default.
    pub fn for_host(data_dir: impl Into<PathBuf>) -> Self {
        Self::new(Goat2PhoneConfig {
            sidecar: SidecarConfig::for_data_dir(data_dir),
            ..Goat2PhoneConfig::default()
        })
    }

    /// Creates an adapter backed by a shared supervised `agent-iphone` daemon provider.
    pub fn for_daemon_provider(provider: Arc<dyn SidecarDaemonProvider>) -> Self {
        let privacy_curtain = provider.privacy_curtain();
        Self::new(Goat2PhoneConfig {
            sidecar: SidecarConfig::with_daemon_provider(provider),
            privacy_curtain,
            ..Goat2PhoneConfig::default()
        })
    }

    /// Creates an adapter attached directly to an existing `agent-iphone` UDS socket
    /// (never spawning a child process).
    pub fn with_sidecar_socket(socket_path: impl Into<PathBuf>) -> Self {
        Self::new(Goat2PhoneConfig {
            sidecar: SidecarConfig::attach_socket(socket_path),
            ..Goat2PhoneConfig::default()
        })
    }

    /// Creates a deterministic in-process adapter backed by the provided [`MockPhoneDriver`].
    pub fn with_mock(driver: Arc<MockPhoneDriver>) -> Self {
        let engine = CommandEngine::with_mock(driver);
        let privacy_curtain = engine.privacy_curtain();
        let policy_guard: Arc<dyn PolicyGuard> = Arc::new(DenylistPolicyGuard::default_sensitive());
        let sidecar = Arc::new(SidecarTransport::new(SidecarConfig::default()));
        let ios_handle = PhysicalIosSidecarHandle::new(Arc::clone(&sidecar));
        Self {
            engine: Arc::new(engine),
            privacy_curtain,
            policy_guard,
            sidecar,
            ios_handle,
            adapter_tainted: StdMutex::new(BTreeMap::new()),
            last_observed: StdMutex::new(BTreeMap::new()),
            known_sidecar_devices: StdMutex::new(BTreeSet::new()),
            sidecar_stopped_devices: StdMutex::new(BTreeSet::new()),
            sidecar_wait_auth: StdMutex::new(BTreeMap::new()),
            sidecar_fg_binding_cap: StdMutex::new(None),
            require_device_foreground_binding: false,
        }
    }

    /// Creates a deterministic in-process adapter with a default [`MockPhoneDriver`].
    pub fn with_mock_default() -> (Self, Arc<MockPhoneDriver>) {
        let driver = Arc::new(MockPhoneDriver::default());
        let adapter = Self::with_mock(Arc::clone(&driver));
        (adapter, driver)
    }

    /// Registers an explicit local device descriptor and [`PhoneDriver`] into the in-process
    /// runtime (primarily for deterministic contract/mock tests).
    pub async fn register_device_driver(
        &self,
        descriptor: DeviceDescriptor,
        driver: Arc<dyn PhoneDriver>,
    ) {
        self.engine.register_device_driver(descriptor, driver).await;
    }

    async fn use_sidecar_for(&self, device_id: &str) -> bool {
        self.sidecar.is_attached_socket() || !self.engine.has_local_device(device_id).await
    }

    /// Returns `true` when `device_id` is registered as an in-process local driver.
    pub async fn has_local_device(&self, device_id: &str) -> bool {
        self.engine.has_local_device(device_id).await
    }

    /// Returns `true` when the sidecar transport is attached to an existing socket or currently
    /// has a live lazily spawned child process (never triggers provisioning or spawning).
    pub async fn has_active_sidecar(&self) -> bool {
        self.sidecar.is_attached_socket() || self.sidecar.has_running_child().await
    }

    /// Gracefully shuts down any lazily spawned `agent-iphone` sidecar child process.
    pub async fn shutdown(&self) {
        self.sidecar.shutdown().await;
    }

    fn note_sidecar_device(&self, device_id: &str) {
        self.known_sidecar_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned());
    }

    /// Discovers connected devices via the `agent-iphone` sidecar (`refresh_devices`), merging
    /// any locally registered drivers.
    pub async fn discover_devices(&self) -> DeviceDiscoveryReport {
        let mut devices = self.engine.list_devices().await;
        let mut errors = Vec::new();
        match self.sidecar.refresh_devices().await {
            Ok(sidecar_devices) => {
                for dev in sidecar_devices {
                    self.note_sidecar_device(&dev.device_id);
                    if !devices.iter().any(|d| d.device_id == dev.device_id) {
                        devices.push(dev);
                    }
                }
            }
            Err(err) => {
                errors.push(PlatformDiscoveryError {
                    platform: Platform::PhysicalIos,
                    error: err.to_string(),
                });
            }
        }
        DeviceDiscoveryReport {
            devices,
            capabilities: self.capabilities(),
            errors,
        }
    }

    /// Lists currently registered local devices, or queries the sidecar when attached or no
    /// local in-process drivers are registered, propagating sidecar provisioning/transport errors.
    pub async fn try_list_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        let local = self.engine.list_devices().await;
        if !local.is_empty() && !self.sidecar.is_attached_socket() {
            return Ok(local);
        }
        let devices = self.sidecar.list_devices().await?;
        for dev in &devices {
            self.note_sidecar_device(&dev.device_id);
        }
        Ok(devices)
    }

    /// Lists currently registered local devices, or queries the sidecar when attached or no
    /// local in-process drivers are registered.
    pub async fn list_devices(&self) -> Vec<DeviceDescriptor> {
        let local = self.engine.list_devices().await;
        if !local.is_empty() && !self.sidecar.is_attached_socket() {
            return local;
        }
        match self.sidecar.list_devices().await {
            Ok(devices) => {
                for dev in &devices {
                    self.note_sidecar_device(&dev.device_id);
                }
                devices
            }
            Err(_) => local,
        }
    }

    /// Returns the default registered device ID when a single target is implied.
    pub async fn default_device_id(&self) -> Result<String, PhoneError> {
        if let Ok(id) = self.engine.default_device_id().await {
            return Ok(id);
        }
        let devices = self.sidecar.list_devices().await?;
        select_preferred_device_id(&devices)
            .ok_or_else(|| PhoneError::DeviceNotFound("no phone devices available".to_owned()))
    }

    /// Returns honest capability descriptors for the `agent-iphone` sidecar platforms.
    pub fn capabilities(&self) -> Vec<DeviceCapabilities> {
        default_sidecar_capabilities()
    }

    /// Builds a structured capability, device, lock, policy, and secret-alias summary.
    pub async fn describe_summary(&self, device_id: Option<&str>) -> Value {
        let use_sidecar = match device_id {
            Some(id) => self.use_sidecar_for(id).await,
            None => {
                self.sidecar.is_attached_socket() || self.engine.list_devices().await.is_empty()
            }
        };
        if use_sidecar && let Ok(mut val) = self.sidecar.describe(device_id).await {
            let cached = self
                .last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            apply_cached_observation_to_describe(&mut val, device_id, &cached);
            return val;
        }
        self.engine.describe_summary(device_id).await
    }

    /// Queries the sidecar `status` RPC endpoint.
    pub async fn sidecar_status(&self) -> Result<Value, PhoneError> {
        self.sidecar.status().await
    }

    /// Queries available displays for `device_id` via the sidecar (`list_displays`).
    pub async fn list_displays(&self, device_id: &str) -> Result<Value, PhoneError> {
        self.sidecar.list_displays(device_id).await
    }

    /// Selects an active display ID for `device_id` via the sidecar (`set_display_id`).
    pub async fn set_display_id(
        &self,
        device_id: &str,
        display_id: u32,
    ) -> Result<Value, PhoneError> {
        self.sidecar.set_display_id(device_id, display_id).await
    }

    /// Claims exclusive control on `device_id` when unheld (fails closed if another owner holds it).
    pub async fn claim_control(
        &self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let owner = owner.into();
        if self.use_sidecar_for(device_id).await {
            self.note_sidecar_device(device_id);
            return self.sidecar.claim_control(device_id, &owner).await;
        }
        self.engine.claim_control(device_id, owner).await
    }

    /// Grants exclusive control on `device_id` to `owner` (preempting any prior holder).
    pub async fn grant_control(
        &self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, PhoneError> {
        let owner = owner.into();
        if self.use_sidecar_for(device_id).await {
            return self.sidecar.grant_control(device_id, &owner).await;
        }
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
        if self.use_sidecar_for(device_id).await {
            return self
                .sidecar
                .release_control(device_id, owner, expected_epoch)
                .await;
        }
        self.engine
            .release_control(device_id, owner, expected_epoch)
            .await
    }

    /// Revokes control on `device_id`, returning it to read-only mode.
    pub async fn revoke_control(&self, device_id: &str) -> Result<u64, PhoneError> {
        if self.use_sidecar_for(device_id).await {
            return self.sidecar.revoke_control(device_id).await;
        }
        self.engine.revoke_control(device_id).await
    }

    /// Pauses `device_id` and bumps `control_epoch` to fence any in-flight writers.
    pub async fn pause(&self, device_id: &str) -> Result<u64, PhoneError> {
        if self.use_sidecar_for(device_id).await {
            return self.sidecar.pause(device_id).await;
        }
        self.engine.pause(device_id).await
    }

    /// Resumes a paused device (stays read-only until control is re-granted).
    pub async fn resume(&self, device_id: &str) -> Result<u64, PhoneError> {
        let use_sidecar = self.use_sidecar_for(device_id).await;
        let res = if use_sidecar {
            self.sidecar.resume(device_id).await
        } else {
            self.engine.resume(device_id).await
        };
        if res.is_ok() {
            self.clear_device_stopped_state(device_id).await;
        }
        res
    }

    async fn clear_device_stopped_state(&self, device_id: &str) {
        let mut remaining_sidecar: Vec<String> = {
            let mut stopped = self
                .sidecar_stopped_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            stopped.retain(|id| !id.eq_ignore_ascii_case(device_id));
            stopped.iter().cloned().collect()
        };
        self.privacy_curtain.set_device_curtain(device_id, false);
        if self.privacy_curtain.is_global_curtain() {
            if remaining_sidecar.is_empty()
                && self.has_active_sidecar().await
                && let Ok(listed) = self.sidecar.list_devices().await
            {
                // Update known_sidecar_devices BEFORE locking sidecar_stopped_devices so locks
                // are never nested in inverted order across concurrent single/global resumes.
                for dev in &listed {
                    self.note_sidecar_device(&dev.device_id);
                }
                let mut stopped = self
                    .sidecar_stopped_devices
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                for dev in listed {
                    if !dev.device_id.eq_ignore_ascii_case(device_id) {
                        stopped.insert(dev.device_id.clone());
                        remaining_sidecar.push(dev.device_id);
                    }
                }
            }
            // Demote global curtain onto any still-stopped sidecar or local devices so the
            // resumed device is immediately usable while unresumed devices stay curtained.
            for other_id in &remaining_sidecar {
                self.privacy_curtain.set_device_curtain(other_id, true);
            }
            for dev in self.engine.list_devices().await {
                if !dev.device_id.eq_ignore_ascii_case(device_id)
                    && self
                        .engine
                        .lock_state(&dev.device_id)
                        .await
                        .is_some_and(|l| l.paused)
                {
                    self.privacy_curtain
                        .set_device_curtain(&dev.device_id, true);
                }
            }
            self.privacy_curtain.set_global_curtain(false);
        }
        // Always demote CommandEngine's global emergency-stop flag onto remaining paused local
        // devices even if a shared curtain gate was already demoted earlier.
        self.engine.demote_global_emergency_stop().await;
    }

    /// Resumes `device_id` without triggering unsolicited sidecar spawning when no sidecar is active.
    pub async fn resume_device_best_effort(&self, device_id: &str) -> Result<bool, PhoneError> {
        if self.engine.has_local_device(device_id).await {
            self.resume(device_id).await?;
            return Ok(true);
        }
        if self.has_active_sidecar().await {
            match self.resume(device_id).await {
                Ok(_) => return Ok(true),
                Err(PhoneError::DeviceNotFound(_)) => {
                    self.clear_device_stopped_state(device_id).await;
                    return Ok(true);
                }
                Err(err) => return Err(err),
            }
        }
        self.clear_device_stopped_state(device_id).await;
        Ok(true)
    }

    /// Resumes all paused or emergency-stopped devices across local drivers and any active sidecar.
    pub async fn resume_all(&self) -> Result<usize, PhoneError> {
        // Keep the global privacy curtain raised until sidecar resume completes.
        let mut resumed = self.engine.resume_all_local().await;
        let mut sidecar_targets: BTreeSet<String> = self
            .known_sidecar_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();
        sidecar_targets.extend(
            self.sidecar_stopped_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .cloned(),
        );
        let mut first_err: Option<PhoneError> = None;
        let mut failed_ids: Vec<String> = Vec::new();
        let mut sidecar_global_failed = false;
        if self.has_active_sidecar().await {
            match self.sidecar.list_devices().await {
                Ok(listed) => {
                    for dev in listed {
                        self.note_sidecar_device(&dev.device_id);
                        sidecar_targets.insert(dev.device_id);
                    }
                }
                Err(err) => {
                    sidecar_global_failed = true;
                    first_err = Some(err);
                }
            }
            if let Err(err) = self.sidecar.resume_all().await {
                sidecar_global_failed = true;
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
            for id in &sidecar_targets {
                match self.sidecar.resume(id).await {
                    Ok(_) | Err(PhoneError::DeviceNotFound(_)) => {
                        self.privacy_curtain.set_device_curtain(id, false);
                        resumed += 1;
                    }
                    Err(err) => {
                        failed_ids.push(id.clone());
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                }
            }
        } else {
            for id in &sidecar_targets {
                self.privacy_curtain.set_device_curtain(id, false);
            }
            resumed += sidecar_targets.len();
        }
        {
            let mut stopped = self
                .sidecar_stopped_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            stopped.clear();
            for id in &failed_ids {
                stopped.insert(id.clone());
                self.privacy_curtain.set_device_curtain(id, true);
            }
        }
        if sidecar_global_failed {
            // Sidecar discovery or global resume failed before all sidecar devices were verified:
            // fail closed by keeping the global curtain raised and surfacing the transport error.
            return Err(first_err.unwrap_or_else(|| {
                PhoneError::Transport("sidecar resume_all failed before verifying devices".into())
            }));
        }
        self.privacy_curtain.set_global_curtain(false);
        if let Some(err) = first_err
            && !failed_ids.is_empty()
        {
            return Err(err);
        }
        Ok(resumed)
    }

    /// Returns `true` when global emergency stop / global privacy curtain is active.
    pub fn is_emergency_stopped(&self) -> bool {
        self.privacy_curtain.is_global_curtain()
    }

    /// Returns `true` when `device_id` is currently curtained or stopped by an emergency stop.
    pub fn is_device_stopped(&self, device_id: &str) -> bool {
        if self.privacy_curtain.is_global_curtain() || self.privacy_curtain.is_active(device_id) {
            return true;
        }
        self.sidecar_stopped_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|id| id.eq_ignore_ascii_case(device_id))
    }

    /// Returns the current [`ControlLockState`] for `device_id`.
    pub async fn lock_state(&self, device_id: &str) -> Option<ControlLockState> {
        if self.use_sidecar_for(device_id).await {
            return self.sidecar.lock_state(device_id).await.ok();
        }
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
        if !self.engine.has_local_device(device_id).await {
            return Ok(self.is_adapter_tainted(device_id));
        }
        let engine_tainted = self.engine.is_tainted(device_id).await?;
        Ok(engine_tainted || self.is_adapter_tainted(device_id))
    }

    /// Snapshot id of the latest observation of `device_id` this adapter holds.
    pub fn cached_snapshot_id(&self, device_id: &str) -> Option<SnapshotId> {
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .and_then(|o| o.snapshot_id.clone())
    }

    /// Rechecks a ref tap the sidecar refused with `target_covered` (issue #4777) on the cached
    /// observation, which must be the snapshot `expected` the tap was resolved against.
    /// [`CoverRecheck::Clear`] only when the refusal's `detail` names a same-window overlap, that
    /// snapshot is complete, the phone was unlocked with no secure screen, no privacy curtain or
    /// taint is active, and nothing over the target's center is a real occluder; every other case
    /// keeps the refusal.
    pub fn recheck_covered_ref_tap(
        &self,
        device_id: &str,
        ref_id: &str,
        expected: Option<&SnapshotId>,
        refusal_detail: &Value,
    ) -> CoverRecheck {
        if !crate::cover::is_same_layer_cover_refusal(refusal_detail) {
            return CoverRecheck::Unknown("not_a_same_layer_cover_refusal");
        }
        if self.is_adapter_tainted(device_id) {
            return CoverRecheck::Unknown("tainted_session");
        }
        if self.privacy_curtain.is_active(device_id) {
            return CoverRecheck::Unknown("privacy_curtain_active");
        }
        let cache = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
        let Some(observed) = cache.get(device_id) else {
            return CoverRecheck::Unknown("no_observation");
        };
        if expected.is_none() || observed.snapshot_id.as_ref() != expected {
            return CoverRecheck::Unknown("snapshot_mismatch");
        }
        if observed.locked == Some(true) || observed.secure_screen_detected {
            return CoverRecheck::Unknown("locked_or_secure_screen");
        }
        let Some(elements) = observed.cover_elements.clone() else {
            return CoverRecheck::Unknown("tree_incomplete");
        };
        drop(cache);
        crate::cover::recheck_ref_tap_cover(&elements, ref_id)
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
        if self.use_sidecar_for(device_id).await {
            if self.has_active_sidecar().await {
                self.sidecar
                    .clear_taint(device_id, observed_snapshot_id)
                    .await?;
            }
        } else if self.engine.has_local_device(device_id).await {
            self.engine
                .clear_taint(device_id, observed_snapshot_id)
                .await?;
        }
        self.adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(device_id);
        Ok(())
    }

    /// Scoped emergency stop for a single `device_id` (SIM-13): raises only that device's
    /// privacy curtain and pauses/releases HID on `device_id` without affecting other devices.
    pub async fn emergency_stop_device(&self, device_id: &str) -> EmergencyStopReport {
        self.privacy_curtain.set_device_curtain(device_id, true);
        if !self.use_sidecar_for(device_id).await {
            return self.engine.emergency_stop_device_report(device_id).await;
        }
        self.note_sidecar_device(device_id);
        self.sidecar_stopped_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned());
        if self.sidecar.is_attached_socket() || self.sidecar.has_running_child().await {
            match self.sidecar.emergency_stop_device(device_id).await {
                Ok(mut report) => {
                    report.privacy_curtain_active |= self.privacy_curtain.is_active(device_id);
                    return report;
                }
                Err(err) => {
                    return EmergencyStopReport {
                        stopped_devices: 0,
                        elapsed_ms: 0,
                        privacy_curtain_active: self.privacy_curtain.is_active(device_id),
                        errors: vec![crate::guards::EmergencyStopDeviceError {
                            device_id: device_id.to_owned(),
                            error: err.to_string(),
                        }],
                    };
                }
            }
        }
        self.engine.emergency_stop_device_report(device_id).await
    }

    /// Atomically emergency-stops every registered device: bumps epochs, activates the
    /// global Privacy Curtain, releases HID, and stops active streams concurrently.
    pub async fn emergency_stop_all(&self) -> EmergencyStopReport {
        {
            let known: Vec<String> = self
                .known_sidecar_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .cloned()
                .collect();
            let mut stopped = self
                .sidecar_stopped_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for id in known {
                self.privacy_curtain.set_device_curtain(&id, true);
                stopped.insert(id);
            }
        }
        self.privacy_curtain.set_global_curtain(true);
        let mut report = self.engine.emergency_stop_all_report().await;
        if (self.sidecar.is_attached_socket() || self.sidecar.has_running_child().await)
            && let Ok(sidecar_report) = self.sidecar.emergency_stop_all().await
        {
            report.stopped_devices += sidecar_report.stopped_devices;
            report.privacy_curtain_active |= sidecar_report.privacy_curtain_active;
            report.errors.extend(sidecar_report.errors);
        }
        report
    }

    /// Stops active media streams on a single device (or all devices when `None`).
    pub async fn stop_streams(&self, device_id: Option<&str>) -> Result<usize, PhoneError> {
        let mut stopped = match self.engine.stop_streams(device_id).await {
            Ok(n) => n,
            Err(PhoneError::DeviceNotFound(_))
                if device_id.is_some() && self.has_active_sidecar().await =>
            {
                0
            }
            Err(err) => return Err(err),
        };
        if self.has_active_sidecar().await {
            let targets: Vec<String> = match device_id {
                Some(id) => vec![id.to_owned()],
                None => self
                    .known_sidecar_devices
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .cloned()
                    .collect(),
            };
            for id in targets {
                if self.sidecar.stop_video(&id).await.unwrap_or(false) {
                    stopped += 1;
                }
            }
        }
        Ok(stopped)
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
        if self.use_sidecar_for(device_id).await {
            return Ok(self.sidecar_wait_auth_challenge(device_id));
        }
        self.engine.pending_wait_auth(device_id).await
    }

    /// Verifies and consumes a one-time host `resume_token` bound to `intent_digest`.
    pub async fn resume_wait_auth(
        &self,
        device_id: &str,
        resume_token: &str,
        intent_digest: &str,
    ) -> CommandReceipt {
        if let Some(receipt) = self.resume_sidecar_wait_auth(device_id, resume_token, intent_digest)
        {
            return receipt;
        }
        self.engine
            .resume_wait_auth(device_id, resume_token, intent_digest)
            .await
    }

    /// Captures a fresh observation with secure-screen scrubbing and Privacy Curtain enforcement.
    ///
    /// The values of `isSecure` elements are cleared on every path (sidecar and in-process), so
    /// a typed password never reaches a caller through `detail.elements`.
    pub async fn observe(&self, target: impl Into<CommandTarget>) -> CommandReceipt {
        self.observe_with_image(target, false).await
    }

    /// Captures a fresh observation, optionally asking the sidecar for an inline PNG screenshot
    /// (`includeImage: true`) subject to caller-side fail-closed privacy checks.
    pub async fn observe_with_image(
        &self,
        target: impl Into<CommandTarget>,
        include_image: bool,
    ) -> CommandReceipt {
        let target = target.into();
        let device_id = target.device_id.clone();
        let mut receipt = if self.use_sidecar_for(&device_id).await {
            self.note_sidecar_device(&device_id);
            match self
                .sidecar
                .observe_with_image(&target, include_image)
                .await
            {
                Ok(r) => r,
                Err(err) => sidecar_error_receipt("phone.observe", &err, false),
            }
        } else {
            self.engine.execute_one(target, PhoneCommand::Observe).await
        };
        crate::protocol::redact_secure_element_values(&mut receipt.detail);
        if receipt.verdict == CommandVerdict::Confirmed {
            let guard = parse_cached_observation(&receipt);
            let fg_bundle = guard.foreground_bundle.clone();
            self.last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(device_id.clone(), guard);
            if let PolicyDecision::Deny { code, reason } =
                self.policy_guard.evaluate(&PolicyContext {
                    device_id: device_id.clone(),
                    platform: Platform::PhysicalIos,
                    foreground_bundle: fg_bundle,
                    allow_control: false,
                    method: "phone.observe".to_owned(),
                    is_mutating: false,
                    secret_handle: None,
                })
            {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some(code),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.observe",
                        "reason": reason,
                        "privacyCurtainActive": true,
                        "elements": [],
                    }),
                };
            }
        }
        receipt
    }

    /// Executes a single [`PhoneCommand`] with full epoch, taint, policy, and secret guards.
    pub async fn act(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
    ) -> CommandReceipt {
        self.act_with(target.into(), command, None).await
    }

    /// [Self::act] for `FillSecret` with a host-held secret: `provider` resolves the handle only
    /// after every engine fence passed. A device served by the sidecar is refused before anything
    /// resolves (`secret_fill_unsupported`): its wire carries a handle it cannot resolve, never a
    /// host-resolved value.
    pub async fn act_with_secret_provider(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
        provider: Arc<dyn SecretProvider>,
    ) -> CommandReceipt {
        self.act_with(target.into(), command, Some(provider)).await
    }

    /// Returns the last observed foreground bundle ID for `device_id`, if any.
    pub fn last_foreground_bundle(&self, device_id: &str) -> Option<String> {
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .and_then(|o| o.foreground_bundle.clone())
    }

    async fn sidecar_supports_foreground_binding(&self) -> bool {
        if let Some(cached) = *self
            .sidecar_fg_binding_cap
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            return cached;
        }
        let supported = self
            .sidecar
            .supports_foreground_binding()
            .await
            .unwrap_or(false);
        *self
            .sidecar_fg_binding_cap
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(supported);
        supported
    }

    /// Refreshes live foreground bundle state from the sidecar and evaluates Tier-A `policy_guard`
    /// fail-closed before dispatching any mutating sidecar command (`P1-3`).
    async fn verify_sidecar_mutation_foreground(
        &self,
        target: &CommandTarget,
        method: &str,
        open_app_bundle: Option<&str>,
    ) -> Result<Option<String>, CommandReceipt> {
        let device_id = &target.device_id;
        let refused = |code: &str, reason: &str| CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: ActionEffect::NotSent,
            snapshot_id: None,
            error_code: Some(code.to_owned()),
            nothing_sent: true,
            detail: json!({ "method": method, "reason": reason }),
        };
        if self.require_device_foreground_binding
            && open_app_bundle.is_none()
            && !self.sidecar_supports_foreground_binding().await
        {
            return Err(refused(
                "foreground_binding_unsupported",
                "sidecar does not advertise atomic on-device foregroundBinding capability",
            ));
        }
        if let Some(bundle) = open_app_bundle {
            if let PolicyDecision::Deny { code, reason } =
                self.policy_guard.evaluate(&PolicyContext {
                    device_id: device_id.clone(),
                    platform: Platform::PhysicalIos,
                    foreground_bundle: Some(bundle.to_owned()),
                    allow_control: true,
                    method: method.to_owned(),
                    is_mutating: true,
                    secret_handle: None,
                })
            {
                return Err(refused(&code, &reason));
            }
            return Ok(Some(bundle.to_owned()));
        }

        let prev_fg = self.last_foreground_bundle(device_id);
        let fresh_obs = match self.sidecar.observe(target).await {
            Ok(r) if r.verdict == CommandVerdict::Confirmed => r,
            Ok(r) => {
                let code = r.error_code.as_deref().unwrap_or("foreground_app_unknown");
                return Err(refused(
                    code,
                    "could not verify live foreground app before mutating",
                ));
            }
            Err(_) => {
                return Err(refused(
                    "foreground_app_unknown",
                    "could not verify live foreground app before mutating",
                ));
            }
        };
        let fresh_guard = parse_cached_observation(&fresh_obs);
        let fresh_fg = fresh_guard.foreground_bundle.clone();
        let fresh_locked = fresh_guard.locked;
        let fresh_secure = fresh_guard.secure_screen_detected;
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.clone(), fresh_guard);

        if fresh_locked == Some(true) {
            return Err(refused(
                "device_locked",
                "device locked before mutating action",
            ));
        }
        if fresh_secure {
            return Err(refused(
                "secure_screen_detected",
                "secure screen detected before mutating action",
            ));
        }
        if let PolicyDecision::Deny { code, reason } = self.policy_guard.evaluate(&PolicyContext {
            device_id: device_id.clone(),
            platform: Platform::PhysicalIos,
            foreground_bundle: fresh_fg.clone(),
            allow_control: true,
            method: method.to_owned(),
            is_mutating: true,
            secret_handle: None,
        }) {
            return Err(refused(&code, &reason));
        }
        if let (Some(prev), Some(curr)) = (prev_fg.as_deref(), fresh_fg.as_deref())
            && !prev.eq_ignore_ascii_case(curr)
        {
            return Err(refused(
                "foreground_changed",
                "foreground app changed since last observation; re-observe before acting",
            ));
        }
        Ok(fresh_fg)
    }

    async fn act_with(
        &self,
        target: CommandTarget,
        command: PhoneCommand,
        secret_override: Option<Arc<dyn SecretProvider>>,
    ) -> CommandReceipt {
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
        if let PhoneCommand::WaitFor { text, timeout_ms }
        | PhoneCommand::WaitGone { text, timeout_ms } = &command
        {
            // Waits only observe; they run here for sidecar and in-process devices alike so both get
            // the same polling, curtain and completeness rules (crate::wait).
            let mode = if matches!(command, PhoneCommand::WaitFor { .. }) {
                crate::wait::WaitMode::Appear
            } else {
                crate::wait::WaitMode::Gone
            };
            let curtain = Arc::clone(&self.privacy_curtain);
            return crate::wait::wait_for_text(
                command.method_name(),
                text,
                mode,
                *timeout_ms,
                || self.observe(target.clone()),
                || curtain.snapshot(&device_id),
            )
            .await;
        }
        let is_observe = matches!(command, PhoneCommand::Observe);
        let is_mutating = command.is_mutating();
        // Releasing the HID session is not an input (it stays allowed on a tainted session), but
        // once it is dispatched its outcome is as uncertain as any input: classify transport
        // failures and unknown effects honestly and taint, instead of reporting nothing sent.
        let releases_hid = matches!(command, PhoneCommand::ReleaseHid);
        let effect_bearing = is_mutating || releases_hid;
        let method = command.method_name();
        let mut command = command;
        let mut receipt = if self.use_sidecar_for(&device_id).await {
            if is_mutating && let Some(refusal) = self.sidecar_wait_auth_refusal(&device_id, method)
            {
                return refusal;
            }
            if is_mutating && self.privacy_curtain.is_active(&device_id) {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("privacy_curtain_active".to_owned()),
                    nothing_sent: true,
                    detail: json!({ "method": method }),
                };
            }
            if is_mutating && target.control_epoch.is_none() {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("control_locked".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": method,
                        "reason": "explicit controlEpoch is required for mutating sidecar actions",
                    }),
                };
            }
            let cached_snapshot = self
                .last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&device_id)
                .and_then(|o| o.snapshot_id.clone());
            // Two-phase 0600 UDS secret fill (`prepare_fill_secret` -> resolve -> `commit_fill_secret`):
            // never resolves secret bytes unless phase 1 succeeds on the sidecar.
            if let Some(provider) = secret_override {
                let PhoneCommand::FillSecret {
                    handle,
                    mode,
                    snapshot_id,
                    ref_id,
                } = command
                else {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("invalid_argument".to_owned()),
                        nothing_sent: true,
                        detail: json!({ "method": method }),
                    };
                };
                let Some(obs_snap) = snapshot_id.or(cached_snapshot) else {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("no_active_snapshot".to_owned()),
                        nothing_sent: true,
                        detail: json!({ "method": method }),
                    };
                };
                let verified_fg = match self
                    .verify_sidecar_mutation_foreground(&target, method, None)
                    .await
                {
                    Ok(fg) => fg,
                    Err(refusal) => return refusal,
                };
                let prepared = match self
                    .sidecar
                    .prepare_fill_secret(
                        &target,
                        obs_snap.as_str(),
                        ref_id.as_deref(),
                        verified_fg.as_deref(),
                        mode,
                    )
                    .await
                {
                    Ok(p) if p.prepared && !p.prepare_token.trim().is_empty() => p,
                    Ok(_) => {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("secret_fill_refused".to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method }),
                        };
                    }
                    Err(PhoneError::Unimplemented(_)) => {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("secret_fill_unsupported".to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method }),
                        };
                    }
                    Err(err) => {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some(swipe_error_code(&err).to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method }),
                        };
                    }
                };
                let scope = SecretAccessScope {
                    device_id: device_id.clone(),
                    platform: Platform::PhysicalIos,
                    foreground_bundle: verified_fg.clone(),
                    operation: "fill_secret".to_owned(),
                    target_field: ref_id.clone(),
                };
                let secret = match provider.resolve(&handle, &scope).await {
                    Ok(s) => s,
                    Err(_) => {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("credential_unavailable".to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method }),
                        };
                    }
                };
                let commit_res = self
                    .sidecar
                    .commit_fill_secret(
                        &target,
                        &prepared.prepare_token,
                        secret.expose_for_driver(),
                        mode,
                    )
                    .await;
                let receipt = match commit_res {
                    Ok(mut r) => {
                        crate::sidecar::scrub_receipt_secret(&mut r, secret.expose_for_driver());
                        if r.effect.is_tainting() {
                            self.mark_adapter_tainted(&device_id);
                        }
                        r
                    }
                    Err(err) => {
                        self.mark_adapter_tainted(&device_id);
                        CommandReceipt {
                            verdict: CommandVerdict::Unverifiable,
                            effect: ActionEffect::Unknown,
                            snapshot_id: None,
                            error_code: Some(swipe_error_code(&err).to_owned()),
                            nothing_sent: false,
                            detail: json!({ "method": method }),
                        }
                    }
                };
                drop(secret);
                return receipt;
            }
            // Validate ref targets and snapshot binding BEFORE probing live foreground so an
            // unobserved Tap/Fill fails closed with `no_active_snapshot` and never fabricates a
            // cached snapshot from the foreground guard probe.
            match &mut command {
                PhoneCommand::Tap {
                    ref_id,
                    snapshot_id,
                }
                | PhoneCommand::Fill {
                    ref_id,
                    snapshot_id,
                    ..
                } => {
                    let valid_ref = ref_id
                        .strip_prefix("@e")
                        .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
                    if !valid_ref {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("invalid_argument".to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method, "reason": "expected @e<digits> ref" }),
                        };
                    }
                    if snapshot_id.is_none() {
                        if let Some(snap) = cached_snapshot.clone() {
                            *snapshot_id = Some(snap);
                        } else {
                            return CommandReceipt {
                                verdict: CommandVerdict::Refused,
                                effect: ActionEffect::NotSent,
                                snapshot_id: None,
                                error_code: Some("no_active_snapshot".to_owned()),
                                nothing_sent: true,
                                detail: json!({
                                    "method": method,
                                    "reason": "observe must succeed before targeting an @eN ref",
                                }),
                            };
                        }
                    }
                }
                _ => {}
            }
            // Tier-A fresh foreground verification on mutating sidecar calls (`P1-3`):
            // probes live foreground (or validates OpenApp target bundle) before dispatching,
            // failing closed on denied apps, unknown foreground, or foreground switch.
            let expected_fg = if is_mutating {
                let open_bundle = match &command {
                    PhoneCommand::OpenApp { bundle_id } => Some(bundle_id.as_str()),
                    _ => None,
                };
                match self
                    .verify_sidecar_mutation_foreground(&target, method, open_bundle)
                    .await
                {
                    Ok(fg) => fg,
                    Err(refusal) => return refusal,
                }
            } else {
                None
            };
            let act_fg = if matches!(command, PhoneCommand::OpenApp { .. }) {
                None
            } else {
                expected_fg.as_deref()
            };
            match self
                .sidecar
                .act_with_foreground(&target, &command, act_fg)
                .await
            {
                Ok(r) => {
                    if effect_bearing && r.effect.is_tainting() {
                        self.mark_adapter_tainted(&device_id);
                    }
                    r
                }
                Err(err) => {
                    if effect_bearing && matches!(err, PhoneError::Transport(_)) {
                        self.mark_adapter_tainted(&device_id);
                    }
                    sidecar_error_receipt(method, &err, effect_bearing)
                }
            }
        } else {
            let receipt = self
                .engine
                .execute_one_with_secret_provider(target, command, secret_override)
                .await;
            if releases_hid && receipt.effect.is_tainting() {
                self.mark_adapter_tainted(&device_id);
            }
            receipt
        };
        crate::protocol::redact_secure_element_values(&mut receipt.detail);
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
        let has_mutating = request.steps.iter().any(PhoneCommand::is_mutating);
        // A HID release is allowed on a tainted session (it is not input), but its lost or unknown
        // outcome is as uncertain as input's: it counts for taint and error classification.
        let has_effect = has_mutating
            || request
                .steps
                .iter()
                .any(|step| matches!(step, PhoneCommand::ReleaseHid));
        if has_mutating && self.is_adapter_tainted(&target.device_id) {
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
        if self.use_sidecar_for(&target.device_id).await {
            if has_mutating
                && let Some(refusal) =
                    self.sidecar_wait_auth_refusal(&target.device_id, "phone.batch")
            {
                return BatchActionReceipt {
                    completed_steps: 0,
                    total_steps: request.steps.len(),
                    halted: true,
                    final_verdict: CommandVerdict::Refused,
                    receipts: vec![refusal],
                };
            }
            if has_mutating && self.privacy_curtain.is_active(&target.device_id) {
                return BatchActionReceipt {
                    completed_steps: 0,
                    total_steps: request.steps.len(),
                    halted: true,
                    final_verdict: CommandVerdict::Refused,
                    receipts: vec![CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("privacy_curtain_active".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.batch",
                            "reason": "privacy curtain is active; batch refused before sending",
                        }),
                    }],
                };
            }
            if has_mutating && target.control_epoch.is_none() {
                return BatchActionReceipt {
                    completed_steps: 0,
                    total_steps: request.steps.len(),
                    halted: true,
                    final_verdict: CommandVerdict::Refused,
                    receipts: vec![CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("control_locked".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.batch",
                            "reason": "explicit controlEpoch is required for mutating sidecar batch",
                        }),
                    }],
                };
            }
            if request.steps.iter().any(is_wait_step) {
                // sidecar.batch would hand the waits to the daemon unguarded; run the steps here in
                // order instead, each through act (which polls waits), with the engine's batch rules.
                let mut batch =
                    crate::batch::run_batch_steps(request.steps, request.stop_on_failure, |step| {
                        self.act(target.clone(), step)
                    })
                    .await;
                redact_batch_receipts(&mut batch);
                return batch;
            }
            let batch_expected_fg = if has_mutating {
                for step in &request.steps {
                    if let PhoneCommand::OpenApp { bundle_id } = step
                        && let Err(refusal) = self
                            .verify_sidecar_mutation_foreground(
                                &target,
                                "phone.open_app",
                                Some(bundle_id.as_str()),
                            )
                            .await
                    {
                        return BatchActionReceipt {
                            completed_steps: 0,
                            total_steps: request.steps.len(),
                            halted: true,
                            final_verdict: CommandVerdict::Refused,
                            receipts: vec![refusal],
                        };
                    }
                }
                let has_non_open_mutation = request
                    .steps
                    .iter()
                    .any(|s| s.is_mutating() && !matches!(s, PhoneCommand::OpenApp { .. }));
                if has_non_open_mutation {
                    match self
                        .verify_sidecar_mutation_foreground(&target, "phone.batch", None)
                        .await
                    {
                        Ok(fg) => fg,
                        Err(refusal) => {
                            return BatchActionReceipt {
                                completed_steps: 0,
                                total_steps: request.steps.len(),
                                halted: true,
                                final_verdict: CommandVerdict::Refused,
                                receipts: vec![refusal],
                            };
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };
            let mut batch = match self
                .sidecar
                .batch_with_foreground(&target, &request, batch_expected_fg.as_deref())
                .await
            {
                Ok(r) => {
                    if has_effect && r.receipts.iter().any(|s| s.effect.is_tainting()) {
                        self.mark_adapter_tainted(&target.device_id);
                    }
                    r
                }
                Err(err) => {
                    if has_effect && matches!(err, PhoneError::Transport(_)) {
                        self.mark_adapter_tainted(&target.device_id);
                    }
                    let receipt = sidecar_error_receipt("phone.batch", &err, has_effect);
                    let final_verdict = receipt.verdict;
                    BatchActionReceipt {
                        completed_steps: 0,
                        total_steps: request.steps.len(),
                        halted: true,
                        final_verdict,
                        receipts: vec![receipt],
                    }
                }
            };
            redact_batch_receipts(&mut batch);
            return batch;
        }
        let mut batch = self.engine.execute_batch(target, request).await;
        redact_batch_receipts(&mut batch);
        batch
    }

    /// Executes a swipe with explicit 60Hz `sleep_until` kinematics (`SwipeMotion::Flick`
    /// or `SwipeMotion::Place`) and [`DigitizerEdge`] origin hints.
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
        if let Some(refusal) = self.sidecar_wait_auth_refusal(&target.device_id, "phone.swipe") {
            return refusal;
        }

        if request.edge != DigitizerEdge::None || request.motion != SwipeMotion::Flick {
            let Some(lock) = self.lock_state(&target.device_id).await else {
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
                None => {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("control_locked".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.swipe",
                            "reason": "explicit controlEpoch is required for paced/edge swipe",
                        }),
                    };
                }
            };

            let verified_fg = if self.use_sidecar_for(&target.device_id).await {
                match self
                    .verify_sidecar_mutation_foreground(&target, "phone.swipe", None)
                    .await
                {
                    Ok(fg) => fg,
                    Err(refusal) => return refusal,
                }
            } else {
                None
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
                .send_live_input_bound(
                    &target.device_id,
                    active_epoch,
                    LiveInputEvent::TouchBegin {
                        contact_id: 1,
                        x: request.start_x,
                        y: request.start_y,
                        edge: request.edge,
                    },
                    verified_fg.as_deref(),
                    true,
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
                        .act(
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
                    .send_live_input_bound(
                        &target.device_id,
                        active_epoch,
                        event,
                        verified_fg.as_deref(),
                        false,
                    )
                    .await
                {
                    Ok(ActionEffect::Done) => {}
                    other => {
                        let _ = self
                            .send_live_input_bound(
                                &target.device_id,
                                active_epoch,
                                LiveInputEvent::TouchCancel { contact_id: 1 },
                                verified_fg.as_deref(),
                                true,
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

        self.act(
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

    /// Dispatches a low-latency 60Hz interactive live input event enforcing `control_epoch`,
    /// [`PrivacyCurtainGate`], [`PolicyGuard`], taint, and Tier-A foreground binding.
    pub async fn send_live_input(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
    ) -> Result<ActionEffect, PhoneError> {
        self.send_live_input_bound(device_id, control_epoch, event, None, false)
            .await
    }

    async fn send_live_input_bound(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
        preverified_fg: Option<&str>,
        skip_probe_if_preverified: bool,
    ) -> Result<ActionEffect, PhoneError> {
        if self.is_adapter_tainted(device_id) {
            return Err(PhoneError::TaintedSession {
                call_id: 0,
                reason: "session is tainted; observe and clear_taint before live input".to_owned(),
            });
        }
        if self.use_sidecar_for(device_id).await {
            let lifts_touch = matches!(
                event,
                LiveInputEvent::TouchEnd { .. } | LiveInputEvent::TouchCancel { .. }
            );
            if !lifts_touch && self.sidecar_wait_auth_challenge(device_id).is_some() {
                return Err(PhoneError::ControlLocked(
                    "human authentication handoff is pending".to_owned(),
                ));
            }
            if self.privacy_curtain.is_active(device_id) {
                return Err(PhoneError::ControlLocked(
                    "privacy curtain active; live input blocked".to_owned(),
                ));
            }
            let expected_fg = if lifts_touch {
                preverified_fg
                    .map(str::to_owned)
                    .or_else(|| self.last_foreground_bundle(device_id))
            } else if skip_probe_if_preverified && let Some(fg) = preverified_fg {
                Some(fg.to_owned())
            } else if matches!(event, LiveInputEvent::TouchMove { .. })
                && let Some(fg) = preverified_fg
                && self.sidecar_supports_foreground_binding().await
            {
                // Sidecar enforces `expectedForegroundBundle` atomically on-device per TouchMove.
                Some(fg.to_owned())
            } else {
                let target = CommandTarget::with_epoch(device_id, control_epoch);
                let fresh = self
                    .verify_sidecar_mutation_foreground(&target, "phone.live_input", None)
                    .await
                    .map_err(|refusal| {
                        let code = refusal.error_code.as_deref().unwrap_or("policy_denied");
                        let reason = refusal
                            .detail
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("live input refused by Tier-A foreground guard");
                        PhoneError::PolicyDenied {
                            code: code.to_owned(),
                            reason: reason.to_owned(),
                        }
                    })?;
                if let (Some(expected), Some(actual)) = (preverified_fg, fresh.as_deref())
                    && !expected.eq_ignore_ascii_case(actual)
                {
                    return Err(PhoneError::PolicyDenied {
                        code: "foreground_changed".to_owned(),
                        reason: "foreground app changed during gesture".to_owned(),
                    });
                }
                fresh
            };
            return self
                .sidecar
                .live_input_with_foreground(
                    device_id,
                    control_epoch,
                    &event,
                    expected_fg.as_deref(),
                )
                .await;
        }
        self.engine
            .dispatch_live_input(device_id, control_epoch, event)
            .await
    }

    /// Returns a handle to the shared [`PrivacyCurtainGate`].
    pub fn privacy_curtain(&self) -> Arc<PrivacyCurtainGate> {
        Arc::clone(&self.privacy_curtain)
    }

    /// Returns a reference to the sidecar-backed physical iOS compatibility handle.
    pub fn physical_ios_driver(&self) -> &PhysicalIosSidecarHandle {
        &self.ios_handle
    }

    /// Returns a reference to the underlying [`SidecarTransport`].
    pub fn sidecar_transport(&self) -> &Arc<SidecarTransport> {
        &self.sidecar
    }

    /// Returns a reference to the wrapped local [`CommandEngine`].
    pub fn command_engine(&self) -> &Arc<CommandEngine> {
        &self.engine
    }
}

/// Wait steps a batch must run through [`Goat2PhoneAdapter::act`] rather than in one sidecar call.
fn is_wait_step(step: &PhoneCommand) -> bool {
    matches!(
        step,
        PhoneCommand::WaitFor { .. } | PhoneCommand::WaitGone { .. }
    )
}

#[path = "adapter_wait_auth.rs"]
mod wait_auth;
