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

mod auth;
mod control;
mod goat_links;
mod pause_fence;
mod policy;
mod surface_cause;
mod surface_leak;
mod toggles;
mod vault;

pub use auth::*;
pub use control::*;
pub use goat_links::GOAT_APP_LINKS;
pub(crate) use goat_links::{
    goat_link_apps, goat_link_receipt, is_goat_link_rest, takes_goat_link,
};
pub use pause_fence::PauseFence;
pub use policy::*;
pub(crate) use surface_cause::{
    FOREGROUND_MISMATCH_KEY, cause_of, malformed_field, security_finding_cause, window_gap,
};
pub use surface_cause::{SurfaceCause, surface_cause, surface_field};
pub use surface_leak::{
    SensitiveSurfaceLeak, detail_has_attested_surface_metadata, detect_sensitive_surface_leak,
};
pub(crate) use surface_leak::{
    detect_sensitive_surface_leak_excluding_unattested, reports_device_locked,
};
pub use toggles::{
    ALLOW_FLAG_SECURE_ARG, ALLOW_SENSITIVE_APPS_ARG, PhoneGuardToggles, relax_flag_secure,
};
pub use vault::*;
