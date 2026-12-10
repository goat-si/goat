//! Local fail-closed phone guards: monotonic `ControlLockTable`, `PrivacyCurtainGate`,
//! `TaintTracker`, `NeutralPolicyGuard`, `InMemorySecretProvider`, and `WaitAuthController`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use crate::protocol::{
    ActionEffect, CommandVerdict, PhoneError, PolicyContext, PolicyDecision, PolicyGuard,
    SecretAccessScope, SecretAliasMeta, SecretHandle, SecretProvider, SecretValue, SnapshotId,
    sha256_hex,
};

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff: u8 = if a.len() == b.len() { 0 } else { 1 };
    for i in 0..max_len {
        let lhs = a.get(i).copied().unwrap_or(0);
        let rhs = b.get(i).copied().unwrap_or(0);
        diff |= lhs ^ rhs;
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// Control lock table (monotonic control_epoch fencing)
// ---------------------------------------------------------------------------

/// Control lock state for a single registered device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlLockState {
    pub device_id: String,
    pub allow_control: bool,
    pub paused: bool,
    pub owner: Option<String>,
    pub control_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

/// Active lease returned when control is claimed, renewed, or preempted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlLockLease {
    pub device_id: String,
    pub owner: String,
    pub control_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

/// Structured fail-closed denial emitted by [`ControlLockTable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ControlLockDenied {
    StaleControlEpoch {
        device_id: String,
        expected: u64,
        current: u64,
    },
    ReadOnly {
        device_id: String,
    },
    Paused {
        device_id: String,
    },
    AlreadyHeld {
        device_id: String,
    },
    OwnerMismatch {
        device_id: String,
    },
    DeviceNotFound {
        device_id: String,
    },
    InvalidOwner,
    InvalidTtl,
}

impl fmt::Display for ControlLockDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StaleControlEpoch {
                device_id,
                expected,
                current,
            } => write!(
                f,
                "stale control_epoch {expected} for device '{device_id}' (current is {current})"
            ),
            Self::ReadOnly { device_id } => {
                write!(
                    f,
                    "device '{device_id}' is read-only; explicit control claim required"
                )
            }
            Self::Paused { device_id } => write!(
                f,
                "device '{device_id}' is paused after human takeover or emergency stop"
            ),
            Self::AlreadyHeld { device_id } => write!(
                f,
                "device '{device_id}' control lock is already held by another owner"
            ),
            Self::OwnerMismatch { device_id } => {
                write!(f, "device '{device_id}' lease owner mismatch")
            }
            Self::DeviceNotFound { device_id } => {
                write!(f, "device '{device_id}' not found in control lock table")
            }
            Self::InvalidOwner => f.write_str("control owner must not be empty"),
            Self::InvalidTtl => f.write_str("control lease ttl_ms must be greater than 0"),
        }
    }
}

impl std::error::Error for ControlLockDenied {}

impl ControlLockDenied {
    /// Returns the stable machine-readable error code for receipts and RPC responses.
    pub const fn error_code(&self) -> &'static str {
        match self {
            Self::StaleControlEpoch { .. } => "stale_control_epoch",
            Self::ReadOnly { .. } => "control_locked",
            Self::Paused { .. } => "control_paused",
            Self::AlreadyHeld { .. } => "control_lock_denied",
            Self::OwnerMismatch { .. } => "control_lock_denied",
            Self::DeviceNotFound { .. } => "device_not_found",
            Self::InvalidOwner => "invalid_argument",
            Self::InvalidTtl => "invalid_argument",
        }
    }
}

impl From<ControlLockDenied> for PhoneError {
    fn from(denied: ControlLockDenied) -> Self {
        match denied {
            ControlLockDenied::StaleControlEpoch {
                expected, current, ..
            } => PhoneError::StaleControlEpoch { expected, current },
            ControlLockDenied::DeviceNotFound { device_id } => {
                PhoneError::DeviceNotFound(device_id)
            }
            ControlLockDenied::InvalidOwner => {
                PhoneError::InvalidArgument("control owner must not be empty".to_owned())
            }
            ControlLockDenied::InvalidTtl => PhoneError::InvalidArgument(
                "control lease ttl_ms must be greater than 0".to_owned(),
            ),
            other => PhoneError::ControlLocked(other.to_string()),
        }
    }
}

/// Monotonic `control_epoch` single-writer lock table enforcing default read-only access,
/// exclusive `claim` / `renew` / `release` / `preempt` leases, pause/resume, and `emergency_stop_all`.
#[derive(Debug, Default)]
pub struct ControlLockTable {
    locks: BTreeMap<String, ControlLockState>,
    expires_at: BTreeMap<String, Instant>,
}

impl ControlLockTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ensure_device(&mut self, device_id: &str) -> &ControlLockState {
        self.locks
            .entry(device_id.to_owned())
            .or_insert_with(|| ControlLockState {
                device_id: device_id.to_owned(),
                allow_control: false,
                paused: false,
                owner: None,
                control_epoch: 1,
                expires_at_ms: None,
            })
    }

    pub fn is_expired(&self, device_id: &str) -> bool {
        self.locks
            .get(device_id)
            .is_some_and(|state| state.allow_control)
            && self
                .expires_at
                .get(device_id)
                .is_some_and(|&deadline| Instant::now() >= deadline)
    }

    pub fn claim(
        &mut self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        self.claim_with_ttl(device_id, owner, None)
    }

    pub fn claim_with_ttl(
        &mut self,
        device_id: &str,
        owner: impl Into<String>,
        ttl_ms: Option<u64>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let owner = owner.into();
        if owner.trim().is_empty() {
            return Err(ControlLockDenied::InvalidOwner);
        }
        let (deadline, expires_at_ms) = match ttl_ms {
            None => (None, None),
            Some(0) => return Err(ControlLockDenied::InvalidTtl),
            Some(ttl) => (
                Instant::now().checked_add(Duration::from_millis(ttl)),
                Some(now_epoch_ms().saturating_add(ttl)),
            ),
        };
        let is_expired = self.is_expired(device_id);
        let state = self
            .locks
            .entry(device_id.to_owned())
            .or_insert_with(|| ControlLockState {
                device_id: device_id.to_owned(),
                allow_control: false,
                paused: false,
                owner: None,
                control_epoch: 0,
                expires_at_ms: None,
            });
        if state.paused {
            return Err(ControlLockDenied::Paused {
                device_id: device_id.to_owned(),
            });
        }
        if !is_expired
            && state.allow_control
            && state
                .owner
                .as_deref()
                .is_some_and(|existing| existing != owner)
        {
            return Err(ControlLockDenied::AlreadyHeld {
                device_id: device_id.to_owned(),
            });
        }
        state.control_epoch += 1;
        state.allow_control = true;
        state.owner = Some(owner.clone());
        state.expires_at_ms = expires_at_ms;
        if let Some(d) = deadline {
            self.expires_at.insert(device_id.to_owned(), d);
        } else {
            self.expires_at.remove(device_id);
        }
        Ok(ControlLockLease {
            device_id: device_id.to_owned(),
            owner,
            control_epoch: state.control_epoch,
            expires_at_ms,
        })
    }

    pub fn renew(
        &mut self,
        device_id: &str,
        owner: &str,
        expected_epoch: u64,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        if owner.trim().is_empty() {
            return Err(ControlLockDenied::InvalidOwner);
        }
        let expired = self.is_expired(device_id);
        let state = self
            .locks
            .get(device_id)
            .ok_or_else(|| ControlLockDenied::DeviceNotFound {
                device_id: device_id.to_owned(),
            })?;
        if state.paused {
            return Err(ControlLockDenied::Paused {
                device_id: device_id.to_owned(),
            });
        }
        if !state.allow_control || expired {
            return Err(ControlLockDenied::ReadOnly {
                device_id: device_id.to_owned(),
            });
        }
        if state.control_epoch != expected_epoch {
            return Err(ControlLockDenied::StaleControlEpoch {
                device_id: device_id.to_owned(),
                expected: expected_epoch,
                current: state.control_epoch,
            });
        }
        if state.owner.as_deref() != Some(owner) {
            return Err(ControlLockDenied::OwnerMismatch {
                device_id: device_id.to_owned(),
            });
        }
        Ok(ControlLockLease {
            device_id: device_id.to_owned(),
            owner: owner.to_owned(),
            control_epoch: state.control_epoch,
            expires_at_ms: state.expires_at_ms,
        })
    }

    pub fn release(
        &mut self,
        device_id: &str,
        owner: Option<&str>,
        expected_epoch: Option<u64>,
    ) -> Result<u64, ControlLockDenied> {
        let state =
            self.locks
                .get_mut(device_id)
                .ok_or_else(|| ControlLockDenied::DeviceNotFound {
                    device_id: device_id.to_owned(),
                })?;
        if let Some(expected) = expected_epoch
            && state.control_epoch != expected
        {
            return Err(ControlLockDenied::StaleControlEpoch {
                device_id: device_id.to_owned(),
                expected,
                current: state.control_epoch,
            });
        }
        if let Some(expected_owner) = owner
            && state.allow_control
            && state.owner.as_deref() != Some(expected_owner)
        {
            return Err(ControlLockDenied::OwnerMismatch {
                device_id: device_id.to_owned(),
            });
        }
        state.control_epoch += 1;
        state.allow_control = false;
        state.owner = None;
        state.expires_at_ms = None;
        let epoch = state.control_epoch;
        self.expires_at.remove(device_id);
        Ok(epoch)
    }

    pub fn preempt(
        &mut self,
        device_id: &str,
        new_owner: impl Into<String>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let new_owner = new_owner.into();
        if new_owner.trim().is_empty() {
            return Err(ControlLockDenied::InvalidOwner);
        }
        let state = self
            .locks
            .entry(device_id.to_owned())
            .or_insert_with(|| ControlLockState {
                device_id: device_id.to_owned(),
                allow_control: false,
                paused: false,
                owner: None,
                control_epoch: 0,
                expires_at_ms: None,
            });
        if state.paused {
            return Err(ControlLockDenied::Paused {
                device_id: device_id.to_owned(),
            });
        }
        state.control_epoch += 1;
        state.allow_control = true;
        state.owner = Some(new_owner.clone());
        state.expires_at_ms = None;
        let epoch = state.control_epoch;
        self.expires_at.remove(device_id);
        Ok(ControlLockLease {
            device_id: device_id.to_owned(),
            owner: new_owner,
            control_epoch: epoch,
            expires_at_ms: None,
        })
    }

    pub fn grant_control(
        &mut self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, PhoneError> {
        self.preempt(device_id, owner).map_err(PhoneError::from)
    }

    pub fn revoke_control(&mut self, device_id: &str) -> Result<u64, PhoneError> {
        self.release(device_id, None, None)
            .map_err(PhoneError::from)
    }

    pub fn pause(&mut self, device_id: &str) -> Result<u64, PhoneError> {
        let state = self
            .locks
            .get_mut(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        state.control_epoch += 1;
        state.allow_control = false;
        state.paused = true;
        state.owner = None;
        state.expires_at_ms = None;
        let epoch = state.control_epoch;
        self.expires_at.remove(device_id);
        Ok(epoch)
    }

    pub fn resume(&mut self, device_id: &str) -> Result<u64, PhoneError> {
        let state = self
            .locks
            .get_mut(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        state.control_epoch += 1;
        state.paused = false;
        Ok(state.control_epoch)
    }

    pub fn emergency_stop_all(&mut self) -> usize {
        for state in self.locks.values_mut() {
            state.control_epoch += 1;
            state.allow_control = false;
            state.paused = true;
            state.owner = None;
            state.expires_at_ms = None;
        }
        self.expires_at.clear();
        self.locks.len()
    }

    pub fn validate_epoch_detailed(
        &self,
        device_id: &str,
        expected_epoch: u64,
    ) -> Result<(), ControlLockDenied> {
        let state = self
            .locks
            .get(device_id)
            .ok_or_else(|| ControlLockDenied::DeviceNotFound {
                device_id: device_id.to_owned(),
            })?;
        if state.paused {
            return Err(ControlLockDenied::Paused {
                device_id: device_id.to_owned(),
            });
        }
        if !state.allow_control || self.is_expired(device_id) {
            return Err(ControlLockDenied::ReadOnly {
                device_id: device_id.to_owned(),
            });
        }
        if state.control_epoch != expected_epoch {
            return Err(ControlLockDenied::StaleControlEpoch {
                device_id: device_id.to_owned(),
                expected: expected_epoch,
                current: state.control_epoch,
            });
        }
        Ok(())
    }

    pub fn validate_epoch(&self, device_id: &str, expected_epoch: u64) -> Result<(), PhoneError> {
        self.validate_epoch_detailed(device_id, expected_epoch)
            .map_err(PhoneError::from)
    }

    pub fn get(&self, device_id: &str) -> Option<&ControlLockState> {
        self.locks.get(device_id)
    }

    pub fn any_paused(&self) -> bool {
        self.locks.values().any(|state| state.paused)
    }

    pub fn device_ids(&self) -> Vec<String> {
        self.locks.keys().cloned().collect()
    }
}

// ---------------------------------------------------------------------------
// Privacy Curtain Gate
// ---------------------------------------------------------------------------

/// Shared Privacy Curtain Gate blocking outbound frames and mutations globally or per device.
///
/// Every transition (global, observation or hold; raise or clear) runs under one transition
/// lock and bumps `security_epoch` inside it, and [`PrivacyCurtainGate::snapshot`] reads state
/// and epoch under the same lock. Two snapshots with the same epoch therefore prove that no
/// transition happened in between, even one that raised and cleared again (ABA).
#[derive(Debug, Default)]
pub struct PrivacyCurtainGate {
    global: AtomicBool,
    observation_devices: Mutex<BTreeSet<String>>,
    manual_holds: Mutex<BTreeMap<String, usize>>,
    security_epoch: AtomicU64,
    transitions: Mutex<()>,
}

/// Curtain state and transition epoch for one device, read atomically with respect to every
/// transition (see [`PrivacyCurtainGate::snapshot`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurtainSnapshot {
    pub active: bool,
    pub epoch: u64,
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
        self.gate.security_epoch.fetch_add(1, Ordering::SeqCst);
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
        self.security_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Monotonic counter of curtain transitions. Compare epochs from [`Self::snapshot`]; a bare
    /// read here is not atomic with the curtain state.
    pub fn security_epoch(&self) -> u64 {
        self.security_epoch.load(Ordering::SeqCst)
    }

    /// Reads whether the curtain is active for `device_id` together with the transition epoch,
    /// atomically with respect to every transition. A caller that releases pixels captured
    /// between two snapshots must require both to be inactive with equal epochs; the second
    /// snapshot is the linearization point of that release.
    pub fn snapshot(&self, device_id: &str) -> CurtainSnapshot {
        let _transition = self.lock_transitions();
        CurtainSnapshot {
            active: self.is_active(device_id),
            epoch: self.security_epoch.load(Ordering::SeqCst),
        }
    }

    pub fn is_global_curtain(&self) -> bool {
        self.global.load(Ordering::SeqCst)
    }

    pub fn set_observation_curtain(&self, device_id: &str, active: bool) {
        let _transition = self.lock_transitions();
        let mut devices = self
            .observation_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if active {
            devices.insert(device_id.to_owned());
        } else {
            devices.remove(device_id);
        }
        drop(devices);
        self.security_epoch.fetch_add(1, Ordering::SeqCst);
    }

    pub fn set_device_curtain(&self, device_id: &str, active: bool) {
        self.set_observation_curtain(device_id, active);
    }

    pub fn acquire_device_hold(self: &Arc<Self>, device_id: &str) -> PrivacyCurtainHold {
        let _transition = self.lock_transitions();
        let mut holds = self.manual_holds.lock().unwrap_or_else(|e| e.into_inner());
        let count = holds.entry(device_id.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
        drop(holds);
        self.security_epoch.fetch_add(1, Ordering::SeqCst);
        PrivacyCurtainHold {
            gate: Arc::clone(self),
            device_id: device_id.to_owned(),
        }
    }

    pub fn active_hold_count(&self, device_id: &str) -> usize {
        let holds = self.manual_holds.lock().unwrap_or_else(|e| e.into_inner());
        holds.get(device_id).copied().unwrap_or(0)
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
            if devices.contains(device_id) {
                return true;
            }
        }
        let holds = self.manual_holds.lock().unwrap_or_else(|e| e.into_inner());
        holds.get(device_id).copied().unwrap_or(0) > 0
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

/// Default Tier-A sensitive mobile bundle denylist (password managers, Apple Passwords,
/// Passbook/Wallet, Keychain, AuthKit/LocalAuthentication prompts, authenticators, and
/// mobile wallets). General system settings (`com.apple.Preferences`) stay allowed.
pub const DEFAULT_SENSITIVE_PHONE_BUNDLES: &[&str] = &[
    "com.1password.1password",
    "com.agilebits.onepassword-ios",
    "com.agilebits.onepassword7",
    "com.apple.authkitui",
    "com.apple.coreauthui",
    "com.apple.keychainaccess",
    "com.apple.localauthentication",
    "com.apple.localauthenticationui",
    "com.apple.passbook",
    "com.apple.passwords",
    "com.apple.securityagent",
    "com.apple.wallet",
    "com.authy.authy",
    "com.azure.authenticator",
    "com.bitwarden.authenticator",
    "com.bitwarden.desktop",
    "com.dashlane.dashlane",
    "com.dashlane.dashlanephonefinal",
    "com.duosecurity.duomobile",
    "com.google.android.apps.authenticator2",
    "com.google.android.apps.walletnfcrel",
    "com.google.authenticator",
    "com.keepersecurity.keeper",
    "com.keepassdroid",
    "com.lastpass.ilastpass",
    "com.lastpass.lpandroid",
    "com.microsoft.authenticator",
    "com.nordsec.nordpass",
    "com.okta.android.auth",
    "com.okta.okta-verify",
    "com.samsung.android.spay",
    "com.x8bit.bitwarden",
    "in.sinew.walletx",
    "me.proton.pass",
    "org.keepassxc.keepassxc",
    "proton.android.pass",
];

/// Prefix patterns matched case-insensitively by [`DenylistPolicyGuard::default_sensitive`].
pub const DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES: &[&str] = &[
    "com.1password.",
    "com.agilebits.onepassword",
    "com.bitwarden.",
    "me.proton.pass.",
];

/// Tier-A fail-closed sensitive-app policy guard for Phone Use.
///
/// Refuses mutations — and, when `block_read_on_denied` is true, observations — whenever the
/// foreground app matches a hard-denied bundle ID or prefix, delegating all other apps to
/// [`NeutralPolicyGuard`].
#[derive(Debug, Clone)]
pub struct DenylistPolicyGuard {
    denied_bundles: BTreeSet<String>,
    denied_prefixes: Vec<String>,
    block_read_on_denied: bool,
    fail_closed_on_unknown: bool,
}

impl DenylistPolicyGuard {
    /// Builds the default sensitive-app denylist (`block_read_on_denied = true`,
    /// `fail_closed_on_unknown = true` for mutating calls).
    pub fn default_sensitive() -> Self {
        Self {
            denied_bundles: DEFAULT_SENSITIVE_PHONE_BUNDLES
                .iter()
                .map(|b| (*b).to_owned())
                .collect(),
            denied_prefixes: DEFAULT_SENSITIVE_PHONE_BUNDLE_PREFIXES
                .iter()
                .map(|p| (*p).to_owned())
                .collect(),
            block_read_on_denied: true,
            fail_closed_on_unknown: true,
        }
    }

    /// Returns `true` when `bundle_id` matches a hard-denied sensitive app (case-insensitive).
    pub fn is_denied(&self, bundle_id: &str) -> bool {
        let norm = bundle_id.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return false;
        }
        self.denied_bundles.contains(&norm)
            || self
                .denied_prefixes
                .iter()
                .any(|prefix| norm.starts_with(prefix))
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

// ---------------------------------------------------------------------------
// Scoped in-memory secret vault & provider
// ---------------------------------------------------------------------------

/// Strict scope policy enforced before any secret bytes are resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretScopePolicy {
    pub allowed_bundles: Vec<String>,
    pub allowed_fields: Vec<String>,
    pub require_foreground: bool,
}

impl SecretScopePolicy {
    pub fn for_bundles(bundles: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            allowed_bundles: bundles.into_iter().map(Into::into).collect(),
            allowed_fields: Vec::new(),
            require_foreground: true,
        }
    }

    pub fn with_allowed_fields(
        mut self,
        fields: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.allowed_fields = fields.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_require_foreground(mut self, require_foreground: bool) -> Self {
        self.require_foreground = require_foreground;
        self
    }

    pub fn validate(
        &self,
        handle: &SecretHandle,
        scope: &SecretAccessScope,
    ) -> Result<(), PhoneError> {
        let fg = scope
            .foreground_bundle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if self.require_foreground && fg.is_none() {
            return Err(PhoneError::SecretScopeMismatch {
                handle: handle.as_str().to_owned(),
                bundle: "<missing_foreground>".to_owned(),
            });
        }
        if self.allowed_bundles.is_empty() {
            return Err(PhoneError::SecretScopeMismatch {
                handle: handle.as_str().to_owned(),
                bundle: fg.unwrap_or("<unknown>").to_owned(),
            });
        }
        let bundle_allowed = match fg {
            Some(bundle) => self
                .allowed_bundles
                .iter()
                .any(|allowed| allowed == bundle || allowed == "*"),
            None => self.allowed_bundles.iter().any(|allowed| allowed == "*"),
        };
        if !bundle_allowed {
            return Err(PhoneError::SecretScopeMismatch {
                handle: handle.as_str().to_owned(),
                bundle: fg.unwrap_or("<unknown>").to_owned(),
            });
        }
        if !self.allowed_fields.is_empty() {
            let field = scope
                .target_field
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let field_allowed = field.is_some_and(|f| {
                self.allowed_fields
                    .iter()
                    .any(|allowed| allowed == f || allowed == "*")
            });
            if !field_allowed {
                return Err(PhoneError::SecretScopeMismatch {
                    handle: handle.as_str().to_owned(),
                    bundle: format!(
                        "{} (field:{})",
                        fg.unwrap_or("<unknown>"),
                        field.unwrap_or("<unspecified>")
                    ),
                });
            }
        }
        Ok(())
    }
}

/// Deterministic in-memory zeroizing vault for tests, mock demos, and host embedding.
#[derive(Default)]
pub struct InMemoryVault {
    entries: BTreeMap<String, (SecretHandle, SecretScopePolicy, String, SecretValue)>,
}

impl fmt::Debug for InMemoryVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let aliases: Vec<&str> = self.entries.keys().map(String::as_str).collect();
        f.debug_struct("InMemoryVault")
            .field("aliases", &aliases)
            .finish()
    }
}

impl InMemoryVault {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_default_mock_passcode() -> Self {
        let mut vault = Self::new();
        let handle = SecretHandle::new("iphone.passcode").expect("static handle is valid");
        vault.insert(
            handle,
            SecretScopePolicy::for_bundles(["com.apple.springboard"]),
            "Mock device lockscreen passcode",
            "000000",
        );
        vault
    }

    pub fn insert(
        &mut self,
        handle: SecretHandle,
        scope: SecretScopePolicy,
        description: impl Into<String>,
        raw_secret: impl Into<String>,
    ) {
        let key = handle.as_str().to_owned();
        self.entries.insert(
            key,
            (
                handle,
                scope,
                description.into(),
                SecretValue::new(raw_secret.into()),
            ),
        );
    }
}

#[async_trait]
impl SecretProvider for InMemoryVault {
    fn provider_id(&self) -> &'static str {
        "in_memory_vault"
    }

    async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError> {
        Ok(self
            .entries
            .values()
            .map(|(handle, scope, desc, _)| SecretAliasMeta {
                handle: handle.clone(),
                allowed_bundles: scope.allowed_bundles.clone(),
                description: desc.clone(),
            })
            .collect())
    }

    async fn resolve(
        &self,
        handle: &SecretHandle,
        scope: &SecretAccessScope,
    ) -> Result<SecretValue, PhoneError> {
        let (_, policy, _, val) = self
            .entries
            .get(handle.as_str())
            .ok_or_else(|| PhoneError::SecretNotFound(handle.as_str().to_owned()))?;
        policy.validate(handle, scope)?;
        Ok(SecretValue::new(val.expose_for_driver().to_owned()))
    }
}

/// In-memory zeroizing [`SecretProvider`] backed by [`InMemoryVault`].
#[derive(Default, Debug)]
pub struct InMemorySecretProvider {
    vault: InMemoryVault,
}

impl InMemorySecretProvider {
    pub fn new() -> Self {
        Self {
            vault: InMemoryVault::new(),
        }
    }

    pub fn with_default_mock_passcode() -> Self {
        Self {
            vault: InMemoryVault::with_default_mock_passcode(),
        }
    }

    pub fn insert(
        &mut self,
        handle: SecretHandle,
        allowed_bundles: Vec<String>,
        description: impl Into<String>,
        raw_secret: impl Into<String>,
    ) {
        self.vault.insert(
            handle,
            SecretScopePolicy::for_bundles(allowed_bundles),
            description,
            raw_secret,
        );
    }

    pub fn insert_scoped(
        &mut self,
        handle: SecretHandle,
        scope: SecretScopePolicy,
        description: impl Into<String>,
        raw_secret: impl Into<String>,
    ) {
        self.vault.insert(handle, scope, description, raw_secret);
    }
}

#[async_trait]
impl SecretProvider for InMemorySecretProvider {
    fn provider_id(&self) -> &'static str {
        self.vault.provider_id()
    }

    async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError> {
        self.vault.list_aliases().await
    }

    async fn resolve(
        &self,
        handle: &SecretHandle,
        scope: &SecretAccessScope,
    ) -> Result<SecretValue, PhoneError> {
        self.vault.resolve(handle, scope).await
    }
}

// ---------------------------------------------------------------------------
// Host-owned wait_auth challenge controller
// ---------------------------------------------------------------------------

pub const DEFAULT_TOP_MASK_RATIO: f32 = 0.25;
pub const DEFAULT_WAIT_AUTH_TIMEOUT_MS: u64 = 120_000;
const MAX_CONSUMED_HISTORY: usize = 64;
static CHALLENGE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// One-time host-owned resume token, zeroized on drop and redacted in `Debug`/`Display`.
pub struct ResumeToken(Vec<u8>);

impl ResumeToken {
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    pub fn sha256_hex(&self) -> String {
        sha256_hex(&self.0)
    }
}

impl Drop for ResumeToken {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(self.0.as_slice());
    }
}

impl fmt::Debug for ResumeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResumeToken([REDACTED])")
    }
}

impl fmt::Display for ResumeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Public metadata describing a pending human authentication handoff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitAuthChallenge {
    pub challenge_id: String,
    pub device_id: String,
    pub intent_digest: String,
    pub reason: String,
    pub issued_at_ms: u64,
    pub timeout_ms: u64,
    pub top_mask_ratio: f32,
    pub require_explicit_resume_token: bool,
}

/// Host-side issuance bundle pairing public challenge metadata with a one-time [`ResumeToken`].
#[derive(Debug)]
pub struct WaitAuthIssue {
    pub challenge: WaitAuthChallenge,
    pub host_resume_token: ResumeToken,
}

/// Structured rejection returned whenever a `resume_wait_auth` attempt fails validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum WaitAuthRejection {
    NoPendingChallenge,
    TokenInvalid,
    TokenAlreadyConsumed,
    IntentDigestMismatch {
        expected: String,
        got: String,
    },
    ChallengeExpired {
        issued_at_ms: u64,
        timeout_ms: u64,
        now_ms: u64,
    },
}

impl WaitAuthRejection {
    pub const fn verdict(&self) -> CommandVerdict {
        CommandVerdict::Refused
    }

    pub const fn effect(&self) -> ActionEffect {
        ActionEffect::NotSent
    }

    pub const fn error_code(&self) -> &'static str {
        match self {
            Self::NoPendingChallenge => "wait_auth_not_pending",
            Self::TokenInvalid => "wait_auth_invalid_token",
            Self::TokenAlreadyConsumed => "wait_auth_token_reused",
            Self::IntentDigestMismatch { .. } => "wait_auth_intent_mismatch",
            Self::ChallengeExpired { .. } => "wait_auth_expired",
        }
    }
}

/// Confirmation returned when a valid one-time [`ResumeToken`] is verified and consumed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitAuthResumed {
    pub challenge_id: String,
    pub intent_digest: String,
    pub resumed_at_ms: u64,
    pub black_frames_skipped: u64,
    pub masked_frames_observed: u64,
}

fn compute_intent_digest(
    device_id: &str,
    foreground_bundle: Option<&str>,
    reason: &str,
    nonce: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"agent-iphone.wait-auth.intent.v1\0");
    hasher.update((device_id.len() as u64).to_le_bytes());
    hasher.update(device_id.as_bytes());
    let bundle = foreground_bundle.unwrap_or("<none>");
    hasher.update((bundle.len() as u64).to_le_bytes());
    hasher.update(bundle.as_bytes());
    hasher.update((reason.len() as u64).to_le_bytes());
    hasher.update(reason.as_bytes());
    hasher.update((nonce.len() as u64).to_le_bytes());
    hasher.update(nonce.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn random_hex_32() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    bytes.fill(0);
    std::hint::black_box(&bytes);
    out
}

/// Per-device controller enforcing one-time host resume tokens and SHA-256 intent binding.
#[derive(Debug, Default)]
pub struct WaitAuthController {
    pending: Option<WaitAuthChallenge>,
    expected_token_sha256: Option<String>,
    consumed_token_hashes: VecDeque<String>,
}

impl WaitAuthController {
    pub fn new() -> Self {
        Self::default()
    }

    /// A challenge past its own `timeout_ms` no longer counts as pending, so a handoff whose host
    /// never came back (a cancelled call that lost its token) cannot block the device forever.
    pub fn is_pending(&self) -> bool {
        self.pending_challenge().is_some()
    }

    pub fn pending_challenge(&self) -> Option<&WaitAuthChallenge> {
        self.pending.as_ref().filter(|challenge| {
            now_epoch_ms().saturating_sub(challenge.issued_at_ms) <= challenge.timeout_ms
        })
    }

    /// Drops the pending challenge `challenge_id` without a resume (timed out or abandoned): its
    /// token is recorded as used, so it can never resume a later challenge. Another challenge, or
    /// none, is left alone and returns `false`.
    pub fn withdraw(&mut self, challenge_id: &str) -> bool {
        if self
            .pending
            .as_ref()
            .is_none_or(|pending| pending.challenge_id != challenge_id)
        {
            return false;
        }
        self.pending = None;
        if let Some(spent) = self.expected_token_sha256.take() {
            if self.consumed_token_hashes.len() >= MAX_CONSUMED_HISTORY {
                self.consumed_token_hashes.pop_front();
            }
            self.consumed_token_hashes.push_back(spent);
        }
        true
    }

    pub fn begin(
        &mut self,
        device_id: &str,
        foreground_bundle: Option<&str>,
        reason: &str,
        timeout_ms: u64,
    ) -> WaitAuthIssue {
        let seq = CHALLENGE_SEQUENCE.fetch_add(1, Ordering::SeqCst);
        let challenge_id = format!("wa_{seq:06}");
        let effective_timeout_ms = if timeout_ms == 0 {
            DEFAULT_WAIT_AUTH_TIMEOUT_MS
        } else {
            timeout_ms
        };
        let nonce_hex = random_hex_32();
        let intent_digest = compute_intent_digest(device_id, foreground_bundle, reason, &nonce_hex);
        let token_str = format!("wrt_{}", random_hex_32());
        let host_resume_token = ResumeToken(token_str.into_bytes());
        let expected_hash = host_resume_token.sha256_hex();

        let challenge = WaitAuthChallenge {
            challenge_id,
            device_id: device_id.to_owned(),
            intent_digest,
            reason: reason.to_owned(),
            issued_at_ms: now_epoch_ms(),
            timeout_ms: effective_timeout_ms,
            top_mask_ratio: DEFAULT_TOP_MASK_RATIO,
            require_explicit_resume_token: true,
        };
        self.expected_token_sha256 = Some(expected_hash);
        self.pending = Some(challenge.clone());
        WaitAuthIssue {
            challenge,
            host_resume_token,
        }
    }

    pub fn verify_and_consume(
        &mut self,
        presented_token: &str,
        presented_intent_digest: &str,
    ) -> Result<WaitAuthResumed, WaitAuthRejection> {
        let now_ms = now_epoch_ms();
        let presented_hash = sha256_hex(presented_token.as_bytes());
        if self
            .consumed_token_hashes
            .iter()
            .any(|consumed| ct_eq(consumed.as_bytes(), presented_hash.as_bytes()))
        {
            return Err(WaitAuthRejection::TokenAlreadyConsumed);
        }
        let Some(challenge) = self.pending.clone() else {
            return Err(WaitAuthRejection::NoPendingChallenge);
        };
        if now_ms.saturating_sub(challenge.issued_at_ms) > challenge.timeout_ms {
            self.pending = None;
            self.expected_token_sha256 = None;
            return Err(WaitAuthRejection::ChallengeExpired {
                issued_at_ms: challenge.issued_at_ms,
                timeout_ms: challenge.timeout_ms,
                now_ms,
            });
        }
        if !ct_eq(
            challenge.intent_digest.as_bytes(),
            presented_intent_digest.as_bytes(),
        ) {
            return Err(WaitAuthRejection::IntentDigestMismatch {
                expected: challenge.intent_digest,
                got: presented_intent_digest.to_owned(),
            });
        }
        let Some(expected_hash) = self.expected_token_sha256.as_ref() else {
            return Err(WaitAuthRejection::NoPendingChallenge);
        };
        if presented_token.is_empty() || !ct_eq(expected_hash.as_bytes(), presented_hash.as_bytes())
        {
            return Err(WaitAuthRejection::TokenInvalid);
        }
        if let Some(consumed) = self.expected_token_sha256.take() {
            if self.consumed_token_hashes.len() >= MAX_CONSUMED_HISTORY {
                self.consumed_token_hashes.pop_front();
            }
            self.consumed_token_hashes.push_back(consumed);
        }
        self.pending = None;
        Ok(WaitAuthResumed {
            challenge_id: challenge.challenge_id,
            intent_digest: challenge.intent_digest,
            resumed_at_ms: now_ms,
            black_frames_skipped: 0,
            masked_frames_observed: 0,
        })
    }
}

// ---------------------------------------------------------------------------
// PixelGuard configuration (forwarded to sidecar / kept for API compatibility)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PixelGuardConfig {
    pub top_region_ratio: f32,
    pub privacy_curtain_luma_max: u8,
    pub privacy_curtain_dark_ratio: f32,
    pub privacy_curtain_uniform_variance_max: f32,
    pub incoming_call_pill_ratio_min: f32,
    pub banner_contrast_delta_min: f32,
    pub banner_edge_coverage_min: f32,
}

impl Default for PixelGuardConfig {
    fn default() -> Self {
        Self {
            top_region_ratio: 0.18,
            privacy_curtain_luma_max: 14,
            privacy_curtain_dark_ratio: 0.95,
            privacy_curtain_uniform_variance_max: 4.0,
            incoming_call_pill_ratio_min: 0.0025,
            banner_contrast_delta_min: 35.0,
            banner_edge_coverage_min: 0.55,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PixelGuard {
    pub config: PixelGuardConfig,
}

impl PixelGuard {
    pub fn new(config: PixelGuardConfig) -> Self {
        Self { config }
    }
}
