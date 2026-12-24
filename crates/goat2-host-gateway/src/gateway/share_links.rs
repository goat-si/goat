//! Signed, time-bounded, revocable, redacted, read-only guest share links.
//!
//! Guest share tokens use an HMAC-SHA256 authenticated envelope (`g2s1.<payload>.<tag>`) bound
//! to a server-side registry entry. Verification is strictly fail-closed: signature validation
//! happens in constant time before any claim JSON is parsed, tokens must be read-only, active
//! within their time window, registered in the host share table, unrevoked, and scoped to the
//! requested thread.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;
use goat2_contracts::{
    GuestShareCreateInput, GuestShareMessage, GuestShareRecord, GuestShareScope,
    GuestShareSnapshotView, GuestShareStatus, ThreadId,
};
use goat2_host_kit::inline_marks::strip_inline_marks;
use goat2_secret_redaction::redact_text;
use hmac::Mac;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use super::store::GatewayStore;
use crate::secrets::approval_values::ApprovalValues;
use crate::secrets::store::SecretStore;

/// Version prefix for signed guest share tokens.
pub const GUEST_SHARE_TOKEN_VERSION: &str = "g2s1";
/// Minimum allowed guest share TTL (60 seconds).
pub const MIN_SHARE_TTL_SECS: u32 = 60;
/// Maximum allowed guest share TTL (7 days).
pub const MAX_SHARE_TTL_SECS: u32 = 7 * 24 * 60 * 60;
/// Maximum permitted clock skew for token `iat_ms` (30 seconds).
pub const MAX_CLOCK_SKEW_MS: u64 = 30_000;
/// Maximum concurrent active guest shares retained by one service instance.
pub const MAX_ACTIVE_SHARES: usize = 4096;
/// Maximum total guest share records (active + revoked) retained in memory per service instance.
pub const MAX_RETAINED_SHARES: usize = MAX_ACTIVE_SHARES * 2;
/// Maximum accepted serialized token byte length.
pub const MAX_TOKEN_BYTES: usize = 4096;
/// Maximum character length for an optional guest share label.
pub const MAX_LABEL_CHARS: usize = 120;

const GUEST_SHARE_DOMAIN_SEPARATOR: &[u8] = b"goat2-guest-share-v1\0";
const GUEST_SHARE_CLAIMS_VERSION: u8 = 1;
const HMAC_SHA256_TAG_LEN: usize = 32;

/// Pluggable wall-clock source returning Unix epoch milliseconds.
pub type ClockFn = Arc<dyn Fn() -> u64 + Send + Sync>;

fn system_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 256-bit HMAC signing key for guest share links. Never rendered in `Debug` output.
#[derive(Clone)]
pub struct GuestShareSigningKey([u8; 32]);

impl Drop for GuestShareSigningKey {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

impl GuestShareSigningKey {
    /// Construct a signing key from 32 raw bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Generate a fresh cryptographically random 256-bit signing key.
    pub fn generate_random() -> Self {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        Self(bytes)
    }

    /// Load or create a persisted 256-bit signing key in a [SecretStore].
    pub fn from_secret_store(store: &dyn SecretStore, name: &str) -> Result<Self, ShareLinkError> {
        let mut raw = store
            .get_or_create_random(name, 32)
            .map_err(|err| ShareLinkError::SecretStore(err.kind()))?;
        let result = <[u8; 32]>::try_from(raw.as_slice())
            .map(Self)
            .map_err(|_| ShareLinkError::InvalidSigningKey);
        for byte in &mut raw {
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        result
    }

    fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for GuestShareSigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GuestShareSigningKey(<redacted>)")
    }
}

/// Opaque signed guest share token. Never rendered in `Debug` output.
#[derive(Clone, PartialEq, Eq)]
pub struct GuestShareToken(String);

impl GuestShareToken {
    /// Borrow the serialized token string for transport to the caller.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume the wrapper and return the serialized token string.
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl From<String> for GuestShareToken {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl fmt::Debug for GuestShareToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GuestShareToken(<redacted>)")
    }
}

/// Value-free error returned by guest share link operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShareLinkError {
    #[error("thread_id must not be empty")]
    InvalidThreadId,
    #[error("share TTL must be between {MIN_SHARE_TTL_SECS} and {MAX_SHARE_TTL_SECS} seconds")]
    InvalidTtl,
    #[error("thread_snapshot share scope requires snapshot_seq")]
    MissingSnapshotSeq,
    #[error("share label exceeds maximum length of {MAX_LABEL_CHARS} characters")]
    InvalidLabel,
    #[error("active guest share capacity reached")]
    CapacityExceeded,
    #[error("share timestamp is outside the safe wire integer range")]
    TimestampOverflow,
    #[error("invalid guest share signing key length")]
    InvalidSigningKey,
    #[error("failed to access secret store ({0})")]
    SecretStore(&'static str),
    #[error("invalid guest share token")]
    InvalidToken,
    #[error("invalid guest share signature")]
    InvalidSignature,
    #[error("guest share has expired")]
    Expired,
    #[error("guest share has been revoked")]
    Revoked,
    #[error("guest share is unknown or no longer active")]
    RevokedOrUnknown,
    #[error("guest share does not match requested thread or scope")]
    ScopeMismatch,
    #[error("guest share not found")]
    NotFound,
    #[error("failed to persist guest share state ({0})")]
    Storage(&'static str),
}

/// Unredacted thread message supplied to [GuestShareService::render_redacted_view].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawShareMessage {
    pub id: String,
    pub role: String,
    pub text: String,
    pub seq: u64,
    pub created_at_ms: u64,
}

/// Verified, immutable guest share authorization derived from a valid token and registry record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedGuestShare {
    pub share_id: String,
    pub thread_id: ThreadId,
    pub scope: GuestShareScope,
    pub snapshot_seq: Option<u64>,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GuestShareClaims {
    v: u8,
    share_id: String,
    thread_id: ThreadId,
    scope: GuestShareScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snapshot_seq: Option<u64>,
    iat_ms: u64,
    exp_ms: u64,
    nonce: String,
    read_only: bool,
}

#[derive(Default)]
struct ShareState {
    shares: HashMap<String, GuestShareRecord>,
}

/// Host-side registry and signer/verifier for read-only guest share links.
pub struct GuestShareService {
    signing_key: GuestShareSigningKey,
    state: Mutex<ShareState>,
    clock: ClockFn,
    approval_values: Arc<ApprovalValues>,
    store: Option<Arc<GatewayStore>>,
}

impl fmt::Debug for GuestShareService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuestShareService")
            .field("signing_key", &self.signing_key)
            .field("has_store", &self.store.is_some())
            .finish_non_exhaustive()
    }
}

impl GuestShareService {
    /// Create a share service backed by the system wall clock.
    pub fn new(signing_key: GuestShareSigningKey) -> Self {
        Self::with_clock(signing_key, Arc::new(system_clock_ms))
    }

    /// Create a share service with a custom deterministic clock (useful in tests).
    pub fn with_clock(signing_key: GuestShareSigningKey, clock: ClockFn) -> Self {
        Self {
            signing_key,
            state: Mutex::new(ShareState::default()),
            clock,
            approval_values: Arc::new(ApprovalValues::default()),
            store: None,
        }
    }

    /// Open a SQLite-backed guest share service using the system wall clock.
    pub fn open_sqlite(
        path: impl AsRef<Path>,
        signing_key: GuestShareSigningKey,
    ) -> Result<Self, ShareLinkError> {
        Self::open_sqlite_with_clock(path, signing_key, Arc::new(system_clock_ms))
    }

    /// Open a SQLite-backed guest share service with a custom deterministic clock.
    pub fn open_sqlite_with_clock(
        path: impl AsRef<Path>,
        signing_key: GuestShareSigningKey,
        clock: ClockFn,
    ) -> Result<Self, ShareLinkError> {
        let store =
            Arc::new(GatewayStore::open(path).map_err(|err| ShareLinkError::Storage(err.kind()))?);
        Self::with_store(signing_key, clock, store)
    }

    /// Create a share service backed by an existing shared [GatewayStore], reloading persisted
    /// share records immediately.
    pub fn with_store(
        signing_key: GuestShareSigningKey,
        clock: ClockFn,
        store: Arc<GatewayStore>,
    ) -> Result<Self, ShareLinkError> {
        let shares = store
            .load_guest_shares()
            .map_err(|err| ShareLinkError::Storage(err.kind()))?;
        Ok(Self {
            signing_key,
            state: Mutex::new(ShareState { shares }),
            clock,
            approval_values: Arc::new(ApprovalValues::default()),
            store: Some(store),
        })
    }

    /// Attach a shared dynamic [ApprovalValues] registry so runtime secret canaries are scrubbed
    /// from rendered guest views and metadata.
    pub fn with_approval_values(mut self, approval_values: Arc<ApprovalValues>) -> Self {
        self.approval_values = approval_values;
        self
    }

    /// Create a share service loading or generating its signing key in a [SecretStore].
    pub fn from_secret_store(
        store: &dyn SecretStore,
        secret_name: &str,
    ) -> Result<Self, ShareLinkError> {
        let key = GuestShareSigningKey::from_secret_store(store, secret_name)?;
        Ok(Self::new(key))
    }

    /// Issue a new signed, time-bounded, read-only guest share link.
    pub fn issue(
        &self,
        input: GuestShareCreateInput,
    ) -> Result<(GuestShareToken, GuestShareRecord), ShareLinkError> {
        if input.thread_id.as_str().trim().is_empty() {
            return Err(ShareLinkError::InvalidThreadId);
        }
        if !(MIN_SHARE_TTL_SECS..=MAX_SHARE_TTL_SECS).contains(&input.ttl_seconds) {
            return Err(ShareLinkError::InvalidTtl);
        }
        if input.scope == GuestShareScope::ThreadSnapshot && input.snapshot_seq.is_none() {
            return Err(ShareLinkError::MissingSnapshotSeq);
        }
        if let Some(seq) = input.snapshot_seq
            && seq > MAX_SAFE_WIRE_INTEGER
        {
            return Err(ShareLinkError::TimestampOverflow);
        }

        let label = match input.label {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else if trimmed.chars().count() > MAX_LABEL_CHARS {
                    return Err(ShareLinkError::InvalidLabel);
                } else {
                    Some(self.redact_guest_text(trimmed))
                }
            }
            None => None,
        };

        let now_ms = (self.clock)();
        let ttl_ms = u64::from(input.ttl_seconds)
            .checked_mul(1000)
            .ok_or(ShareLinkError::TimestampOverflow)?;
        let exp_ms = now_ms
            .checked_add(ttl_ms)
            .ok_or(ShareLinkError::TimestampOverflow)?;
        if now_ms > MAX_SAFE_WIRE_INTEGER || exp_ms > MAX_SAFE_WIRE_INTEGER {
            return Err(ShareLinkError::TimestampOverflow);
        }

        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let active_count = state
            .shares
            .values()
            .filter(|record| {
                now_ms < record.expires_at_ms && record.status == GuestShareStatus::Active
            })
            .count();
        if active_count >= MAX_ACTIVE_SHARES {
            return Err(ShareLinkError::CapacityExceeded);
        }

        // Bound total retained records across repeated issue-and-revoke cycles: evicting oldest
        // revoked records remains fail-closed because `verify` rejects unknown share_ids as
        // RevokedOrUnknown.
        let retained_after_prune = state
            .shares
            .values()
            .filter(|record| now_ms < record.expires_at_ms)
            .count();
        let mut evict_ids = Vec::new();
        if retained_after_prune >= MAX_RETAINED_SHARES {
            let mut revoked_ids: Vec<(u64, String)> = state
                .shares
                .iter()
                .filter(|(_, record)| {
                    now_ms < record.expires_at_ms && record.status == GuestShareStatus::Revoked
                })
                .map(|(id, record)| {
                    (
                        record.revoked_at_ms.unwrap_or(record.created_at_ms),
                        id.clone(),
                    )
                })
                .collect();
            revoked_ids.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            let excess = retained_after_prune + 1 - MAX_RETAINED_SHARES;
            evict_ids.extend(revoked_ids.into_iter().take(excess).map(|(_, id)| id));
        }

        let share_id = generate_share_id();
        let nonce = generate_random_hex_128();

        let claims = GuestShareClaims {
            v: GUEST_SHARE_CLAIMS_VERSION,
            share_id: share_id.clone(),
            thread_id: input.thread_id.clone(),
            scope: input.scope,
            snapshot_seq: input.snapshot_seq,
            iat_ms: now_ms,
            exp_ms,
            nonce,
            read_only: true,
        };

        let token = self.sign_claims(&claims)?;

        let record = GuestShareRecord {
            share_id: share_id.clone(),
            thread_id: input.thread_id,
            scope: input.scope,
            snapshot_seq: input.snapshot_seq,
            status: GuestShareStatus::Active,
            created_at_ms: now_ms,
            expires_at_ms: exp_ms,
            revoked_at_ms: None,
            redacted: true,
            label,
        };

        if let Some(store) = &self.store {
            store
                .persist_guest_share_issue(&record, now_ms, &evict_ids)
                .map_err(|err| ShareLinkError::Storage(err.kind()))?;
        }

        // Prune expired entries; step 4 of `verify` always rejects expired tokens before
        // consulting the registry, so dropping expired records preserves fail-closed semantics.
        state
            .shares
            .retain(|_, existing| now_ms < existing.expires_at_ms);
        for id in &evict_ids {
            state.shares.remove(id);
        }
        state.shares.insert(share_id, record.clone());
        Ok((GuestShareToken(token), record))
    }

    /// Verify a guest share token fail-closed against signature, time window, registry state,
    /// and expected thread scope.
    pub fn verify(
        &self,
        token: &str,
        expected_thread_id: &ThreadId,
    ) -> Result<VerifiedGuestShare, ShareLinkError> {
        let verified = self.verify_token(token)?;
        if verified.thread_id != *expected_thread_id {
            return Err(ShareLinkError::ScopeMismatch);
        }
        Ok(verified)
    }

    /// Authenticate the signed claim and registry before returning its thread identity.
    pub fn verify_token(&self, token: &str) -> Result<VerifiedGuestShare, ShareLinkError> {
        // 1. Strict envelope format & length bounds.
        if token.is_empty()
            || token.len() > MAX_TOKEN_BYTES
            || !token.is_ascii()
            || token.bytes().any(|b| b.is_ascii_whitespace())
        {
            return Err(ShareLinkError::InvalidToken);
        }

        let mut parts = token.split('.');
        let Some(version) = parts.next() else {
            return Err(ShareLinkError::InvalidToken);
        };
        let Some(payload_b64) = parts.next() else {
            return Err(ShareLinkError::InvalidToken);
        };
        let Some(tag_b64) = parts.next() else {
            return Err(ShareLinkError::InvalidToken);
        };
        if parts.next().is_some()
            || version != GUEST_SHARE_TOKEN_VERSION
            || payload_b64.is_empty()
            || tag_b64.is_empty()
        {
            return Err(ShareLinkError::InvalidToken);
        }

        // 2. Constant-time HMAC-SHA256 verification BEFORE parsing any claim JSON.
        let tag_bytes = URL_SAFE_NO_PAD
            .decode(tag_b64)
            .map_err(|_| ShareLinkError::InvalidToken)?;
        if tag_bytes.len() != HMAC_SHA256_TAG_LEN {
            return Err(ShareLinkError::InvalidSignature);
        }

        let mut mac = crate::hmac_key::hmac_sha256(self.signing_key.as_bytes());
        mac.update(GUEST_SHARE_DOMAIN_SEPARATOR);
        mac.update(payload_b64.as_bytes());
        mac.verify_slice(&tag_bytes)
            .map_err(|_| ShareLinkError::InvalidSignature)?;

        // 3. Parse claims strictly (`deny_unknown_fields`) and enforce invariants.
        let payload_bytes = URL_SAFE_NO_PAD
            .decode(payload_b64)
            .map_err(|_| ShareLinkError::InvalidToken)?;
        let claims: GuestShareClaims =
            serde_json::from_slice(&payload_bytes).map_err(|_| ShareLinkError::InvalidToken)?;

        if claims.v != GUEST_SHARE_CLAIMS_VERSION
            || !claims.read_only
            || claims.share_id.is_empty()
            || claims.nonce.is_empty()
            || claims.thread_id.as_str().trim().is_empty()
            || claims.exp_ms <= claims.iat_ms
        {
            return Err(ShareLinkError::InvalidToken);
        }
        if claims.scope == GuestShareScope::ThreadSnapshot && claims.snapshot_seq.is_none() {
            return Err(ShareLinkError::InvalidToken);
        }

        // 4. Time window check.
        let now_ms = (self.clock)();
        if claims.iat_ms > now_ms.saturating_add(MAX_CLOCK_SKEW_MS) {
            return Err(ShareLinkError::InvalidToken);
        }
        if now_ms >= claims.exp_ms {
            return Err(ShareLinkError::Expired);
        }

        // 5. Registry lookup (fail-closed if unknown, revoked, or inconsistent).
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(record) = state.shares.get(&claims.share_id) else {
            return Err(ShareLinkError::RevokedOrUnknown);
        };
        if record.status == GuestShareStatus::Revoked || record.revoked_at_ms.is_some() {
            return Err(ShareLinkError::Revoked);
        }
        if record.thread_id != claims.thread_id
            || record.scope != claims.scope
            || record.snapshot_seq != claims.snapshot_seq
            || record.expires_at_ms != claims.exp_ms
            || record.created_at_ms != claims.iat_ms
        {
            return Err(ShareLinkError::ScopeMismatch);
        }
        drop(state);

        Ok(VerifiedGuestShare {
            share_id: claims.share_id,
            thread_id: claims.thread_id,
            scope: claims.scope,
            snapshot_seq: claims.snapshot_seq,
            created_at_ms: claims.iat_ms,
            expires_at_ms: claims.exp_ms,
            read_only: true,
        })
    }

    /// Revoke a single guest share by id. Idempotent if already revoked.
    pub fn revoke(&self, share_id: &str) -> Result<GuestShareRecord, ShareLinkError> {
        let now_ms = (self.clock)();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(record) = state.shares.get(share_id) else {
            return Err(ShareLinkError::NotFound);
        };
        if record.status == GuestShareStatus::Revoked {
            return Ok(record.clone());
        }
        let mut updated = record.clone();
        updated.status = GuestShareStatus::Revoked;
        updated.revoked_at_ms = Some(now_ms);
        if let Some(store) = &self.store {
            store
                .upsert_guest_share(&updated)
                .map_err(|err| ShareLinkError::Storage(err.kind()))?;
        }
        state.shares.insert(share_id.to_owned(), updated.clone());
        Ok(updated)
    }

    /// Revoke all active guest shares associated with `thread_id`.
    /// Persists the revocation to SQLite first when configured so in-memory state never diverges
    /// on storage failure. Returns the number of previously active shares transitioned to `Revoked`.
    pub fn revoke_for_thread(&self, thread_id: &ThreadId) -> Result<usize, ShareLinkError> {
        let now_ms = (self.clock)();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let target_ids: Vec<String> = state
            .shares
            .iter()
            .filter(|(_, record)| {
                record.thread_id == *thread_id
                    && record.status == GuestShareStatus::Active
                    && now_ms < record.expires_at_ms
            })
            .map(|(id, _)| id.clone())
            .collect();
        if target_ids.is_empty() {
            return Ok(0);
        }
        if let Some(store) = &self.store {
            store
                .revoke_guest_shares_for_thread(thread_id.as_str(), now_ms)
                .map_err(|err| ShareLinkError::Storage(err.kind()))?;
        }
        for id in &target_ids {
            if let Some(record) = state.shares.get_mut(id) {
                record.status = GuestShareStatus::Revoked;
                record.revoked_at_ms = Some(now_ms);
            }
        }
        Ok(target_ids.len())
    }

    /// List all known share metadata records for `thread_id` with live expiry status computed.
    pub fn list_for_thread(&self, thread_id: &ThreadId) -> Vec<GuestShareRecord> {
        let now_ms = (self.clock)();
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut out: Vec<GuestShareRecord> = state
            .shares
            .values()
            .filter(|record| record.thread_id == *thread_id)
            .cloned()
            .map(|mut record| {
                if record.status == GuestShareStatus::Active && now_ms >= record.expires_at_ms {
                    record.status = GuestShareStatus::Expired;
                }
                record
            })
            .collect();
        out.sort_by(|a, b| {
            a.created_at_ms
                .cmp(&b.created_at_ms)
                .then_with(|| a.share_id.cmp(&b.share_id))
        });
        out
    }

    /// Render a redacted, read-only, scope-limited snapshot view for a verified guest share.
    ///
    /// - Redacts secrets from `raw_title` and every item's text via both `goat2-secret-redaction`
    ///   and live dynamic `ApprovalValues` registrations under the publication guard.
    /// - Keeps only `"user"` and `"assistant"` messages (dropping tool, system, secret, and
    ///   internal items).
    /// - Enforces `verified.snapshot_seq` by dropping any message with `seq > snapshot_seq`.
    /// - Always stamps `redacted = true` and `read_only = true`.
    pub fn render_redacted_view(
        &self,
        verified: &VerifiedGuestShare,
        raw_title: &str,
        raw_items: &[RawShareMessage],
    ) -> GuestShareSnapshotView {
        let _publication = self.approval_values.publication();
        let title = self.redact_guest_text_under_publication(raw_title);
        let items = raw_items
            .iter()
            .filter(|item| is_guest_safe_role(&item.role))
            .filter(|item| {
                verified
                    .snapshot_seq
                    .is_none_or(|max_seq| item.seq <= max_seq)
            })
            .map(|item| GuestShareMessage {
                id: item.id.clone(),
                role: item.role.clone(),
                text: if item.role == "assistant" {
                    // Before the redaction, so that no mark hides a part of a secret from it.
                    self.redact_guest_text_under_publication(&strip_inline_marks(&item.text))
                } else {
                    self.redact_guest_text_under_publication(&item.text)
                },
                seq: item.seq,
                created_at_ms: item.created_at_ms,
            })
            .collect();

        GuestShareSnapshotView {
            share_id: verified.share_id.clone(),
            thread_id: verified.thread_id.clone(),
            scope: verified.scope,
            title,
            created_at_ms: verified.created_at_ms,
            expires_at_ms: verified.expires_at_ms,
            snapshot_seq: verified.snapshot_seq,
            redacted: true,
            read_only: true,
            items,
        }
    }

    fn redact_guest_text(&self, input: &str) -> String {
        let _publication = self.approval_values.publication();
        self.redact_guest_text_under_publication(input)
    }

    fn redact_guest_text_under_publication(&self, input: &str) -> String {
        let dynamic_first = self.approval_values.redact(input);
        let static_redacted = redact_text(&dynamic_first);
        self.approval_values.redact(&static_redacted)
    }

    fn sign_claims(&self, claims: &GuestShareClaims) -> Result<String, ShareLinkError> {
        let payload_json = serde_json::to_vec(claims).map_err(|_| ShareLinkError::InvalidToken)?;
        Ok(self.sign_payload_bytes(&payload_json))
    }

    fn sign_payload_bytes(&self, payload_json: &[u8]) -> String {
        let payload_b64 = URL_SAFE_NO_PAD.encode(payload_json);
        let mut mac = crate::hmac_key::hmac_sha256(self.signing_key.as_bytes());
        mac.update(GUEST_SHARE_DOMAIN_SEPARATOR);
        mac.update(payload_b64.as_bytes());
        let tag = mac.finalize().into_bytes();
        let tag_b64 = URL_SAFE_NO_PAD.encode(tag);
        format!("{GUEST_SHARE_TOKEN_VERSION}.{payload_b64}.{tag_b64}")
    }

    #[cfg(test)]
    pub(crate) fn sign_raw_payload_for_test(&self, payload_json: &[u8]) -> String {
        self.sign_payload_bytes(payload_json)
    }
}

fn is_guest_safe_role(role: &str) -> bool {
    matches!(role, "user" | "assistant")
}

fn generate_share_id() -> String {
    format!("sh_{}", generate_random_hex_128())
}

fn generate_random_hex_128() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    encode_hex_lower(&bytes)
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
