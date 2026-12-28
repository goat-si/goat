//! Privacy, policy, and taint guards.

use super::*;

#[path = "policy_bundles.rs"]
mod policy_bundles;
#[path = "policy_url.rs"]
mod policy_url;

pub(crate) use policy_bundles::{BUNDLE_ID_REQUIRED, is_exact_bundle_id};
pub use policy_bundles::{
    DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES, DEFAULT_SENSITIVE_PHONE_BUNDLES,
    IMMUTABLE_PROTECTED_PHONE_BUNDLES, LegacyProtectedAppsV1, MAX_BUNDLE_ID_LEN,
    MAX_CUSTOM_PROTECTED_APP_ENTRIES, PROTECTED_APPS_SCHEMA_VERSION, ProtectedAppsConfig,
    ProtectedAppsMigrationResult, is_immutable_protected, migrate_protected_apps_once,
    normalize_bundle_id,
};
pub use policy_url::{
    DEFAULT_ALLOWED_URL_SCHEMES, HARD_BLOCKED_URL_SCHEMES, MAX_OPEN_URL_BYTES, UrlOpenPolicy,
    UrlValidationError, ValidatedOpenUrl, is_hard_blocked_scheme, validate_open_url,
};

// ---------------------------------------------------------------------------
// Privacy Curtain Gate
// ---------------------------------------------------------------------------

/// Shared Privacy Curtain Gate blocking outbound frames and mutations globally or per device.
///
/// Every transition (global, observation or hold; raise or clear) runs under one transition
/// lock and moves an epoch inside it: a global one the global epoch, one of a device that device's
/// own. [`PrivacyCurtainGate::snapshot`] reads state and both epochs under the same lock. Two
/// snapshots of a device with the same [CurtainEpoch] therefore prove that nothing concerning that
/// device happened in between, even a curtain that was raised and cleared again (ABA), while a
/// transition of another device does not show.
#[derive(Debug, Default)]
pub struct PrivacyCurtainGate {
    global: AtomicBool,
    observation_devices: Mutex<BTreeSet<String>>,
    manual_holds: Mutex<BTreeMap<String, usize>>,
    global_epoch: AtomicU64,
    /// Transitions of each device, by [curtain_key]. Entries stay: a removed one would start again
    /// at 0 and could hide a raise and clear.
    device_epochs: Mutex<BTreeMap<String, u64>>,
    transitions: Mutex<()>,
    /// How often everything, and each device (in lowercase), was paused or stopped.
    stops: Mutex<(u64, BTreeMap<String, u64>)>,
    /// How often each device was found paused with nobody known to have paused it. Kept apart from [Self::stops]: such a pause
    /// may be lifted automatically, and only a stop somebody made may end that.
    unexplained: Mutex<BTreeMap<String, u64>>,
    /// Shared by every adapter on one sidecar, as the curtain is.
    pub(crate) pauses: crate::adapter::SharedPauses,
}

/// Device ids arrive in different letter cases (iOS UDIDs), and name one device all the same.
fn curtain_key(device_id: &str) -> String {
    device_id.trim().to_ascii_lowercase()
}

/// The transitions that concern one device so far. Both counters only grow. Compare whole values:
/// the global counter alone misses a curtain of the device itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CurtainEpoch {
    pub global_epoch: u64,
    pub device_epoch: u64,
}

/// Curtain state and transition epoch for one device, read atomically with respect to every
/// transition (see [`PrivacyCurtainGate::snapshot`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurtainSnapshot {
    pub active: bool,
    pub epoch: CurtainEpoch,
}

/// Ref-counted RAII hold keeping a device's privacy curtain active until dropped.
#[derive(Debug)]
pub struct PrivacyCurtainHold {
    gate: Arc<PrivacyCurtainGate>,
    device_id: String,
}

impl Drop for PrivacyCurtainHold {
    fn drop(&mut self) {
        let _transition = self.gate.lock_transitions();
        let mut holds = self
            .gate
            .manual_holds
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(count) = holds.get_mut(&self.device_id) {
            if *count <= 1 {
                holds.remove(&self.device_id);
            } else {
                *count -= 1;
            }
        }
        drop(holds);
        self.gate.count_device_transition(&self.device_id);
    }
}

impl PrivacyCurtainGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Serializes transitions and snapshots (lock order: `transitions`, then the state locks).
    pub(crate) fn lock_transitions(&self) -> std::sync::MutexGuard<'_, ()> {
        self.transitions.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_global_curtain(&self, active: bool) {
        let _transition = self.lock_transitions();
        self.global.store(active, Ordering::SeqCst);
        self.global_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Counts a transition of one device. The caller holds the transition lock.
    fn count_device_transition(&self, key: &str) {
        let mut epochs = self.device_epochs.lock().unwrap_or_else(|e| e.into_inner());
        *epochs.entry(key.to_owned()).or_default() += 1;
    }

    /// The device's own transitions so far. The caller holds the transition lock.
    fn device_epoch(&self, device_id: &str) -> u64 {
        let epochs = self.device_epochs.lock().unwrap_or_else(|e| e.into_inner());
        epochs.get(&curtain_key(device_id)).copied().unwrap_or(0)
    }

    /// Reads whether the curtain is active for `device_id` together with its transition epoch,
    /// atomically with respect to every transition. A caller that releases pixels captured
    /// between two snapshots must require both to be inactive with equal epochs; the second
    /// snapshot is the linearization point of that release.
    pub fn snapshot(&self, device_id: &str) -> CurtainSnapshot {
        let _transition = self.lock_transitions();
        CurtainSnapshot {
            active: self.is_active(device_id),
            epoch: CurtainEpoch {
                global_epoch: self.global_epoch.load(Ordering::SeqCst),
                device_epoch: self.device_epoch(device_id),
            },
        }
    }

    /// Counts a pause or emergency stop of one device, or of all of them. Every adapter on one
    /// sidecar shares this gate, so a resume made through one notices a stop made through another.
    pub(crate) fn count_stop(&self, device_id: Option<&str>) {
        let mut stops = self.stops.lock().unwrap_or_else(|e| e.into_inner());
        match device_id {
            None => stops.0 += 1,
            Some(id) => *stops.1.entry(curtain_key(id)).or_default() += 1,
        }
    }

    /// The stops of everything and of this device so far.
    pub(crate) fn stops_of(&self, device_id: &str) -> (u64, u64) {
        let stops = self.stops.lock().unwrap_or_else(|e| e.into_inner());
        let one = stops.1.get(&curtain_key(device_id));
        (stops.0, one.copied().unwrap_or(0))
    }

    pub(crate) fn count_unexplained_pause(&self, device_id: &str) {
        let mut pauses = self.unexplained.lock().unwrap_or_else(|e| e.into_inner());
        *pauses.entry(curtain_key(device_id)).or_default() += 1;
    }

    /// Grows with every pause and stop that concerns this device, and never shrinks. See [PauseFence].
    pub fn pause_epoch(&self, device_id: &str) -> u64 {
        let (all, one) = self.stops_of(device_id);
        let pauses = self.unexplained.lock().unwrap_or_else(|e| e.into_inner());
        all + one + pauses.get(&curtain_key(device_id)).copied().unwrap_or(0)
    }

    /// Every device's stops so far, by its id in lowercase.
    pub(crate) fn stops_by_device(&self) -> BTreeMap<String, u64> {
        self.stops
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .clone()
    }

    pub fn is_global_curtain(&self) -> bool {
        self.global.load(Ordering::SeqCst)
    }

    pub fn set_observation_curtain(&self, device_id: &str, active: bool) {
        let _transition = self.lock_transitions();
        let key = curtain_key(device_id);
        let mut devices = self
            .observation_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if active {
            devices.insert(key.clone());
        } else {
            devices.remove(&key);
        }
        drop(devices);
        self.count_device_transition(&key);
    }

    pub fn set_device_curtain(&self, device_id: &str, active: bool) {
        self.set_observation_curtain(device_id, active);
    }

    pub fn acquire_device_hold(self: &Arc<Self>, device_id: &str) -> PrivacyCurtainHold {
        let _transition = self.lock_transitions();
        let mut holds = self.manual_holds.lock().unwrap_or_else(|e| e.into_inner());
        let key = curtain_key(device_id);
        let count = holds.entry(key.clone()).or_insert(0);
        *count = count.saturating_add(1);
        drop(holds);
        self.count_device_transition(&key);
        PrivacyCurtainHold {
            gate: Arc::clone(self),
            device_id: key,
        }
    }

    pub fn active_hold_count(&self, device_id: &str) -> usize {
        let holds = self.manual_holds.lock().unwrap_or_else(|e| e.into_inner());
        holds.get(&curtain_key(device_id)).copied().unwrap_or(0)
    }

    pub fn is_active(&self, device_id: &str) -> bool {
        if self.global.load(Ordering::SeqCst) {
            return true;
        }
        {
            let devices = self
                .observation_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if devices.contains(&curtain_key(device_id)) {
                return true;
            }
        }
        let holds = self.manual_holds.lock().unwrap_or_else(|e| e.into_inner());
        holds.get(&curtain_key(device_id)).copied().unwrap_or(0) > 0
    }
}

// ---------------------------------------------------------------------------
// Emergency stop report
// ---------------------------------------------------------------------------

/// Error recorded for a specific device during `emergency_stop_all`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmergencyStopDeviceError {
    pub device_id: String,
    pub error: String,
}

/// Structured report returned by `emergency_stop_all`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmergencyStopReport {
    pub stopped_devices: usize,
    pub elapsed_ms: u64,
    pub privacy_curtain_active: bool,
    #[serde(default)]
    pub errors: Vec<EmergencyStopDeviceError>,
}

// ---------------------------------------------------------------------------
// Policy guard & taint tracker
// ---------------------------------------------------------------------------

/// Default policy-neutral guard: enforces read-only until `allow_control` is granted
/// and routes secret fills through `RequireSecret`.
#[derive(Debug, Clone, Default)]
pub struct NeutralPolicyGuard;

impl PolicyGuard for NeutralPolicyGuard {
    fn profile_name(&self) -> &str {
        "neutral"
    }

    fn evaluate(&self, ctx: &PolicyContext) -> PolicyDecision {
        if !ctx.is_mutating {
            return PolicyDecision::Allow;
        }
        if !ctx.allow_control {
            return PolicyDecision::Deny {
                code: "control_disabled".to_owned(),
                reason: format!(
                    "device '{}' is read-only; host must grant control before '{}'",
                    ctx.device_id, ctx.method
                ),
            };
        }
        if let Some(handle) = &ctx.secret_handle {
            return PolicyDecision::RequireSecret {
                alias_hint: Some(handle.as_str().to_owned()),
            };
        }
        PolicyDecision::Allow
    }
}

/// Tier-A fail-closed sensitive-app policy guard for Phone Use.
///
/// Refuses mutations — and, when `block_read_on_denied` is true, observations — whenever the
/// foreground app matches a hard-denied bundle ID or prefix (including owner custom additions),
/// respecting owner exclusions only for non-immutable default apps, and delegating all other apps
/// to [`NeutralPolicyGuard`]. Gated by the person's `blockSensitiveApps` choice
/// ([Self::gated_by]), only the immutable Tier-0 floor and owner additions are denied while it
/// is off.
#[derive(Debug, Clone)]
pub struct DenylistPolicyGuard {
    denied_bundles: BTreeSet<String>,
    denied_prefixes: Vec<String>,
    owner_config: ProtectedAppsConfig,
    block_read_on_denied: bool,
    fail_closed_on_unknown: bool,
    toggles: Option<Arc<PhoneGuardToggles>>,
}

impl DenylistPolicyGuard {
    /// Builds the default sensitive-app denylist (`block_read_on_denied = true`,
    /// `fail_closed_on_unknown = true` for mutating calls).
    pub fn default_sensitive() -> Self {
        Self::with_owner_config(ProtectedAppsConfig::default())
    }

    /// Builds the sensitive-app denylist with owner custom additions and non-immutable exclusions.
    pub fn with_owner_config(config: ProtectedAppsConfig) -> Self {
        let owner_config = config.normalized();
        let mut denied_bundles: BTreeSet<String> = DEFAULT_SENSITIVE_PHONE_BUNDLES
            .iter()
            .map(|b| (*b).to_owned())
            .collect();
        for excluded in &owner_config.excluded {
            if !is_immutable_protected(excluded) {
                denied_bundles.remove(excluded);
            }
        }
        for added in &owner_config.added {
            denied_bundles.insert(added.clone());
        }
        Self {
            denied_bundles,
            denied_prefixes: DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
            owner_config,
            block_read_on_denied: true,
            fail_closed_on_unknown: true,
            toggles: None,
        }
    }

    /// Follows the person's `blockSensitiveApps` choice: while it is off, only the immutable Tier-0
    /// floor (OS authentication, keychains, password managers, authenticators, OS wallets) and the
    /// apps the person added to their own protected list are denied. The live list in `toggles`
    /// counts on top of the one given at construction. A mutation still needs a known foreground
    /// app either way.
    pub fn gated_by(mut self, toggles: Arc<PhoneGuardToggles>) -> Self {
        self.toggles = Some(toggles);
        self
    }

    /// Returns the normalized owner custom protected-apps configuration applied to this guard.
    pub fn owner_config(&self) -> &ProtectedAppsConfig {
        &self.owner_config
    }

    /// Returns `true` when `bundle_id` matches a hard-denied sensitive app (case-insensitive).
    pub fn is_denied(&self, bundle_id: &str) -> bool {
        let norm = bundle_id.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return false;
        }
        if is_immutable_protected(&norm) || self.owner_config.added.contains(&norm) {
            return true;
        }
        let live = self.toggles.as_ref().map(|t| t.protected_apps());
        if live.as_ref().is_some_and(|apps| apps.added.contains(&norm)) {
            return true;
        }
        self.toggles
            .as_ref()
            .is_none_or(|t| t.block_sensitive_apps())
            && !live.is_some_and(|apps| apps.excluded.contains(&norm))
            && (self.denied_bundles.contains(&norm)
                || self
                    .denied_prefixes
                    .iter()
                    .any(|prefix| norm.starts_with(prefix)))
    }

    pub const fn blocks_reads_on_denied(&self) -> bool {
        self.block_read_on_denied
    }
}

impl Default for DenylistPolicyGuard {
    fn default() -> Self {
        Self::default_sensitive()
    }
}

impl PolicyGuard for DenylistPolicyGuard {
    fn profile_name(&self) -> &str {
        "denylist_sensitive"
    }

    fn evaluate(&self, ctx: &PolicyContext) -> PolicyDecision {
        let bundle = ctx
            .foreground_bundle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match bundle {
            Some(bundle)
                if self.is_denied(bundle) && (ctx.is_mutating || self.block_read_on_denied) =>
            {
                return PolicyDecision::Deny {
                    code: "hard_denied_app".to_owned(),
                    reason: "foreground app is excluded by sensitive-app policy".to_owned(),
                };
            }
            None if ctx.is_mutating && self.fail_closed_on_unknown => {
                return PolicyDecision::Deny {
                    code: "foreground_app_unknown".to_owned(),
                    reason: "foreground app is unknown; observe a non-denied app before mutating"
                        .to_owned(),
                };
            }
            _ => {}
        }
        NeutralPolicyGuard.evaluate(ctx)
    }
}

/// Session taint state enforcing the `ActionEffect::Unknown` safety invariant.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TaintState {
    #[default]
    Clean,
    Tainted {
        call_id: u64,
        control_epoch: u64,
        tainted_snapshot_id: Option<SnapshotId>,
        reason: String,
    },
}

/// State machine locking a device session upon [`ActionEffect::Unknown`].
#[derive(Debug, Clone, Default)]
pub struct TaintTracker {
    state: TaintState,
}

impl TaintTracker {
    pub fn new() -> Self {
        Self {
            state: TaintState::Clean,
        }
    }

    pub fn state(&self) -> &TaintState {
        &self.state
    }

    pub fn is_tainted(&self) -> bool {
        matches!(self.state, TaintState::Tainted { .. })
    }

    pub fn record_effect(
        &mut self,
        call_id: u64,
        control_epoch: u64,
        snapshot_id: Option<SnapshotId>,
        effect: ActionEffect,
        reason: impl Into<String>,
    ) {
        if effect.is_tainting() {
            self.state = TaintState::Tainted {
                call_id,
                control_epoch,
                tainted_snapshot_id: snapshot_id,
                reason: reason.into(),
            };
        }
    }

    pub fn ensure_clean(&self) -> Result<(), PhoneError> {
        match &self.state {
            TaintState::Clean => Ok(()),
            TaintState::Tainted {
                call_id, reason, ..
            } => Err(PhoneError::TaintedSession {
                call_id: *call_id,
                reason: reason.clone(),
            }),
        }
    }

    pub fn clear_taint(&mut self, observed_snapshot_id: &SnapshotId) -> Result<(), PhoneError> {
        match &self.state {
            TaintState::Clean => Ok(()),
            TaintState::Tainted {
                tainted_snapshot_id,
                ..
            } => {
                if tainted_snapshot_id.as_ref() == Some(observed_snapshot_id) {
                    return Err(PhoneError::StaleSnapshot {
                        expected: "fresh post-taint observation".to_owned(),
                        got: observed_snapshot_id.as_str().to_owned(),
                    });
                }
                self.state = TaintState::Clean;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod policy_tests;
