//! Offline trust: end-to-end encrypted store-and-forward between this host and its paired phones
//! while either side is offline (Part 9 slice P9-2).
//!
//! Two directions share one envelope format (version 3, [`envelope`]):
//!
//! - **Downlink** (host to phone): ephemeral P-256 ECDH against the phone's static P-256 key (the same
//!   key type the sleep-ingress v2 queue holds), HKDF-SHA256 and AES-256-GCM, signed with the host's
//!   Ed25519 key.
//! - **Uplink** (phone to host, approvals): AES-256-GCM under a per-message key derived with
//!   HKDF-SHA256 from a 32-byte uplink key, signed with the phone's Ed25519 key. The host issues that
//!   uplink key to the phone inside a downlink envelope ([`EnvelopeKind::UplinkKeyGrant`]), so it only
//!   ever crosses the wire end-to-end encrypted. The host keeps it sealed under a data key (DEK) held
//!   by the caller's secret store. Static-key ECDH on the host would need a crate this workspace does
//!   not carry, so the uplink rides a host-issued key instead.
//!
//! Every envelope binds its header (version, kind, device id, host node id, request id, sequence,
//! issue and expiry times, key epoch) into the AEAD associated data and the signature.
//!
//! [`OfflineTrustStore`] keeps both queues in one SQLite database in WAL mode
//! (`<data dir>/mesh/offline-trust.sqlite`): at most 256 entries per device and direction, 64 KiB per
//! payload, an explicit expiry per entry, and a `lease -> apply -> ack` cycle. Approvals pass a
//! first-reply-wins arbiter, so a duplicated or replayed approval never runs twice. A revoked phone or a
//! lost DEK fails closed: the device's queue and keys are wiped and a durable tombstone refuses every
//! envelope sealed before it.

mod arbiter;
pub mod envelope;
mod queue;
mod store;
mod tombstone;

pub use arbiter::ApprovalOutcome;
pub use envelope::{
    EnvelopeHeader, EnvelopeKind, EnvelopeSigner, MAX_ENVELOPE_TTL_MS, MAX_ID_LEN,
    MAX_PAYLOAD_BYTES, OpenedEnvelope, UPLINK_KEY_LEN,
};
pub use queue::{Direction, Lease, LeasedEntry};
pub use store::{AcceptedUplink, Dek, Limits, OfflineTrustStore, QueuedEnvelope};
pub use tombstone::{
    PENDING_REVOCATIONS_FILE, PHONE_LIST_PENDING_FILE, Tombstone, TombstoneReason,
    clear_phone_list_pending, mark_phone_list_pending, phone_list_pending_ids, revoke_devices,
    revoke_for_phone_list,
};

use std::path::{Path, PathBuf};

/// Hard cap on queued entries per device and direction.
pub const MAX_QUEUE_ENTRIES: usize = 256;
/// The database file inside `<data dir>/mesh/`.
pub const OFFLINE_TRUST_DB: &str = "offline-trust.sqlite";

/// `<data dir>/mesh/offline-trust.sqlite`.
pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("mesh").join(OFFLINE_TRUST_DB)
}

/// What a lost or unusable data key wiped before the store refused to open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyLossReport {
    /// Queue entries deleted (both directions).
    pub wiped_entries: usize,
    /// Devices that got a `key_lost` tombstone (their old key epochs are refused from now on).
    pub tombstoned_devices: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum OfflineTrustError {
    #[error("malformed offline envelope: {0}")]
    Malformed(&'static str),
    #[error("offline payload exceeds {max} bytes")]
    PayloadTooLarge { max: usize },
    #[error("the offline envelope signer is not trusted or its signature does not verify")]
    Untrusted,
    #[error("the offline envelope failed authenticated decryption")]
    Tampered,
    #[error("the offline envelope is addressed to another device or host")]
    Misaddressed,
    #[error("the offline envelope expired")]
    Expired,
    #[error("the offline envelope was already accepted")]
    Replay,
    #[error("the offline queue for this device is full ({max} entries)")]
    QueueFull { max: usize },
    #[error("device {0} is revoked")]
    Revoked(String),
    #[error("the offline envelope uses a key epoch that is no longer valid")]
    StaleKey,
    #[error("no uplink key was issued for this device")]
    NoUplinkKey,
    #[error(
        "the offline data key was lost: {} entries wiped, {} devices tombstoned",
        .0.wiped_entries,
        .0.tombstoned_devices.len()
    )]
    SealedKeyLost(KeyLossReport),
    #[error("offline lease token is unknown or expired")]
    UnknownLease,
    #[error("offline crypto failure")]
    Crypto,
    #[error("offline store: {0}")]
    Store(#[from] rusqlite::Error),
    #[error("offline store io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, OfflineTrustError>;

/// Milliseconds as SQLite's INTEGER (values past i64 are refused rather than wrapped).
pub(crate) fn sql_i64(v: u64) -> Result<i64> {
    i64::try_from(v).map_err(|_| OfflineTrustError::Malformed("time or sequence out of range"))
}

pub(crate) fn sql_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

#[cfg(test)]
mod envelope_tests;
#[cfg(test)]
mod interop_tests;
#[cfg(test)]
mod store_tests;
