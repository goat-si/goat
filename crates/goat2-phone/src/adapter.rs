use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use serde::{Deserialize, Serialize};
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
    EmergencyStopReport, PhoneGuardToggles, PrivacyCurtainGate, UrlOpenPolicy, WaitAuthChallenge,
    WaitAuthIssue,
};
use crate::protocol::{
    ActionEffect, BatchActionReceipt, BatchActionRequest, ClipboardCapabilityScope, CommandReceipt,
    CommandTarget, CommandVerdict, DeviceCapabilities, DeviceDescriptor, DigitizerEdge,
    LiveInputEvent, PhoneCommand, PhoneDriver, PhoneError, Platform, PolicyContext, PolicyDecision,
    PolicyGuard, SecretAccessScope, SecretProvider, SnapshotId, SwipeMotion,
};
use crate::sidecar::{
    PhysicalIosSidecarHandle, SidecarCapabilities, SidecarConfig, SidecarDaemonProvider,
    SidecarInstanceKey, SidecarTransport, UdsPeerIdentity,
};
use crate::swipe::{
    CachedObservationGuard, apply_cached_observation_to_describe, build_paced_swipe_events,
    parse_cached_observation, segment_intersects_box, swipe_error_code,
};
pub use config::Goat2PhoneConfig;
pub(crate) use gestures::extract_viewport_dims;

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

/// Provenance of a per-device pause so ephemeral teardown recovery can clear only
/// `SidecarTransition` latches and never override an operator pause, human takeover, or
/// emergency stop (#6793).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseSource {
    Operator,
    HumanTakeover,
    EmergencyStop,
    /// An emulator or simulator is paused and no person is known to have paused it (see
    /// [Goat2PhoneAdapter::recover_transition_pause]).
    SidecarTransition,
    /// The same on a physical phone. Treated like a person's pause.
    Unknown,
}

impl PauseSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::HumanTakeover => "human_takeover",
            Self::EmergencyStop => "emergency_stop",
            Self::SidecarTransition => "sidecar_transition",
            Self::Unknown => "unknown",
        }
    }

    pub const fn priority(self) -> u8 {
        match self {
            Self::SidecarTransition => 1,
            Self::Unknown => 2,
            Self::HumanTakeover => 3,
            Self::Operator => 4,
            Self::EmergencyStop => 5,
        }
    }

    /// No person is known to have paused the device.
    pub const fn is_nobodys(self) -> bool {
        matches!(self, Self::SidecarTransition | Self::Unknown)
    }

    /// The reason a refusal names, or [Self::Unknown].
    pub fn from_reason(code: Option<&str>, reason: Option<&str>) -> Self {
        if code.is_some_and(|c| c.eq_ignore_ascii_case("emergency_stopped")) {
            return Self::EmergencyStop;
        }
        if let Some(text) = reason {
            // The sidecar says this about every pause, whatever its reason.
            let lower = text
                .to_ascii_lowercase()
                .replace("human takeover or emergency stop", "");
            if lower.contains("emergency") || lower.contains("e-stop") {
                return Self::EmergencyStop;
            }
            if lower.contains("operator") {
                return Self::Operator;
            }
            if lower.contains("human") || lower.contains("takeover") || lower.contains("user") {
                return Self::HumanTakeover;
            }
        }
        Self::Unknown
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
    /// Highest-priority pause provenance recorded for local engine devices (lowercase normalized).
    engine_pause_sources: StdMutex<BTreeMap<String, PauseSource>>,
    /// Devices whose last input the sidecar refused as paused without its lock confirming it.
    unconfirmed_pauses: StdMutex<BTreeSet<String>>,
    /// The pauses to keep when device support is turned on again, while it is off.
    support_off_stop: StdMutex<Option<Vec<(String, PauseSource)>>>,
    /// Optional host listener invoked when a device's pause/stop visibility changes so SSE
    /// subscribers (such as `DeviceWorkspace`) refresh immediately without polling.
    pause_state_listener: StdMutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Open `wait_auth` handoffs for sidecar devices (in-process devices keep theirs in the engine).
    sidecar_wait_auth: StdMutex<BTreeMap<String, crate::guards::WaitAuthController>>,
    /// What the host can ask a phone beside its driver.
    device_tools: StdMutex<Option<Arc<dyn crate::PhoneDeviceTools>>>,
    /// Cached probe of capabilities bound to the live sidecar daemon instance identity.
    sidecar_caps: StdMutex<Option<(SidecarInstanceKey, SidecarCapabilities)>>,
    /// Daemon generation that last attested each device's surface.
    attested_devices: StdMutex<BTreeMap<String, u64>>,
    /// Devices whose own taint the running daemon (by generation) named when it refused an input.
    driver_tainted: StdMutex<BTreeMap<String, u64>>,
    /// Per-device serialization lock for mutating input admission and taint/release recovery.
    device_recovery_locks: StdMutex<BTreeMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// When true, mutating sidecar calls fail closed unless the sidecar explicitly advertises
    /// `capabilities.foregroundBinding: true`.
    require_device_foreground_binding: bool,
    /// Bounded idempotency ledger enforcing payload fingerprint conflict detection and
    /// `ActionEffect::NotSent` non-consumption.
    idempotency: StdMutex<idempotency::IdempotencyLedger>,
    /// Sensitive-app denylist used by secondary multi-window, Recents, and notification-shade guards
    /// (only the immutable Tier-0 floor while `blockSensitiveApps` is off).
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
        let sensitive_denylist = match config.protected_apps {
            Some(owner_cfg) => DenylistPolicyGuard::with_owner_config(owner_cfg),
            None => DenylistPolicyGuard::default_sensitive(),
        }
        .gated_by(Arc::clone(&config.sidecar.guard_toggles));
        let policy_guard: Arc<dyn PolicyGuard> = config
            .policy_guard
            .unwrap_or_else(|| Arc::new(sensitive_denylist.clone()));
        let mut engine = CommandEngine::new()
            .with_privacy_curtain(Arc::clone(&privacy_curtain))
            .with_pixel_guard(config.pixel_guard)
            .with_policy_guard(Arc::clone(&policy_guard))
            .with_sensitive_denylist(sensitive_denylist.clone())
            .with_url_policy(config.url_policy)
            .with_clipboard_scope(config.clipboard_scope);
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
            engine_pause_sources: StdMutex::new(BTreeMap::new()),
            unconfirmed_pauses: StdMutex::default(),
            support_off_stop: StdMutex::default(),
            pause_state_listener: StdMutex::new(None),
            sidecar_wait_auth: StdMutex::new(BTreeMap::new()),
            device_tools: StdMutex::default(),
            sidecar_caps: StdMutex::new(None),
            attested_devices: StdMutex::new(BTreeMap::new()),
            driver_tainted: StdMutex::new(BTreeMap::new()),
            device_recovery_locks: StdMutex::new(BTreeMap::new()),
            require_device_foreground_binding: false,
            idempotency: StdMutex::new(idempotency::IdempotencyLedger::new()),
            sensitive_denylist,
        }
    }

    /// Registers a listener invoked whenever engine or sidecar pause/stop visibility transitions.
    pub fn set_pause_state_listener(&self, listener: Arc<dyn Fn() + Send + Sync>) {
        *self
            .pause_state_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(listener);
    }

    pub(super) fn notify_pause_state_changed(&self) {
        let listener = self
            .pause_state_listener
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cb) = listener {
            cb();
        }
    }

    /// Monotonically latches a sidecar-observed pause onto the shared pause records with explicit
    /// provenance so UI overlays and `describe()` agree with the sidecar lock. Higher-priority
    /// provenance (`EmergencyStop > Operator > HumanTakeover > Unknown > SidecarTransition`) is never
    /// downgraded. Read-only observations must NEVER clear an active pause.
    pub(crate) fn latch_sidecar_paused_with_source(&self, device_id: &str, source: PauseSource) {
        let key = device_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        if !source.is_nobodys() {
            self.count_device_stop(device_id);
        }
        let was_stopped = self.is_device_stopped(device_id);
        let mut paused = self
            .pauses()
            .paused
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match paused.get_mut(&key) {
            Some(existing) if existing.priority() >= source.priority() => {}
            Some(existing) => *existing = source,
            None => {
                if source.is_nobodys() {
                    self.privacy_curtain.count_unexplained_pause(&key);
                }
                paused.insert(key, source);
            }
        }
        drop(paused);
        if !was_stopped && self.is_device_stopped(device_id) {
            self.notify_pause_state_changed();
        }
    }

    pub(crate) fn latch_sidecar_paused(&self, device_id: &str) {
        self.latch_sidecar_paused_with_source(device_id, self.unexplained_source(device_id));
    }

    /// Records an explicit operator pause synchronously without spawning or probing any sidecar,
    /// upgrading any weaker `SidecarTransition` latch to `PauseSource::Operator` (#6793).
    pub fn record_operator_pause(&self, device_id: &str) {
        self.latch_sidecar_paused_with_source(device_id, PauseSource::Operator);
    }

    /// Returns the highest-priority pause provenance currently known for `device_id`, if paused.
    pub fn pause_source(&self, device_id: &str) -> Option<PauseSource> {
        if self.privacy_curtain.is_global_curtain() {
            return Some(PauseSource::EmergencyStop);
        }
        if self
            .pauses()
            .stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|id| id.eq_ignore_ascii_case(device_id))
        {
            return Some(PauseSource::EmergencyStop);
        }
        let key = device_id.trim().to_ascii_lowercase();
        let sidecar = self
            .pauses()
            .paused
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .copied();
        let engine = self
            .engine_pause_sources
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .copied();
        let best = match (sidecar, engine) {
            (Some(a), Some(b)) => Some(if a.priority() >= b.priority() { a } else { b }),
            (a, b) => a.or(b),
        };
        if best.is_some() {
            return best;
        }
        if self.privacy_curtain.is_active(device_id) {
            return Some(PauseSource::EmergencyStop);
        }
        if self.engine.is_device_paused(device_id) {
            return Some(PauseSource::Operator);
        }
        None
    }

    /// Configures the host clipboard capability scope (`None` by default, fail-closed).
    pub fn set_clipboard_scope(&self, scope: ClipboardCapabilityScope) {
        self.engine.set_clipboard_scope(scope);
    }

    /// Returns the active host clipboard capability scope.
    pub fn clipboard_scope(&self) -> ClipboardCapabilityScope {
        self.engine.clipboard_scope()
    }

    /// Attaches the host's tools. Only they can say who gets a GOAT link when the driver cannot.
    pub fn set_device_tools(&self, tools: Arc<dyn crate::PhoneDeviceTools>) {
        *self.device_tools.lock().unwrap_or_else(|e| e.into_inner()) = Some(tools);
    }

    /// Replaces the URL scheme validation policy for `phone.openUrl`.
    pub fn set_url_policy(&self, policy: UrlOpenPolicy) {
        self.engine.set_url_policy(policy);
    }

    /// Returns the active URL scheme validation policy for `phone.openUrl`.
    pub fn url_policy(&self) -> UrlOpenPolicy {
        self.engine.url_policy()
    }

    /// Returns `true` when `bundle_id` is protected/denied by this adapter's sensitive-app policy.
    pub fn is_protected_app(&self, bundle_id: &str) -> bool {
        self.sensitive_denylist.is_denied(bundle_id) || self.engine.is_protected_app(bundle_id)
    }

    /// The person's Phone Use guard choices this adapter and its sidecar follow.
    pub fn guard_toggles(&self) -> Arc<PhoneGuardToggles> {
        self.sidecar.guard_toggles()
    }

    /// Requires the sidecar to advertise `capabilities.foregroundBinding: true` before any mutating
    /// sidecar action is dispatched; fails closed with `foreground_binding_unsupported` otherwise.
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
        let config = SidecarConfig::default();
        let sensitive_denylist =
            DenylistPolicyGuard::default_sensitive().gated_by(Arc::clone(&config.guard_toggles));
        let policy_guard: Arc<dyn PolicyGuard> = Arc::new(sensitive_denylist.clone());
        let engine = CommandEngine::with_mock(driver)
            .with_policy_guard(Arc::clone(&policy_guard))
            .with_sensitive_denylist(sensitive_denylist.clone());
        let privacy_curtain = engine.privacy_curtain();
        let sidecar = Arc::new(SidecarTransport::new(config));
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
            engine_pause_sources: StdMutex::new(BTreeMap::new()),
            unconfirmed_pauses: StdMutex::default(),
            support_off_stop: StdMutex::default(),
            pause_state_listener: StdMutex::new(None),
            sidecar_wait_auth: StdMutex::new(BTreeMap::new()),
            device_tools: StdMutex::default(),
            sidecar_caps: StdMutex::new(None),
            attested_devices: StdMutex::new(BTreeMap::new()),
            driver_tainted: StdMutex::new(BTreeMap::new()),
            device_recovery_locks: StdMutex::new(BTreeMap::new()),
            require_device_foreground_binding: false,
            idempotency: StdMutex::new(idempotency::IdempotencyLedger::new()),
            sensitive_denylist,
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
        !crate::is_companion_id(device_id)
            && (self.sidecar.is_attached_socket() || !self.engine.has_local_device(device_id).await)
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
        if self.engine.has_in_process_device().await && !self.sidecar.is_attached_socket() {
            return Ok(local);
        }
        let companions = self.engine.companion_devices().await;
        let mut devices = match self.sidecar.list_devices().await {
            Ok(devices) => devices,
            // A companion phone stays usable when the sidecar cannot start.
            Err(_) if !companions.is_empty() => return Ok(companions),
            Err(err) => return Err(err),
        };
        for dev in &devices {
            self.note_sidecar_device(&dev.device_id);
            self.note_device_platform(&dev.device_id, dev.platform);
        }
        devices.extend(companions);
        Ok(devices)
    }

    /// Lists currently registered local devices, or queries the sidecar when attached or no
    /// local in-process drivers are registered.
    pub async fn list_devices(&self) -> Vec<DeviceDescriptor> {
        let local = self.engine.list_devices().await;
        if self.engine.has_in_process_device().await && !self.sidecar.is_attached_socket() {
            return local;
        }
        match self.sidecar.list_devices().await {
            Ok(mut devices) => {
                for dev in &devices {
                    self.note_sidecar_device(&dev.device_id);
                    self.note_device_platform(&dev.device_id, dev.platform);
                }
                devices.extend(self.engine.companion_devices().await);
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
        // A companion phone is the default only when nothing else is attached.
        let companion = self
            .engine
            .companion_devices()
            .await
            .into_iter()
            .next()
            .map(|d| d.device_id);
        let devices = match self.sidecar.list_devices().await {
            Ok(devices) => devices,
            Err(err) => return companion.ok_or(err),
        };
        for dev in &devices {
            self.note_sidecar_device(&dev.device_id);
            self.note_device_platform(&dev.device_id, dev.platform);
        }
        select_preferred_device_id(&devices)
            .or(companion)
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
            None => self.sidecar.is_attached_socket() || !self.engine.has_in_process_device().await,
        };
        if use_sidecar && let Ok(mut val) = self.sidecar.describe(device_id).await {
            if let Some(locks) = val.get("locks") {
                match locks {
                    Value::Array(items) => {
                        for item in items {
                            if item.get("paused").and_then(Value::as_bool) == Some(true)
                                && let Some(id) = item.get("deviceId").and_then(Value::as_str)
                            {
                                self.latch_sidecar_paused(id);
                            }
                        }
                    }
                    Value::Object(map) => {
                        for (key, entry) in map {
                            if entry.get("paused").and_then(Value::as_bool) == Some(true) {
                                let id = entry
                                    .get("deviceId")
                                    .and_then(Value::as_str)
                                    .unwrap_or(key.as_str());
                                self.latch_sidecar_paused(id);
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Some(lock) = val.get("lock")
                && lock.get("paused").and_then(Value::as_bool) == Some(true)
                && let Some(id) = lock.get("deviceId").and_then(Value::as_str).or(device_id)
            {
                self.latch_sidecar_paused(id);
            }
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
}

mod actions;
mod actions_batch;
mod actions_secret;
mod actions_surface;
mod apps;
mod assert_screen;
mod companion;
mod config;
mod fill_target;
pub use fill_target::FillPlan;

mod agent_swipe;
mod foreground;
mod gestures;
mod home_escape;
mod idempotency;
mod input;
mod live_evidence;
mod live_input;
mod lock_gate;
mod observe_options;
pub use observe_options::TAINT_CLEAR_REFUSED_CODE;
mod open_app;
mod owed_resume;
pub(crate) use owed_resume::SharedPauses;
mod resume;
mod state;
mod surface_reread;
mod transition_pause;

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
