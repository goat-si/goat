use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use serde_json::{Value, json};

pub use crate::adapter::idempotency::{command_payload_fingerprint, idempotency_key};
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
    PhysicalIosSidecarHandle, SidecarCapabilities, SidecarConfig, SidecarDaemonProvider,
    SidecarInstanceKey, SidecarTransport, UdsPeerIdentity,
};
use crate::swipe::{
    CachedObservationGuard, apply_cached_observation_to_describe, build_paced_swipe_events,
    parse_cached_observation, segment_intersects_box, swipe_error_code,
};

type SnapshotGenMap = BTreeMap<String, Vec<(SnapshotId, u64)>>;

/// Pending contact-release confirmation tracked when an in-flight `live_input` gesture is
/// cancelled or ends with an ambiguous `TouchBegin` outcome.
#[derive(Debug, Clone)]
pub(crate) struct PendingContactRelease {
    /// `None` while the cleanup `TouchCancel` is in flight;
    /// `Some(Ok(released_at_gen))` once `TouchCancel` returned `ActionEffect::Done`;
    /// `Some(Err(()))` if `TouchCancel` failed, returned non-Done, or could not spawn.
    pub status: tokio::sync::watch::Receiver<Option<Result<u64, ()>>>,
    pub control_epoch: u64,
    pub contact_id: u8,
    pub expected_fg: Option<String>,
    pub expected_peer: Option<UdsPeerIdentity>,
    pub use_sidecar: bool,
}

/// Verified foreground bundle and bound peer socket identity returned by
/// `verify_sidecar_mutation_foreground` so dispatch verifies the connected daemon before writing.
#[derive(Debug, Clone)]
pub(super) struct VerifiedSidecarForeground {
    pub bundle: Option<String>,
    pub expected_peer: Option<UdsPeerIdentity>,
}

/// Fail-closed taint record stamped at the exact moment a session becomes tainted.
#[derive(Debug, Clone)]
pub(super) struct AdapterTaint {
    /// Unique monotonic identifier for this taint instance (used for compare-and-update
    /// so concurrent taints/recoveries never erase a newer taint or pending contact release).
    pub taint_id: u64,
    /// Monotonic observation generation active at taint time (observations with `gen <= tainted_at_gen`
    /// cannot clear this taint).
    pub tainted_at_gen: u64,
    /// Snapshot ID active at taint time (when any).
    pub snapshot_id: Option<SnapshotId>,
    /// All outstanding unconfirmed / in-flight contact releases that must complete before recovery
    /// admits new input (never dropped when a newer taint is recorded).
    pub pending_releases: Vec<PendingContactRelease>,
}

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
    adapter_tainted: Arc<StdMutex<BTreeMap<String, AdapterTaint>>>,
    /// Monotonic identifier generator for [`AdapterTaint`] compare-and-update ordering.
    taint_seq: Arc<AtomicU64>,
    /// Monotonic sequence stamped at observation capture start and taint/release completion so
    /// observations started before taint or contact release can never clear taint.
    obs_seq: Arc<AtomicU64>,
    /// Bounded history of interactive observation generations per `(device_id, snapshot_id)`.
    observed_snapshot_gens: Arc<StdMutex<SnapshotGenMap>>,
    /// Latest observation summary cached on `observe()` for pre-TouchBegin secure-screen
    /// and endpoint AX hit-test screening.
    last_observed: Arc<StdMutex<BTreeMap<String, CachedObservationGuard>>>,
    /// Known device platforms learned from device listings, registration, and observations.
    known_device_platforms: StdMutex<BTreeMap<String, Platform>>,
    /// Sidecar device IDs observed/listed/claimed through this adapter so `emergency_stop_all`
    /// followed by a per-device `resume` can demote the global curtain onto still-stopped devices.
    known_sidecar_devices: StdMutex<BTreeSet<String>>,
    /// Sidecar device IDs currently stopped via `emergency_stop_device` or `emergency_stop_all`.
    sidecar_stopped_devices: StdMutex<BTreeSet<String>>,
    /// Open `wait_auth` handoffs for sidecar devices (in-process devices keep theirs in the engine).
    sidecar_wait_auth: StdMutex<BTreeMap<String, crate::guards::WaitAuthController>>,
    /// Cached probe of capabilities bound to the live sidecar daemon instance identity.
    sidecar_caps: StdMutex<Option<(SidecarInstanceKey, SidecarCapabilities)>>,
    /// Per-device serialization lock for mutating input admission and taint/release recovery.
    device_recovery_locks: StdMutex<BTreeMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// When true, mutating sidecar calls fail closed unless the sidecar explicitly advertises
    /// `capabilities.foregroundBinding: true`.
    require_device_foreground_binding: bool,
    /// Bounded idempotency ledger enforcing payload fingerprint conflict detection and
    /// `ActionEffect::NotSent` non-consumption.
    idempotency: StdMutex<idempotency::IdempotencyLedger>,
    /// Sensitive-app denylist used by secondary multi-window, Recents, and notification-shade guards.
    sensitive_denylist: DenylistPolicyGuard,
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
            adapter_tainted: Arc::new(StdMutex::new(BTreeMap::new())),
            taint_seq: Arc::new(AtomicU64::new(0)),
            obs_seq: Arc::new(AtomicU64::new(0)),
            observed_snapshot_gens: Arc::new(StdMutex::new(BTreeMap::new())),
            last_observed: Arc::new(StdMutex::new(BTreeMap::new())),
            known_device_platforms: StdMutex::new(BTreeMap::new()),
            known_sidecar_devices: StdMutex::new(BTreeSet::new()),
            sidecar_stopped_devices: StdMutex::new(BTreeSet::new()),
            sidecar_wait_auth: StdMutex::new(BTreeMap::new()),
            sidecar_caps: StdMutex::new(None),
            device_recovery_locks: StdMutex::new(BTreeMap::new()),
            require_device_foreground_binding: false,
            idempotency: StdMutex::new(idempotency::IdempotencyLedger::new()),
            sensitive_denylist: DenylistPolicyGuard::default_sensitive(),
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
            adapter_tainted: Arc::new(StdMutex::new(BTreeMap::new())),
            taint_seq: Arc::new(AtomicU64::new(0)),
            obs_seq: Arc::new(AtomicU64::new(0)),
            observed_snapshot_gens: Arc::new(StdMutex::new(BTreeMap::new())),
            last_observed: Arc::new(StdMutex::new(BTreeMap::new())),
            known_device_platforms: StdMutex::new(BTreeMap::new()),
            known_sidecar_devices: StdMutex::new(BTreeSet::new()),
            sidecar_stopped_devices: StdMutex::new(BTreeSet::new()),
            sidecar_wait_auth: StdMutex::new(BTreeMap::new()),
            sidecar_caps: StdMutex::new(None),
            device_recovery_locks: StdMutex::new(BTreeMap::new()),
            require_device_foreground_binding: false,
            idempotency: StdMutex::new(idempotency::IdempotencyLedger::new()),
            sensitive_denylist: DenylistPolicyGuard::default_sensitive(),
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
        self.note_device_platform(&descriptor.device_id, descriptor.platform);
        self.engine.register_device_driver(descriptor, driver).await;
    }

    async fn use_sidecar_for(&self, device_id: &str) -> bool {
        self.sidecar.is_attached_socket() || !self.engine.has_local_device(device_id).await
    }

    /// Per-device evidence only. Missing metadata does not rule out video.
    pub async fn supports_hevc_stream(&self, device_id: &str) -> Option<bool> {
        if !self.sidecar.is_attached_socket()
            && let Some(supported) = self.engine.supports_hevc_stream(device_id).await
        {
            return Some(supported);
        }
        self.sidecar.cached_hevc_support(device_id)
    }

    /// Cached Developer Mode status reported by the sidecar during discovery (`None` when unknown).
    pub fn cached_developer_mode(&self, device_id: &str) -> Option<bool> {
        self.sidecar.cached_developer_mode(device_id)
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

    pub(super) fn note_device_platform(&self, device_id: &str, platform: Platform) {
        self.known_device_platforms
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned(), platform);
    }

    /// Returns the cached [`Platform`] for `device_id` learned from observations, device listings,
    /// or driver registration, if known.
    pub fn cached_device_platform(&self, device_id: &str) -> Option<Platform> {
        if let Some(platform) = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .and_then(|o| o.platform)
        {
            return Some(platform);
        }
        self.known_device_platforms
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .copied()
    }

    pub(super) async fn resolve_device_platform(&self, device_id: &str) -> Platform {
        if let Some(platform) = self.cached_device_platform(device_id) {
            return platform;
        }
        if let Some(dev) = self
            .engine
            .list_devices()
            .await
            .into_iter()
            .find(|d| d.device_id == device_id)
        {
            self.note_device_platform(device_id, dev.platform);
            return dev.platform;
        }
        Platform::PhysicalIos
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
                    self.note_device_platform(&dev.device_id, dev.platform);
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
            self.note_device_platform(&dev.device_id, dev.platform);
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
                    self.note_device_platform(&dev.device_id, dev.platform);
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
        for dev in &devices {
            self.note_sidecar_device(&dev.device_id);
            self.note_device_platform(&dev.device_id, dev.platform);
        }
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
}

mod actions;
mod foreground;
mod gestures;
mod home_escape;
mod idempotency;
mod input;
mod open_app;
mod state;

/// Wait steps a batch must run through [`Goat2PhoneAdapter::act_with_options`] rather than in one
/// sidecar call.
fn is_wait_step(step: &PhoneCommand) -> bool {
    matches!(
        step,
        PhoneCommand::WaitFor { .. }
            | PhoneCommand::WaitGone { .. }
            | PhoneCommand::WaitStable { .. }
    )
}

#[path = "adapter_wait_auth.rs"]
mod wait_auth;
