//! Phase 2 L2-D-wire: the phone's offline approval outbox v3 (`goat2_mobile_transport::svc::outbox`, L2-CD-core) for
//! Swift and Kotlin, replacing the Go bridge's `offline_outbox.go` (deleted in mobile Pen L3-B) one to one.
//!
//! [PenOutboxRegistry] owns the open outboxes of one native module instance (`GoatPenRs.Outbox`): handles are positive
//! integers below 2^53 that are never reused, at most [MAX_OPEN_OUTBOXES] are open, and dropping the registry (the
//! module is released, for example on a JS reload) drops every outbox, whose keys the core zeroizes. Swift and Kotlin
//! hold no other state; they pass strings and JS numbers through and turn [PenOutboxError] into a coded JS error.
//!
//! Boundary rules (the JS caller is `apps/mobile/src/state/penOfflineOutbox.ts`):
//! - Every call is synchronous and runs under `catch_unwind`; a panic is `ERR_OFFLINE_INTERNAL`, and an outbox whose
//!   lock a panic poisoned answers `ERR_OFFLINE_INTERNAL` from then on.
//! - Binary values are unpadded base64url (keys, envelopes, payloads, the sealed state), the data key is 64 hex digits.
//!   Lengths are checked before decoding. Numbers arrive as JS numbers (`f64`) and must be integers within
//!   +/-(2^53-1); every sequence handed back to JS is within that range, so JS never rounds one.
//! - Error codes are the Go bridge's (`ERR_OFFLINE_*`, `ERR_SEALED_KEY_LOST`) plus `ERR_OFFLINE_HANDLE`,
//!   `ERR_OFFLINE_HANDLES_FULL`, `ERR_OFFLINE_ENTROPY` and `ERR_OFFLINE_INTERNAL`. Reasons are fixed texts and never
//!   carry an input.
//! - `restore` checks the identity and the sealed length first (`ERR_OFFLINE_INVALID`: the app must not wipe), and
//!   only then reports a key that does not open the state as `ERR_SEALED_KEY_LOST` (the app wipes and fails closed).
//! - Decoded secrets (identity keys, the recipient scalar, the data key, payloads, downlink plaintexts) are zeroized on
//!   drop. The strings that cross UniFFI are immutable managed strings on the Swift, Kotlin and JS side and cannot be
//!   wiped there, as with the Go bridge.

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_mobile_transport::pen::identity::{
    PenIdentity, decode_b64url, encode_b64url, fill_random,
};
use goat2_mobile_transport::svc::outbox::{
    Header, MAX_PAYLOAD, MAX_QUEUE_ENTRIES, OfflineOutbox, OutboxError,
};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

/// Most outboxes one registry keeps open (one per paired machine).
pub const MAX_OPEN_OUTBOXES: usize = 64;
/// `Number.MAX_SAFE_INTEGER`: the largest integer a JS number holds exactly.
pub const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
/// The largest uplink envelope: header with three 128-byte ids (420), signer, salt, nonce, 64 KiB payload, tag,
/// signature.
pub const MAX_UPLINK_ENVELOPE_BYTES: usize = 420 + 32 + 32 + 12 + MAX_PAYLOAD + 16 + 64;
/// The largest sealed state JSON this layer accepts: every entry carries its envelope as standard base64 plus up to
/// 1 KiB of fields, and 4 MiB cover the replay and answer records.
pub const MAX_STATE_JSON_BYTES: usize =
    MAX_QUEUE_ENTRIES * (MAX_UPLINK_ENVELOPE_BYTES.div_ceil(3) * 4 + 1024) + 4 * 1024 * 1024;
/// The longest sealed state (nonce, JSON, tag) as unpadded base64url. Equal to `MAX_SEALED_STATE_CHARS` in
/// `apps/mobile/src/persistence/encrypted-offline-store.ts`.
pub const MAX_SEALED_STATE_CHARS: usize = ((MAX_STATE_JSON_BYTES + 12 + 16) * 4).div_ceil(3);

const MAX_JSON_INPUT_BYTES: usize = 4096;
const MAX_DOWNLINK_CHARS: usize = 96 * 1024;
const MAX_PAYLOAD_CHARS: usize = (MAX_PAYLOAD * 4).div_ceil(3);
const MAX_TOKEN_BYTES: usize = 64;
const MAX_ACK_SEQUENCES: usize = 256;
const MAX_ACK_CSV_BYTES: usize = MAX_ACK_SEQUENCES * 17;
const MAX_REASON_BYTES: usize = 1024;
const RECIPIENT_KEY_ATTEMPTS: usize = 8;

/// The one error of this surface: `code` is what JS matches (`error.code`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PenOutboxError {
    #[error("{code}: {reason}")]
    Failed { code: String, reason: String },
}

type Result<T> = std::result::Result<T, PenOutboxError>;

fn failed(code: &str, reason: &str) -> PenOutboxError {
    PenOutboxError::Failed {
        code: code.to_owned(),
        reason: reason.to_owned(),
    }
}

fn invalid(reason: &str) -> PenOutboxError {
    failed("ERR_OFFLINE_INVALID", reason)
}

fn key_lost(reason: &str) -> PenOutboxError {
    failed("ERR_SEALED_KEY_LOST", reason)
}

/// The Go bridge's code for each core error (`offline_outbox.go` `offlineErrorCodes`).
pub fn outbox_error_code(error: &OutboxError) -> &'static str {
    match error {
        OutboxError::Invalid(_) => "ERR_OFFLINE_INVALID",
        OutboxError::Untrusted => "ERR_OFFLINE_UNTRUSTED",
        OutboxError::Tampered => "ERR_OFFLINE_TAMPERED",
        OutboxError::Misaddressed => "ERR_OFFLINE_MISADDRESSED",
        OutboxError::Expired => "ERR_OFFLINE_EXPIRED",
        OutboxError::Replay => "ERR_OFFLINE_REPLAY",
        OutboxError::QueueFull => "ERR_OFFLINE_QUEUE_FULL",
        OutboxError::PayloadTooLarge => "ERR_OFFLINE_PAYLOAD_TOO_LARGE",
        OutboxError::AlreadyAnswered => "ERR_OFFLINE_ALREADY_ANSWERED",
        OutboxError::Revoked => "ERR_OFFLINE_REVOKED",
        OutboxError::SealedKeyLost => "ERR_SEALED_KEY_LOST",
        OutboxError::NoUplinkKey => "ERR_OFFLINE_NO_UPLINK_KEY",
        OutboxError::StaleKey => "ERR_OFFLINE_STALE_KEY",
        OutboxError::UnknownLease => "ERR_OFFLINE_UNKNOWN_LEASE",
        OutboxError::Entropy => "ERR_OFFLINE_ENTROPY",
    }
}

impl From<OutboxError> for PenOutboxError {
    fn from(error: OutboxError) -> Self {
        // the core's texts are fixed (Invalid carries a &'static str), never an input
        failed(outbox_error_code(&error), &error.to_string())
    }
}

fn guard<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(failed(
            "ERR_OFFLINE_INTERNAL",
            "panic caught at the FFI boundary",
        ))
    })
}

/// A JS number that must be an integer within +/-(2^53-1).
fn js_int(value: f64, what: &str) -> Result<i64> {
    if !value.is_finite() || value.fract() != 0.0 || value.abs() > MAX_SAFE_INTEGER as f64 {
        return Err(invalid(what));
    }
    Ok(value as i64)
}

fn js_count(value: f64, max: usize, what: &str) -> Result<usize> {
    let n = js_int(value, what)?;
    usize::try_from(n)
        .ok()
        .filter(|n| *n <= max)
        .ok_or_else(|| invalid(what))
}

fn json_object<'a, T: Deserialize<'a>>(raw: &'a str, what: &str) -> Result<T> {
    // objects only: serde would also read a struct from a positional array
    if raw.len() > MAX_JSON_INPUT_BYTES || !raw.trim_start().starts_with('{') {
        return Err(invalid(what));
    }
    serde_json::from_str(raw).map_err(|_| invalid(what))
}

fn key_32(b64: &str) -> Option<Zeroizing<[u8; 32]>> {
    if b64.len() != 43 {
        return None;
    }
    let raw = Zeroizing::new(decode_b64url(b64).ok()?);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(raw.get(..32).filter(|_| raw.len() == 32)?);
    Some(out)
}

/// The phone's Pen identity as JS holds it (`penTransportBridge.ts` `localNoiseKey` / `localSignKey`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct IdentityInput {
    noise_key: String,
    #[serde(default)]
    sign_key: Option<String>,
}

impl Drop for IdentityInput {
    fn drop(&mut self) {
        self.noise_key.zeroize();
        if let Some(key) = &mut self.sign_key {
            key.zeroize();
        }
    }
}

impl IdentityInput {
    /// Without a sign key the signing seed derives from the noise key, as Go's phone identity
    /// (the deleted Go phone client did too) and `pen_transport_ffi` do.
    fn identity(&self) -> Result<Arc<PenIdentity>> {
        let noise = key_32(&self.noise_key).ok_or_else(|| invalid("identity"))?;
        let id = match self.sign_key.as_deref().filter(|k| !k.is_empty()) {
            None => PenIdentity::from_phone_noise_key(*noise),
            Some(sign) => {
                let sign = key_32(sign).ok_or_else(|| invalid("identity"))?;
                PenIdentity::from_seeds(*sign, *noise)
            }
        };
        id.map(Arc::new).map_err(|_| invalid("identity"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CreateInput {
    identity: IdentityInput,
    device_id: String,
    host_node_id: String,
    #[serde(default)]
    recipient_key: Option<String>,
    host_sign_pub: String,
    #[serde(default)]
    max_depth: Option<f64>,
    #[serde(default)]
    max_payload: Option<f64>,
}

impl Drop for CreateInput {
    fn drop(&mut self) {
        if let Some(key) = &mut self.recipient_key {
            key.zeroize();
        }
    }
}

fn limit(value: Option<f64>, what: &str) -> Result<i64> {
    match value {
        None => Ok(0),
        Some(v) => js_int(v, what).and_then(|n| if n < 0 { Err(invalid(what)) } else { Ok(n) }),
    }
}

/// `{kind, requestId, sequence, payload?}` as the Go bridge's `OpenDownlinkJSON`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DownlinkOutput<'a> {
    kind: u8,
    request_id: &'a str,
    sequence: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LeaseItemOutput<'a> {
    sequence: i64,
    request_id: &'a str,
    envelope: String,
}

/// `{token, items: [{sequence, requestId, envelope}]}` as the Go bridge's `LeaseJSON`.
#[derive(Serialize)]
struct LeaseOutput<'a> {
    token: &'a str,
    items: Vec<LeaseItemOutput<'a>>,
}

/// The Go bridge's `OpenDownlinkJSON` shape; like Go's `omitempty`, an empty payload is left out.
fn downlink_json(
    kind: u8,
    request_id: &str,
    sequence: i64,
    payload: Option<&[u8]>,
) -> Result<String> {
    let payload = payload
        .filter(|p| !p.is_empty())
        .map(|p| Zeroizing::new(encode_b64url(p)));
    let json = Zeroizing::new(
        serde_json::to_string(&DownlinkOutput {
            kind,
            request_id,
            sequence,
            payload: payload.as_deref().map(String::as_str),
        })
        .map_err(|_| invalid("downlink encoding"))?,
    );
    Ok(json.to_string())
}

fn dek_from_hex(hex: &str) -> Result<Zeroizing<[u8; 32]>> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return Err(key_lost("data key"));
    }
    let digit = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut out = Zeroizing::new([0u8; 32]);
    for (i, pair) in bytes.chunks_exact(2).enumerate() {
        match (digit(pair[0]), digit(pair[1])) {
            (Some(hi), Some(lo)) => out[i] = (hi << 4) | lo,
            _ => return Err(key_lost("data key")),
        }
    }
    Ok(out)
}

#[derive(Default)]
struct Table {
    last: u64,
    open: HashMap<u64, Arc<Mutex<OfflineOutbox>>>,
}

/// The open outboxes of one `GoatPenRs` module instance.
#[derive(uniffi::Object, Default)]
pub struct PenOutboxRegistry {
    table: Mutex<Table>,
}

impl std::fmt::Debug for PenOutboxRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PenOutboxRegistry")
            .field("open", &self.table().open.len())
            .finish()
    }
}

impl PenOutboxRegistry {
    fn table(&self) -> MutexGuard<'_, Table> {
        // table updates cannot panic half way, so a poisoned lock still holds a consistent table
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn has_room(&self) -> Result<()> {
        if self.table().open.len() >= MAX_OPEN_OUTBOXES {
            return Err(failed("ERR_OFFLINE_HANDLES_FULL", "too many open outboxes"));
        }
        Ok(())
    }

    fn insert(&self, outbox: OfflineOutbox) -> Result<u64> {
        let mut table = self.table();
        if table.open.len() >= MAX_OPEN_OUTBOXES || table.last >= MAX_SAFE_INTEGER as u64 {
            return Err(failed("ERR_OFFLINE_HANDLES_FULL", "too many open outboxes"));
        }
        table.last += 1;
        let handle = table.last;
        table.open.insert(handle, Arc::new(Mutex::new(outbox)));
        Ok(handle)
    }

    fn get(&self, handle: f64) -> Result<Arc<Mutex<OfflineOutbox>>> {
        let id = js_int(handle, "handle")?;
        let id = u64::try_from(id).map_err(|_| invalid("handle"))?;
        self.table()
            .open
            .get(&id)
            .cloned()
            .ok_or_else(|| failed("ERR_OFFLINE_HANDLE", "unknown or closed outbox"))
    }

    fn remove(&self, handle: f64) -> bool {
        let Ok(id) = js_int(handle, "handle")
            .and_then(|id| u64::try_from(id).map_err(|_| invalid("handle")))
        else {
            return false;
        };
        self.table().open.remove(&id).is_some()
    }

    fn with<T>(&self, handle: f64, f: impl FnOnce(&mut OfflineOutbox) -> Result<T>) -> Result<T> {
        guard(|| {
            let cell = self.get(handle)?;
            let mut outbox = cell.lock().map_err(|_| {
                failed(
                    "ERR_OFFLINE_INTERNAL",
                    "outbox poisoned by an earlier panic",
                )
            })?;
            f(&mut outbox)
        })
    }

    fn create_inner(&self, input: &CreateInput) -> Result<u64> {
        let signer = input.identity.identity()?;
        let host = decode_b64url(&input.host_sign_pub).map_err(|_| invalid("host signing key"))?;
        let max_depth = limit(input.max_depth, "maxDepth")?;
        let max_payload = limit(input.max_payload, "maxPayload")?;
        self.has_room()?;
        let make = |scalar: &[u8]| {
            OfflineOutbox::new(
                &input.device_id,
                &input.host_node_id,
                scalar,
                Arc::clone(&signer),
                &host,
                max_depth,
                max_payload,
            )
        };
        let outbox = match input.recipient_key.as_deref().filter(|k| !k.is_empty()) {
            Some(key) => {
                let scalar = key_32(key).ok_or_else(|| invalid("recipient key"))?;
                make(scalar.as_slice())?
            }
            None => {
                // a fresh P-256 scalar from the OS CSPRNG; a draw outside [1, n) is retried
                let mut attempt = 0;
                loop {
                    let mut scalar = Zeroizing::new([0u8; 32]);
                    fill_random(scalar.as_mut_slice())
                        .map_err(|_| failed("ERR_OFFLINE_ENTROPY", "randomness source failed"))?;
                    match make(scalar.as_slice()) {
                        Ok(outbox) => break outbox,
                        Err(OutboxError::Invalid(_)) if attempt + 1 < RECIPIENT_KEY_ATTEMPTS => {
                            attempt += 1
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
            }
        };
        self.insert(outbox)
    }
}

#[uniffi::export]
impl PenOutboxRegistry {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Creates the outbox for one paired machine from JSON `{identity: {noiseKey, signKey?}, deviceId, hostNodeId,
    /// hostSignPub, recipientKey?, maxDepth?, maxPayload?}` (keys unpadded base64url; without `recipientKey` Rust
    /// generates the P-256 scalar). Returns the handle.
    pub fn create(&self, options_json: String) -> Result<u64> {
        let mut options_json = options_json;
        let out = guard(|| {
            let input: CreateInput = json_object(&options_json, "create options")?;
            self.create_inner(&input)
        });
        options_json.zeroize();
        out
    }

    /// Opens a sealed state (unpadded base64url) with the 64-hex-digit data key. A bad identity or an over-long state is
    /// `ERR_OFFLINE_INVALID` (keep the state); a key that does not open it is `ERR_SEALED_KEY_LOST` (wipe).
    pub fn restore(&self, sealed: String, dek_hex: String, identity_json: String) -> Result<u64> {
        let (mut dek_hex, mut identity_json) = (dek_hex, identity_json);
        let out = guard(|| {
            let identity: IdentityInput = json_object(&identity_json, "identity")?;
            let signer = identity.identity()?;
            if sealed.len() > MAX_SEALED_STATE_CHARS {
                return Err(invalid("sealed state over its cap"));
            }
            self.has_room()?;
            let dek = dek_from_hex(&dek_hex)?;
            let bytes = decode_b64url(&sealed).map_err(|_| key_lost("sealed state"))?;
            let outbox = OfflineOutbox::restore(&bytes, dek.as_slice(), signer)?;
            self.insert(outbox)
        });
        dek_hex.zeroize();
        identity_json.zeroize();
        out
    }

    /// Drops one outbox (its keys are zeroized). False when it was not open.
    pub fn close(&self, handle: f64) -> bool {
        self.remove(handle)
    }

    /// Drops every outbox; returns how many were open.
    pub fn close_all(&self) -> u32 {
        let drained: Vec<_> = self.table().open.drain().collect();
        drained.len() as u32
    }

    /// Number of open outboxes.
    pub fn open_count(&self) -> u32 {
        self.table().open.len() as u32
    }

    /// The granted uplink key epoch (0 before a grant and after revoke).
    pub fn uplink_epoch(&self, handle: f64) -> Result<u32> {
        self.with(handle, |o| Ok(o.uplink_epoch()))
    }

    /// The tombstone JSON ("" while active).
    pub fn tombstone(&self, handle: f64) -> Result<String> {
        self.with(handle, |o| Ok(o.tombstone().unwrap_or_default().to_owned()))
    }

    /// Opens a host envelope (unpadded base64url): `{kind, requestId, sequence, payload?}` (payload base64url, absent
    /// for a key grant, which is applied at once). Commit a message with [Self::commit_downlink] once it is applied.
    pub fn open_downlink_json(&self, handle: f64, envelope: String, now_ms: f64) -> Result<String> {
        self.with(handle, |o| {
            let now = js_int(now_ms, "time")?;
            if envelope.len() > MAX_DOWNLINK_CHARS {
                return Err(invalid("envelope"));
            }
            let env = decode_b64url(&envelope).map_err(|_| invalid("envelope"))?;
            // refuse a sequence JS cannot hold before the core opens or applies anything
            if let Ok((header, _)) = Header::decode(&env)
                && header.seq > MAX_SAFE_INTEGER as u64
            {
                return Err(invalid("sequence beyond 2^53-1"));
            }
            let d = o.open_downlink(&env, now)?;
            downlink_json(
                d.kind,
                &d.request_id,
                d.seq,
                d.payload.as_deref().map(Vec::as_slice),
            )
        })
    }

    /// Seals and queues an approval (payload unpadded base64url); returns its sequence. An outbox whose sequences
    /// would pass 2^53-1 is closed instead, so JS never holds a sequence it cannot represent.
    pub fn enqueue_approval(
        &self,
        handle: f64,
        request_id: String,
        payload: String,
        ttl_ms: f64,
        now_ms: f64,
    ) -> Result<u64> {
        let mut payload = payload;
        let out = self.with(handle, |o| {
            let ttl = js_int(ttl_ms, "ttl")?;
            let now = js_int(now_ms, "time")?;
            if payload.len() > MAX_PAYLOAD_CHARS {
                return Err(OutboxError::PayloadTooLarge.into());
            }
            let bytes = Zeroizing::new(decode_b64url(&payload).map_err(|_| invalid("payload"))?);
            Ok(o.enqueue_approval(&request_id, &bytes, ttl, now)?)
        });
        payload.zeroize();
        match out {
            // the next sequence would be 2^53: drop the in-memory change with the outbox, the saved state stays
            Ok(seq) if seq >= MAX_SAFE_INTEGER => {
                self.remove(handle);
                Err(invalid("sequence space exhausted"))
            }
            Ok(seq) => u64::try_from(seq).map_err(|_| invalid("sequence")),
            Err(e) => Err(e),
        }
    }

    /// Leases up to `max` queued approvals: `{token, items: [{sequence, requestId, envelope}]}`.
    pub fn lease_json(&self, handle: f64, max: f64, lease_ms: f64, now_ms: f64) -> Result<String> {
        self.with(handle, |o| {
            let max = js_count(max, MAX_QUEUE_ENTRIES, "max")?;
            let lease_ms = js_int(lease_ms, "lease")?;
            let now = js_int(now_ms, "time")?;
            let lease = o.lease(max, lease_ms, now)?;
            if lease
                .entries
                .iter()
                .any(|e| !(0..=MAX_SAFE_INTEGER).contains(&e.seq))
            {
                o.release(&lease.token);
                return Err(invalid("sequence beyond 2^53-1"));
            }
            let out = LeaseOutput {
                token: &lease.token,
                items: lease
                    .entries
                    .iter()
                    .map(|e| LeaseItemOutput {
                        sequence: e.seq,
                        request_id: &e.request_id,
                        envelope: encode_b64url(&e.envelope),
                    })
                    .collect(),
            };
            serde_json::to_string(&out).map_err(|_| invalid("lease encoding"))
        })
    }

    /// Removes delivered approvals (comma-separated sequences) while the lease holds; returns how many.
    pub fn ack(&self, handle: f64, token: String, seq_csv: String, now_ms: f64) -> Result<u32> {
        self.with(handle, |o| {
            let now = js_int(now_ms, "time")?;
            if token.len() > MAX_TOKEN_BYTES
                || seq_csv.len() > MAX_ACK_CSV_BYTES
                || seq_csv.split(',').count() > MAX_ACK_SEQUENCES
            {
                return Err(invalid("lease token or sequences"));
            }
            Ok(o.ack(&token, &seq_csv, now)? as u32)
        })
    }

    /// Returns a lease's approvals to the queue at once; returns how many.
    pub fn release(&self, handle: f64, token: String) -> Result<u32> {
        self.with(handle, |o| {
            if token.len() > MAX_TOKEN_BYTES {
                return Ok(0);
            }
            Ok(o.release(&token) as u32)
        })
    }

    /// Drops expired approvals; returns how many.
    pub fn purge(&self, handle: f64, now_ms: f64) -> Result<u32> {
        self.with(handle, |o| Ok(o.purge(js_int(now_ms, "time")?) as u32))
    }

    /// Number of queued approvals (0 once revoked).
    pub fn pending_count(&self, handle: f64) -> Result<u32> {
        self.with(handle, |o| Ok(o.pending_count() as u32))
    }

    /// The whole outbox sealed under the data key (64 hex digits), as unpadded base64url.
    pub fn export_sealed_state(&self, handle: f64, dek_hex: String) -> Result<String> {
        let mut dek_hex = dek_hex;
        let out = self.with(handle, |o| {
            let dek = dek_from_hex(&dek_hex)?;
            let sealed = o.export_sealed_state(dek.as_slice())?;
            let text = encode_b64url(&sealed);
            if text.len() > MAX_SEALED_STATE_CHARS {
                return Err(invalid("sealed state over its cap"));
            }
            Ok(text)
        });
        dek_hex.zeroize();
        out
    }

    /// Fails the outbox closed (keys and queue zeroized) and returns the tombstone JSON; again returns the first one.
    /// It never refuses: an over-long reason is cut at 1 KiB and a time that is not an integer is recorded as 0.
    pub fn revoke(&self, handle: f64, reason: String, now_ms: f64) -> Result<String> {
        self.with(handle, |o| {
            let mut end = reason.len().min(MAX_REASON_BYTES);
            while !reason.is_char_boundary(end) {
                end -= 1;
            }
            Ok(o.revoke(&reason[..end], js_int(now_ms, "time").unwrap_or(0)))
        })
    }
}

/// Not called by an app today, so not exported.
impl PenOutboxRegistry {
    /// The unpadded base64url P-256 key the host seals to ("" once revoked).
    pub fn recipient_public_key(&self, handle: f64) -> Result<String> {
        self.with(handle, |o| {
            Ok(o.recipient_public_key()
                .map(|k| encode_b64url(&k))
                .unwrap_or_default())
        })
    }

    /// Records a message as applied; its redelivery is then `ERR_OFFLINE_REPLAY`.
    pub fn commit_downlink(&self, handle: f64, seq: f64) -> Result<()> {
        self.with(handle, |o| Ok(o.commit_downlink(js_int(seq, "sequence")?)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_core_error_maps_to_the_go_bridge_code() {
        let pairs = [
            (OutboxError::Invalid("x"), "ERR_OFFLINE_INVALID"),
            (OutboxError::Untrusted, "ERR_OFFLINE_UNTRUSTED"),
            (OutboxError::Tampered, "ERR_OFFLINE_TAMPERED"),
            (OutboxError::Misaddressed, "ERR_OFFLINE_MISADDRESSED"),
            (OutboxError::Expired, "ERR_OFFLINE_EXPIRED"),
            (OutboxError::Replay, "ERR_OFFLINE_REPLAY"),
            (OutboxError::QueueFull, "ERR_OFFLINE_QUEUE_FULL"),
            (
                OutboxError::PayloadTooLarge,
                "ERR_OFFLINE_PAYLOAD_TOO_LARGE",
            ),
            (OutboxError::AlreadyAnswered, "ERR_OFFLINE_ALREADY_ANSWERED"),
            (OutboxError::Revoked, "ERR_OFFLINE_REVOKED"),
            (OutboxError::SealedKeyLost, "ERR_SEALED_KEY_LOST"),
            (OutboxError::NoUplinkKey, "ERR_OFFLINE_NO_UPLINK_KEY"),
            (OutboxError::StaleKey, "ERR_OFFLINE_STALE_KEY"),
            (OutboxError::UnknownLease, "ERR_OFFLINE_UNKNOWN_LEASE"),
            (OutboxError::Entropy, "ERR_OFFLINE_ENTROPY"),
        ];
        for (error, code) in pairs {
            let PenOutboxError::Failed { code: got, reason } = PenOutboxError::from(error.clone());
            assert_eq!(got, code, "{error:?}");
            assert!(reason.starts_with("offline outbox: "), "{reason}");
        }
    }

    #[test]
    fn js_numbers_must_be_safe_integers() {
        for ok in [0.0, -1.0, 9_007_199_254_740_991.0, -9_007_199_254_740_991.0] {
            assert_eq!(js_int(ok, "n"), Ok(ok as i64));
        }
        for bad in [
            f64::NAN,
            f64::INFINITY,
            0.5,
            9_007_199_254_740_992.0,
            -9_007_199_254_740_992.0,
        ] {
            assert!(js_int(bad, "n").is_err(), "{bad}");
        }
    }

    #[test]
    fn the_data_key_is_exactly_64_hex_digits() {
        assert_eq!(*dek_from_hex(&"aB".repeat(32)).expect("hex"), [0xab; 32]);
        for bad in ["", "ab", &"zz".repeat(32), &"a".repeat(65), &"é".repeat(32)] {
            assert_eq!(
                dek_from_hex(bad).map(|_| ()),
                Err(key_lost("data key")),
                "{bad}"
            );
        }
    }

    #[test]
    fn downlink_json_omits_an_empty_payload_like_go() {
        // The deleted Go bridge's OpenDownlinkJSON (offline_outbox.go): `payload,omitempty`
        assert_eq!(
            downlink_json(1, "r", 3, Some(b"")).expect("json"),
            r#"{"kind":1,"requestId":"r","sequence":3}"#
        );
        assert_eq!(
            downlink_json(2, "g", 4, None).expect("json"),
            r#"{"kind":2,"requestId":"g","sequence":4}"#
        );
        assert_eq!(
            downlink_json(1, "r", 3, Some(b"hi")).expect("json"),
            r#"{"kind":1,"requestId":"r","sequence":3,"payload":"aGk"}"#
        );
    }

    #[test]
    fn the_sealed_cap_matches_the_store() {
        // apps/mobile/src/persistence/encrypted-offline-store.ts MAX_SEALED_STATE_CHARS
        assert_eq!(MAX_UPLINK_ENVELOPE_BYTES, 66_112);
        assert_eq!(MAX_SEALED_STATE_CHARS, 36_031_184);
    }
}
