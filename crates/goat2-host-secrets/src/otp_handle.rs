//! Opaque `[otp-handle:<id>]` verification code tokens with snapshot-pinned approval
//! and strict originating-origin verification.
//!
//! Security invariants:
//! - Plaintext OTP bytes live strictly in memory inside [ZeroizingString] and are zeroized on drop.
//! - Handles, approvals, receipts, logs, `Debug`, and `Display` NEVER echo plaintext OTP bytes.
//! - Consumption requires an explicit snapshot-pinned approval bound to the originating sign-in
//!   origin and rejects cross-site reuse.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::ThreadId;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::time::Instant;

use crate::requests::{LoginDelivery, SecretValue, ZeroizingString, normalize_secret_origin};

const OTP_HANDLE_PREFIX: &str = "[otp-handle:";
const OTP_HANDLE_SUFFIX: &str = "]";
const OTP_ID_BYTES: usize = 16;
const MAX_OTP_HANDLES: usize = 512;
const MAX_OTP_CODE_BYTES: usize = 64;

/// Opaque verification code handle formatted as `[otp-handle:<32 lowercase hex>]`.
/// Never carries plaintext OTP bytes.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OtpHandle(String);

impl OtpHandle {
    /// Parses a candidate token strictly matching `[otp-handle:<32 lowercase hex>]`.
    pub fn parse(raw: &str) -> Option<Self> {
        let inner = raw
            .strip_prefix(OTP_HANDLE_PREFIX)?
            .strip_suffix(OTP_HANDLE_SUFFIX)?;
        if inner.len() != OTP_ID_BYTES * 2
            || !inner
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return None;
        }
        Some(Self(raw.to_owned()))
    }

    /// Returns true if `raw` begins with the opaque OTP handle prefix.
    pub fn has_handle_prefix(raw: &str) -> bool {
        raw.starts_with(OTP_HANDLE_PREFIX)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for OtpHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Display for OtpHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Snapshot identity pinning an explicit OTP approval to a specific tab snapshot and origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OtpSnapshotPin {
    pub snapshot_id: String,
    pub origin: String,
    pub tab_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_generation: Option<u64>,
}

/// Non-secret receipt returned when a snapshot-pinned OTP approval is recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OtpApprovalReceipt {
    pub handle: OtpHandle,
    pub snapshot_id: String,
    pub origin: String,
    pub tab_id: String,
    pub approved: bool,
}

/// Fixed-message errors for opaque OTP handles. Never quotes verification code bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum OtpHandleError {
    #[error("Originating sign-in origin must be a valid http(s) origin.")]
    InvalidOrigin,
    #[error("Verification code cannot be empty or exceed safe length bounds.")]
    InvalidCode,
    #[error("Opaque OTP handle is malformed.")]
    InvalidHandle,
    #[error("Opaque OTP handle was already used or does not exist.")]
    HandleUnavailable,
    #[error("Opaque OTP handle has expired.")]
    HandleExpired,
    #[error("Explicit snapshot-pinned approval is required before filling this OTP handle.")]
    ApprovalRequired,
    #[error("Target tab snapshot does not match the approved OTP snapshot pin.")]
    SnapshotMismatch,
    #[error(
        "Target tab origin does not match the originating sign-in origin; cross-site OTP reuse is refused."
    )]
    CrossSiteOriginMismatch,
    #[error("Opaque OTP handle is currently in flight.")]
    InFlight,
    #[error("Could not mint a secure opaque OTP handle.")]
    RngFailed,
}

impl OtpHandleError {
    /// Wire-safe refusal code.
    pub fn wire_code(self) -> &'static str {
        match self {
            Self::InvalidOrigin => "origin_required",
            Self::InvalidCode | Self::InvalidHandle => "invalid_argument",
            Self::HandleUnavailable | Self::HandleExpired | Self::InFlight => {
                "credential_unavailable"
            }
            Self::ApprovalRequired => "otp_approval_required",
            Self::SnapshotMismatch => "stale_generation",
            Self::CrossSiteOriginMismatch => "origin_mismatch",
            Self::RngFailed => "credential_unavailable",
        }
    }
}

/// Result error from consuming an [OtpHandle]: either a handle policy error or a fill error.
/// `Debug` redacts the fill error so it can never echo OTP bytes.
pub enum OtpUseError<E> {
    Handle(OtpHandleError),
    Fill(E),
}

impl<E> std::fmt::Debug for OtpUseError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Handle(err) => f.debug_tuple("Handle").field(err).finish(),
            Self::Fill(_) => f.write_str("Fill(<redacted>)"),
        }
    }
}

impl<E> From<OtpHandleError> for OtpUseError<E> {
    fn from(err: OtpHandleError) -> Self {
        Self::Handle(err)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ApprovedPin {
    snapshot_id: String,
    origin: String,
    tab_id: String,
    frame_id: Option<String>,
    surface_generation: Option<u64>,
}

struct StoredOtpEntry {
    thread_id: String,
    originating_origin: String,
    code: ZeroizingString,
    expires_at: Instant,
    approval: Option<ApprovedPin>,
    in_flight: bool,
}

impl StoredOtpEntry {
    fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }
}

/// In-memory store for opaque `[otp-handle:<id>]` tokens.
/// Never writes plaintext verification codes to disk, logs, or transcripts.
#[derive(Default)]
pub struct OtpHandleStore {
    entries: Arc<Mutex<HashMap<String, StoredOtpEntry>>>,
}

impl std::fmt::Debug for OtpHandleStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.entries.lock().map_or(0, |m| m.len());
        f.debug_struct("OtpHandleStore")
            .field("active_handles", &count)
            .finish()
    }
}

fn mint_handle_token() -> Result<OtpHandle, OtpHandleError> {
    let mut raw = [0u8; OTP_ID_BYTES];
    SystemRandom::new()
        .fill(&mut raw)
        .map_err(|_| OtpHandleError::RngFailed)?;
    let mut hex = String::with_capacity(OTP_ID_BYTES * 2);
    for byte in raw {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(OtpHandle(format!(
        "{OTP_HANDLE_PREFIX}{hex}{OTP_HANDLE_SUFFIX}"
    )))
}

fn canonical_pin(pin: &OtpSnapshotPin) -> Result<ApprovedPin, OtpHandleError> {
    let origin = normalize_secret_origin(&pin.origin).ok_or(OtpHandleError::InvalidOrigin)?;
    let snapshot_id = pin.snapshot_id.trim();
    let tab_id = pin.tab_id.trim();
    if snapshot_id.is_empty() || tab_id.is_empty() {
        return Err(OtpHandleError::SnapshotMismatch);
    }
    Ok(ApprovedPin {
        snapshot_id: snapshot_id.to_owned(),
        origin,
        tab_id: tab_id.to_owned(),
        frame_id: pin.frame_id.clone(),
        surface_generation: pin.surface_generation,
    })
}

impl OtpHandleStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn sweep_locked(entries: &mut HashMap<String, StoredOtpEntry>, now: Instant) {
        entries.retain(|_, entry| !entry.is_expired(now));
    }

    /// Issues an opaque `[otp-handle:<id>]` bound to `thread_id` and `originating_origin`.
    pub fn issue(
        &self,
        thread_id: &ThreadId,
        originating_origin: &str,
        code: SecretValue,
        ttl: Duration,
    ) -> Result<OtpHandle, OtpHandleError> {
        let canonical_origin =
            normalize_secret_origin(originating_origin).ok_or(OtpHandleError::InvalidOrigin)?;
        let raw_code = code.expose().trim();
        if raw_code.is_empty() || raw_code.len() > MAX_OTP_CODE_BYTES || ttl.is_zero() {
            return Err(OtpHandleError::InvalidCode);
        }
        let handle = mint_handle_token()?;
        let now = Instant::now();
        let entry = StoredOtpEntry {
            thread_id: thread_id.as_str().to_owned(),
            originating_origin: canonical_origin,
            code: ZeroizingString::new(raw_code),
            expires_at: now + ttl,
            approval: None,
            in_flight: false,
        };
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        Self::sweep_locked(&mut entries, now);
        if entries.len() >= MAX_OTP_HANDLES {
            if let Some(oldest_key) = entries
                .iter()
                .filter(|(_, e)| !e.in_flight)
                .min_by_key(|(_, e)| e.expires_at)
                .map(|(k, _)| k.clone())
            {
                entries.remove(&oldest_key);
            } else {
                return Err(OtpHandleError::HandleUnavailable);
            }
        }
        entries.insert(handle.as_str().to_owned(), entry);
        // Wipes the code also when nobody asks for it any more.
        let store = Arc::downgrade(&self.entries);
        crate::store::later(ttl, move || {
            if let Some(store) = store.upgrade() {
                let mut entries = store.lock().unwrap_or_else(|p| p.into_inner());
                Self::sweep_locked(&mut entries, Instant::now());
            }
        });
        Ok(handle)
    }

    /// Records an explicit snapshot-pinned approval accepting `handle` for the originating sign-in origin.
    /// Rejects cross-site approval attempts without echoing plaintext OTP bytes.
    pub fn approve(
        &self,
        handle: &OtpHandle,
        thread_id: &ThreadId,
        pin: &OtpSnapshotPin,
    ) -> Result<OtpApprovalReceipt, OtpHandleError> {
        let Some(parsed) = OtpHandle::parse(handle.as_str()) else {
            return Err(OtpHandleError::InvalidHandle);
        };
        let approved_pin = canonical_pin(pin)?;
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        Self::sweep_locked(&mut entries, now);
        let Some(entry) = entries.get_mut(parsed.as_str()) else {
            return Err(OtpHandleError::HandleUnavailable);
        };
        if entry.thread_id != thread_id.as_str() {
            return Err(OtpHandleError::HandleUnavailable);
        }
        if entry.is_expired(now) {
            entries.remove(parsed.as_str());
            return Err(OtpHandleError::HandleExpired);
        }
        if entry.in_flight {
            return Err(OtpHandleError::InFlight);
        }
        if approved_pin.origin != entry.originating_origin {
            return Err(OtpHandleError::CrossSiteOriginMismatch);
        }
        let receipt = OtpApprovalReceipt {
            handle: parsed,
            snapshot_id: approved_pin.snapshot_id.clone(),
            origin: approved_pin.origin.clone(),
            tab_id: approved_pin.tab_id.clone(),
            approved: true,
        };
        entry.approval = Some(approved_pin);
        Ok(receipt)
    }

    /// Verifies snapshot-pinned approval and originating sign-in origin, then reserves the handle
    /// and yields the zeroizing OTP bytes to the caller.
    fn reserve_for_fill(
        &self,
        handle: &OtpHandle,
        thread_id: &ThreadId,
        live_origin: &str,
        live_pin: &OtpSnapshotPin,
    ) -> Result<(String, SecretValue), OtpHandleError> {
        let Some(parsed) = OtpHandle::parse(handle.as_str()) else {
            return Err(OtpHandleError::InvalidHandle);
        };
        let canonical_live =
            normalize_secret_origin(live_origin).ok_or(OtpHandleError::InvalidOrigin)?;
        let candidate_pin = canonical_pin(live_pin)?;
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        Self::sweep_locked(&mut entries, now);
        let Some(entry) = entries.get_mut(parsed.as_str()) else {
            return Err(OtpHandleError::HandleUnavailable);
        };
        if entry.thread_id != thread_id.as_str() {
            return Err(OtpHandleError::HandleUnavailable);
        }
        if entry.is_expired(now) {
            entries.remove(parsed.as_str());
            return Err(OtpHandleError::HandleExpired);
        }
        if entry.in_flight {
            return Err(OtpHandleError::InFlight);
        }
        let Some(approved) = entry.approval.as_ref() else {
            return Err(OtpHandleError::ApprovalRequired);
        };
        // Reject any cross-site reuse before releasing any OTP bytes.
        if canonical_live != entry.originating_origin || canonical_live != approved.origin {
            return Err(OtpHandleError::CrossSiteOriginMismatch);
        }
        if candidate_pin != *approved {
            return Err(OtpHandleError::SnapshotMismatch);
        }
        entry.in_flight = true;
        Ok((
            parsed.as_str().to_owned(),
            SecretValue::new(entry.code.as_str()),
        ))
    }

    fn settle_reservation(&self, key: &str, delivery: Option<LoginDelivery>) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        match delivery {
            Some(LoginDelivery::None) => {
                if let Some(entry) = entries.get_mut(key) {
                    entry.in_flight = false;
                }
            }
            // Any delivered, partial, uncertain, or dropped/errored fill spends the handle (fail closed).
            _ => {
                entries.remove(key);
            }
        }
    }

    /// Synchronous consume-and-fill helper.
    pub fn consume_for_fill<F, E>(
        &self,
        handle: &OtpHandle,
        thread_id: &ThreadId,
        live_origin: &str,
        live_pin: &OtpSnapshotPin,
        fill: F,
    ) -> Result<LoginDelivery, OtpUseError<E>>
    where
        F: FnOnce(SecretValue) -> Result<LoginDelivery, E>,
    {
        let (key, code) = self.reserve_for_fill(handle, thread_id, live_origin, live_pin)?;
        match fill(code) {
            Ok(delivery) => {
                self.settle_reservation(&key, Some(delivery));
                Ok(delivery)
            }
            Err(err) => {
                self.settle_reservation(&key, None);
                Err(OtpUseError::Fill(err))
            }
        }
    }

    /// Asynchronous consume-and-fill helper with drop-safe spend-on-cancel reservation guard.
    pub async fn consume_for_fill_async<F, Fut, E>(
        &self,
        handle: &OtpHandle,
        thread_id: &ThreadId,
        live_origin: &str,
        live_pin: &OtpSnapshotPin,
        fill: F,
    ) -> Result<LoginDelivery, OtpUseError<E>>
    where
        F: FnOnce(SecretValue) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        struct InFlightGuard<'a> {
            store: &'a OtpHandleStore,
            key: String,
            settled: bool,
        }
        impl Drop for InFlightGuard<'_> {
            fn drop(&mut self) {
                if !self.settled {
                    self.store.settle_reservation(&self.key, None);
                }
            }
        }

        let (key, code) = self.reserve_for_fill(handle, thread_id, live_origin, live_pin)?;
        let mut guard = InFlightGuard {
            store: self,
            key: key.clone(),
            settled: false,
        };
        let result = fill(code).await;
        guard.settled = true;
        match result {
            Ok(delivery) => {
                self.settle_reservation(&key, Some(delivery));
                Ok(delivery)
            }
            Err(err) => {
                self.settle_reservation(&key, None);
                Err(OtpUseError::Fill(err))
            }
        }
    }

    /// Wipes the code behind `handle`.
    pub(crate) fn discard(&self, handle: &OtpHandle) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        entries.remove(handle.as_str());
    }

    /// Discards all OTP handles issued for `thread_id`.
    pub fn forget_thread(&self, thread_id: &ThreadId) -> usize {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let before = entries.len();
        entries.retain(|_, entry| entry.thread_id != thread_id.as_str());
        before.saturating_sub(entries.len())
    }
}
