//! Sleep ingress v2, the phone side of `pen/mobile/sleep_ingress.go` and
//! `pen/mobile/sleep_ingress_ack.go`, as a pure core (the relay HTTP calls live elsewhere).
//!
//! Envelopes are sealed to the phone's static P-256 key: ephemeral P-256 ECDH, HKDF-SHA256 (salt =
//! ephemeral | recipient, info `pen-sleep-ingress-p256-v1`) and AES-256-GCM.
//!
//! - v1 (unsigned): `1 | eph(65) | nonce(12) | ciphertext+tag`, AAD `1 | eph | recipient`.
//! - v2 (signed): `2 | sender(32) | sig(64) | eph(65) | nonce(12) | ciphertext+tag`, AAD
//!   `2 | sender | eph | recipient`, signature (Ed25519) over
//!   `"pen-sleep-ingress-sig-v2\0" | recipient | 2 | sender | eph | nonce | ciphertext+tag`.
//!
//! Senders are trusted only through [SleepIngressQueue::pin_sender], which takes the sender's
//! nodeId and key together and refuses a nodeId that is not the hash of the key. Authentication is
//! required when [SleepIngressQueue::require_authenticated_sender] is set or any sender is pinned;
//! it is checked whenever an envelope is opened, so the trust in force at drain time decides.
//!
//! Relay deliveries are leased per digest and acknowledged with [SleepIngressQueue::begin_ack],
//! which returns a single-use [AckTicket]; dropping the ticket unfinished rolls the leases back.
//! An ACK for a lease that has run out is refused (Go accepts it): the relay keeps the item, the
//! next delivery of the same binding leases it again, and the consumer applies by digest.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p256::SecretKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use super::{
    Entropy, GCM_NONCE_LEN, GCM_TAG_LEN, OsEntropy, P256_UNCOMPRESSED_LEN, gcm_open, gcm_seal,
    hkdf_sha256_32, p256_ecdh, p256_generate, p256_public, p256_secret, p256_uncompressed,
    to_go_json,
};
use crate::pen::identity::{PenIdentity, node_id, valid_node_id, verify_ed25519};

/// Default maximum number of locally buffered envelopes.
pub const DEFAULT_QUEUE_MAX_DEPTH: usize = 64;
/// Absolute maximum queue depth (also the largest relay batch and ACK batch).
pub const HARD_QUEUE_MAX_DEPTH: usize = 256;
/// Default maximum plaintext per envelope.
pub const DEFAULT_PAYLOAD_CAP: usize = 16 << 10;
/// Absolute maximum plaintext per envelope.
pub const HARD_PAYLOAD_CAP: usize = 64 << 10;
/// Default relay lease (30 s).
pub const DEFAULT_LEASE_MS: i64 = 30_000;
/// Longest relay lease that may be configured (1 h).
pub const MAX_LEASE_MS: i64 = 3_600_000;
/// How long a consumed digest is remembered (30 days).
pub const CONSUMED_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Most consumed digests and leases remembered.
pub const MAX_SEEN_DIGESTS: usize = 4096;
/// Largest relay pull response body.
pub const MAX_RELAY_RESPONSE_BYTES: usize = 4 << 20;
/// Largest exported state accepted by [SleepIngressQueue::from_state].
pub const MAX_STATE_BYTES: usize = 1 << 20;

const VERSION_UNSIGNED: u8 = 1;
const VERSION_SIGNED: u8 = 2;
const ED25519_PUB_LEN: usize = 32;
const ED25519_SIG_LEN: usize = 64;
/// Bytes a v1 envelope adds to its plaintext.
pub const UNSIGNED_OVERHEAD: usize = 1 + P256_UNCOMPRESSED_LEN + GCM_NONCE_LEN + GCM_TAG_LEN;
/// Bytes a v2 envelope adds to its plaintext.
pub const SIGNED_OVERHEAD: usize =
    1 + ED25519_PUB_LEN + ED25519_SIG_LEN + P256_UNCOMPRESSED_LEN + GCM_NONCE_LEN + GCM_TAG_LEN;
const HKDF_INFO: &[u8] = b"pen-sleep-ingress-p256-v1";
const SIG_PREFIX: &[u8] = b"pen-sleep-ingress-sig-v2\0";
const MAX_ENVELOPE_ID_LEN: usize = 128;
const MAX_CURSOR_LEN: usize = 256;
const STATE_VERSION: i64 = 2;

/// Sleep ingress failures. The variants follow the Go sentinels; the `&'static str` names the
/// check that refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SleepError {
    #[error("sleep ingress: queue is full")]
    QueueFull,
    #[error("sleep ingress: queue stopped")]
    Stopped,
    #[error("sleep ingress: invalid envelope: {0}")]
    Invalid(&'static str),
    #[error("sleep ingress: untrusted sender: {0}")]
    Untrusted(&'static str),
    #[error("sleep ingress: no trusted sender configured for relay pull")]
    AuthNotConfigured,
    #[error("sleep ingress: replayed envelope")]
    Replay,
    #[error("sleep ingress: nodeId does not match the sender key")]
    PinMismatch,
    #[error("sleep ingress: lease belongs to another queue or identity")]
    LeaseConflict,
    #[error("sleep ingress: no lease for this digest")]
    LeaseUnknown,
    #[error("sleep ingress: lease expired; pull again to renew it")]
    LeaseExpired,
    #[error("sleep ingress: lease not available")]
    LeaseUnavailable,
    #[error("sleep ingress: lease limit reached")]
    LeaseLimit,
    #[error("sleep ingress: an acknowledgement is already in flight")]
    AckInFlight,
    #[error("sleep ingress: invalid argument: {0}")]
    Argument(&'static str),
    #[error("sleep ingress: invalid state: {0}")]
    State(&'static str),
    #[error("sleep ingress: randomness source failed")]
    Entropy,
}

type Result<T> = std::result::Result<T, SleepError>;

impl From<super::EntropyError> for SleepError {
    fn from(_: super::EntropyError) -> Self {
        Self::Entropy
    }
}

/// A sender whose Ed25519 signature verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSender {
    pub sign_pub: [u8; 32],
    pub node_id: String,
}

/// An opened envelope.
#[derive(Debug)]
pub struct Opened {
    pub payload: Zeroizing<Vec<u8>>,
    /// The verified sender of a v2 envelope (`None` for v1).
    pub sender: Option<VerifiedSender>,
}

/// The result of draining the local queue: one bad envelope never drops the good ones.
#[derive(Debug, Default)]
pub struct DrainResult {
    pub items: Vec<Opened>,
    pub rejected: usize,
    pub last_error: Option<SleepError>,
}

/// Who a relay delivery was leased to: an ACK must come from the same binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayBinding {
    /// The relay base URL (already validated by the HTTP layer).
    pub base: String,
    pub account: String,
    pub device: String,
    /// The phone identity's Ed25519 key, base64url.
    pub identity: String,
}

/// One envelope of a relay pull response.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayEnvelope {
    pub id: String,
    pub envelope: String,
    #[serde(rename = "receivedAtMs", default)]
    pub received_at_ms: i64,
}

/// A relay pull response (`GET /v1/sleep-ingress/{deviceId}`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PullResponse {
    #[serde(default)]
    pub envelopes: Option<Vec<RelayEnvelope>>,
    #[serde(rename = "nextCursor", default)]
    pub next_cursor: String,
    #[serde(rename = "hasMore", default)]
    pub has_more: bool,
}

/// A delivered relay item.
#[derive(Debug)]
pub struct RelayItem {
    pub id: String,
    pub payload: Zeroizing<Vec<u8>>,
    pub sender: VerifiedSender,
    /// SHA-256 of the raw envelope, base64url: the stable id to apply by and to ACK with.
    pub digest: String,
}

/// The outcome of [SleepIngressQueue::accept_relay_batch].
#[derive(Debug, Default)]
pub struct RelayBatch {
    pub items: Vec<RelayItem>,
    pub rejected_ids: Vec<String>,
    pub rejected: usize,
    /// Items skipped because a live or in-flight lease already holds them.
    pub leased: usize,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
struct Lease {
    binding: RelayBinding,
    relay_id: String,
    until_ms: i64,
    acking: Option<u64>,
}

struct Inner {
    stopped: bool,
    key: Option<SecretKey>,
    private: Zeroizing<[u8; 32]>,
    public: [u8; P256_UNCOMPRESSED_LEN],
    max_depth: usize,
    max_payload: usize,
    queue: VecDeque<Zeroizing<Vec<u8>>>,
    pins: HashMap<[u8; 32], String>,
    require_auth: bool,
    consumed: HashMap<[u8; 32], i64>,
    consumed_order: VecDeque<[u8; 32]>,
    leases: HashMap<[u8; 32], Lease>,
    lease_ms: i64,
    ack_in_flight: Option<u64>,
    next_ticket: u64,
}

/// The phone's sleep ingress queue: its P-256 key, trusted senders, local FIFO, relay leases and
/// replay record. A cloneable handle; clones share one queue.
#[derive(Clone)]
pub struct SleepIngressQueue {
    inner: Arc<Mutex<Inner>>,
}

impl std::fmt::Debug for SleepIngressQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SleepIngressQueue").finish_non_exhaustive()
    }
}

fn clamp_limits(max_depth: usize, max_payload: usize) -> (usize, usize) {
    let depth = match max_depth {
        0 => DEFAULT_QUEUE_MAX_DEPTH,
        d => d.min(HARD_QUEUE_MAX_DEPTH),
    };
    let payload = match max_payload {
        0 => DEFAULT_PAYLOAD_CAP,
        p => p.min(HARD_PAYLOAD_CAP),
    };
    (depth, payload)
}

/// Unpadded base64url length of `n` bytes.
fn b64url_len(n: usize) -> usize {
    (n * 4).div_ceil(3)
}

fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn decode_digest(s: &str) -> Option<[u8; 32]> {
    let raw = URL_SAFE_NO_PAD.decode(s.as_bytes()).ok()?;
    raw.as_slice().try_into().ok()
}

/// SHA-256 of a raw envelope (its relay digest).
pub fn envelope_digest(envelope: &[u8]) -> [u8; 32] {
    Sha256::digest(envelope).into()
}

fn derive_key(shared: &[u8; 32], eph: &[u8], recipient: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut salt = Vec::with_capacity(eph.len() + recipient.len());
    salt.extend_from_slice(eph);
    salt.extend_from_slice(recipient);
    hkdf_sha256_32(shared, &salt, HKDF_INFO)
}

fn unsigned_aad(eph: &[u8], recipient: &[u8]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(1 + eph.len() + recipient.len());
    aad.push(VERSION_UNSIGNED);
    aad.extend_from_slice(eph);
    aad.extend_from_slice(recipient);
    aad
}

fn signed_aad(sender: &[u8], eph: &[u8], recipient: &[u8]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(1 + sender.len() + eph.len() + recipient.len());
    aad.push(VERSION_SIGNED);
    aad.extend_from_slice(sender);
    aad.extend_from_slice(eph);
    aad.extend_from_slice(recipient);
    aad
}

fn signed_message(recipient: &[u8], sender: &[u8], eph: &[u8], nonce: &[u8], ct: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(
        SIG_PREFIX.len() + recipient.len() + 1 + sender.len() + eph.len() + nonce.len() + ct.len(),
    );
    m.extend_from_slice(SIG_PREFIX);
    m.extend_from_slice(recipient);
    m.push(VERSION_SIGNED);
    m.extend_from_slice(sender);
    m.extend_from_slice(eph);
    m.extend_from_slice(nonce);
    m.extend_from_slice(ct);
    m
}

struct Sealed {
    eph: [u8; P256_UNCOMPRESSED_LEN],
    recipient: [u8; P256_UNCOMPRESSED_LEN],
    nonce: [u8; GCM_NONCE_LEN],
    key: Zeroizing<[u8; 32]>,
}

fn seal_prepare(
    recipient_pub: &[u8],
    plaintext: &[u8],
    entropy: &mut dyn Entropy,
) -> Result<Sealed> {
    if plaintext.len() > HARD_PAYLOAD_CAP {
        return Err(SleepError::Invalid(
            "plaintext exceeds the hard payload cap",
        ));
    }
    let recipient =
        p256_public(recipient_pub).ok_or(SleepError::Invalid("bad recipient P-256 key"))?;
    let eph_key = p256_generate(entropy)?;
    let shared = p256_ecdh(&eph_key, &recipient);
    let eph = p256_uncompressed(&eph_key.public_key());
    let recipient = p256_uncompressed(&recipient);
    let key = derive_key(&shared, &eph, &recipient);
    let mut nonce = [0u8; GCM_NONCE_LEN];
    entropy.fill(&mut nonce)?;
    Ok(Sealed {
        eph,
        recipient,
        nonce,
        key,
    })
}

/// Seals `plaintext` for `recipient_pub` (65-byte uncompressed P-256) as a v1 (unsigned) envelope.
pub fn seal_sleep_envelope(recipient_pub: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    seal_sleep_envelope_with_entropy(recipient_pub, plaintext, &mut OsEntropy)
}

/// [seal_sleep_envelope] with an explicit randomness source (vectors and tests).
pub fn seal_sleep_envelope_with_entropy(
    recipient_pub: &[u8],
    plaintext: &[u8],
    entropy: &mut dyn Entropy,
) -> Result<Vec<u8>> {
    let s = seal_prepare(recipient_pub, plaintext, entropy)?;
    let ct = gcm_seal(
        &s.key,
        &s.nonce,
        &unsigned_aad(&s.eph, &s.recipient),
        plaintext,
    );
    let mut out = Vec::with_capacity(UNSIGNED_OVERHEAD + plaintext.len());
    out.push(VERSION_UNSIGNED);
    out.extend_from_slice(&s.eph);
    out.extend_from_slice(&s.nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Seals `plaintext` for `recipient_pub` as a v2 envelope signed by `sender`'s Ed25519 key.
pub fn seal_sleep_envelope_signed(
    recipient_pub: &[u8],
    sender: &PenIdentity,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    seal_sleep_envelope_signed_with_entropy(recipient_pub, sender, plaintext, &mut OsEntropy)
}

/// [seal_sleep_envelope_signed] with an explicit randomness source (vectors and tests).
pub fn seal_sleep_envelope_signed_with_entropy(
    recipient_pub: &[u8],
    sender: &PenIdentity,
    plaintext: &[u8],
    entropy: &mut dyn Entropy,
) -> Result<Vec<u8>> {
    let s = seal_prepare(recipient_pub, plaintext, entropy)?;
    let sender_pub = sender.sign_pub();
    let ct = gcm_seal(
        &s.key,
        &s.nonce,
        &signed_aad(sender_pub, &s.eph, &s.recipient),
        plaintext,
    );
    let sig = sender
        .sign_ed25519(&signed_message(
            &s.recipient,
            sender_pub,
            &s.eph,
            &s.nonce,
            &ct,
        ))
        .map_err(|_| SleepError::Argument("sender identity"))?;
    let mut out = Vec::with_capacity(SIGNED_OVERHEAD + plaintext.len());
    out.push(VERSION_SIGNED);
    out.extend_from_slice(sender_pub);
    out.extend_from_slice(&sig);
    out.extend_from_slice(&s.eph);
    out.extend_from_slice(&s.nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn canonical(op: &str, fields: &[&str]) -> Vec<u8> {
    let mut out = format!("pen-sleep-ingress/1 {op}").into_bytes();
    for f in fields {
        out.push(0);
        out.extend_from_slice(f.as_bytes());
    }
    out
}

/// The bytes the phone signs for `POST /v1/sleep-ingress/{deviceId}` (Go `SleepIngressPostMessage`).
pub fn post_message(
    device_id: &str,
    account_id: &str,
    envelope_sha256_b64: &str,
    ts_ms: i64,
) -> Vec<u8> {
    canonical(
        "post",
        &[
            device_id,
            account_id,
            envelope_sha256_b64,
            &ts_ms.to_string(),
        ],
    )
}

/// The bytes the phone signs for `GET /v1/sleep-ingress/{deviceId}` (Go `SleepIngressPullMessage`).
pub fn pull_message(
    device_id: &str,
    account_id: &str,
    cursor: &str,
    limit: usize,
    ts_ms: i64,
) -> Vec<u8> {
    canonical(
        "pull",
        &[
            device_id,
            account_id,
            cursor,
            &limit.to_string(),
            &ts_ms.to_string(),
        ],
    )
}

/// The bytes the phone signs for `POST /v1/sleep-ingress/{deviceId}/ack` (Go `SleepIngressAckMessage`).
pub fn ack_message(device_id: &str, account_id: &str, ack_ids_csv: &str, ts_ms: i64) -> Vec<u8> {
    canonical(
        "ack",
        &[device_id, account_id, ack_ids_csv, &ts_ms.to_string()],
    )
}

/// A relay envelope id: 1..=128 of `[A-Za-z0-9_.:-]`, never containing `..`.
pub fn valid_envelope_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ENVELOPE_ID_LEN
        && !id.contains("..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
}

/// A relay cursor: at most 256 printable ASCII characters without spaces.
pub fn valid_cursor(cursor: &str) -> bool {
    cursor.len() <= MAX_CURSOR_LEN && cursor.bytes().all(|c| (0x21..=0x7e).contains(&c))
}

/// Splits an ACK list: trimmed, valid ids, duplicates dropped, at most 256 entries.
pub fn parse_ack_ids(csv: &str) -> Result<Vec<String>> {
    if csv.trim().is_empty() {
        return Err(SleepError::Argument(
            "at least one envelope id is required to ack",
        ));
    }
    let parts: Vec<&str> = csv.split(',').collect();
    if parts.len() > HARD_QUEUE_MAX_DEPTH {
        return Err(SleepError::Argument("ack batch exceeds 256 ids"));
    }
    let mut seen = HashSet::with_capacity(parts.len());
    let mut ids = Vec::with_capacity(parts.len());
    for part in parts {
        let id = part.trim();
        if !valid_envelope_id(id) {
            return Err(SleepError::Argument("invalid sleep envelope id"));
        }
        if seen.insert(id) {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}

/// Parses a relay pull response body: at most 4 MiB, exact member names, no trailing data, at most
/// `limit` envelopes.
pub fn parse_pull_response(body: &[u8], limit: usize) -> Result<PullResponse> {
    if body.len() > MAX_RELAY_RESPONSE_BYTES {
        return Err(SleepError::Invalid("relay response exceeds its size bound"));
    }
    let parsed: PullResponse = serde_json::from_slice(body)
        .map_err(|_| SleepError::Invalid("malformed relay pull response"))?;
    if parsed.envelopes.as_ref().is_some_and(|e| e.len() > limit) {
        return Err(SleepError::Invalid(
            "relay returned more envelopes than requested",
        ));
    }
    Ok(parsed)
}

#[derive(Serialize)]
struct StateOut<'a> {
    version: i64,
    #[serde(rename = "privateKey")]
    private_key: &'a str,
    consumed: Vec<ConsumedOut>,
}

#[derive(Serialize)]
struct ConsumedOut {
    digest: String,
    at: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateIn {
    #[serde(default)]
    version: i64,
    #[serde(
        rename = "privateKey",
        default,
        deserialize_with = "super::secret_string"
    )]
    private_key: Option<Zeroizing<String>>,
    #[serde(default)]
    consumed: Option<Vec<ConsumedIn>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsumedIn {
    #[serde(default)]
    digest: String,
    #[serde(default)]
    at: i64,
}

impl Inner {
    fn auth_required(&self) -> bool {
        self.require_auth || !self.pins.is_empty()
    }

    fn active(&self) -> Result<()> {
        if self.stopped {
            Err(SleepError::Stopped)
        } else {
            Ok(())
        }
    }

    /// Checks layout, bounds, trust and (v2) the signature; returns the parts to decrypt. Nothing is
    /// allocated before the length is known to be within the cap.
    fn validate<'e>(&self, env: &'e [u8]) -> Result<Parts<'e>> {
        let Some(&version) = env.first() else {
            return Err(SleepError::Invalid("empty envelope"));
        };
        match version {
            VERSION_UNSIGNED => {
                if self.auth_required() {
                    return Err(SleepError::Untrusted("unsigned v1 envelope rejected"));
                }
                if env.len() < UNSIGNED_OVERHEAD || env.len() > UNSIGNED_OVERHEAD + self.max_payload
                {
                    return Err(SleepError::Invalid("envelope length out of bounds"));
                }
                let eph = &env[1..1 + P256_UNCOMPRESSED_LEN];
                let nonce =
                    &env[1 + P256_UNCOMPRESSED_LEN..1 + P256_UNCOMPRESSED_LEN + GCM_NONCE_LEN];
                let ct = &env[1 + P256_UNCOMPRESSED_LEN + GCM_NONCE_LEN..];
                Ok(Parts {
                    sender: None,
                    eph,
                    nonce,
                    ct,
                })
            }
            VERSION_SIGNED => {
                if env.len() < SIGNED_OVERHEAD || env.len() > SIGNED_OVERHEAD + self.max_payload {
                    return Err(SleepError::Invalid("signed envelope length out of bounds"));
                }
                let mut off = 1;
                let sender: &[u8; 32] = env[off..off + ED25519_PUB_LEN]
                    .try_into()
                    .map_err(|_| SleepError::Invalid("sender key"))?;
                off += ED25519_PUB_LEN;
                let sig = &env[off..off + ED25519_SIG_LEN];
                off += ED25519_SIG_LEN;
                let eph = &env[off..off + P256_UNCOMPRESSED_LEN];
                off += P256_UNCOMPRESSED_LEN;
                let nonce = &env[off..off + GCM_NONCE_LEN];
                off += GCM_NONCE_LEN;
                let ct = &env[off..];
                if self.auth_required() && !self.pins.contains_key(sender) {
                    return Err(SleepError::Untrusted("sender key not trusted"));
                }
                verify_ed25519(
                    sender,
                    &signed_message(&self.public, sender, eph, nonce, ct),
                    sig,
                )
                .map_err(|_| SleepError::Untrusted("invalid sender signature"))?;
                Ok(Parts {
                    sender: Some(sender),
                    eph,
                    nonce,
                    ct,
                })
            }
            _ => Err(SleepError::Invalid("unsupported version")),
        }
    }

    fn open(&self, env: &[u8]) -> Result<Opened> {
        self.active()?;
        let key = self.key.as_ref().ok_or(SleepError::Stopped)?;
        let parts = self.validate(env)?;
        let eph = p256_public(parts.eph).ok_or(SleepError::Invalid("invalid ephemeral key"))?;
        let shared = p256_ecdh(key, &eph);
        let aead_key = derive_key(&shared, parts.eph, &self.public);
        let aad = match parts.sender {
            Some(sender) => signed_aad(sender, parts.eph, &self.public),
            None => unsigned_aad(parts.eph, &self.public),
        };
        let payload = gcm_open(&aead_key, parts.nonce, &aad, parts.ct)
            .ok_or(SleepError::Invalid("authentication failed"))?;
        if payload.len() > self.max_payload {
            return Err(SleepError::Invalid("plaintext exceeds payload cap"));
        }
        let sender = parts.sender.map(|k| VerifiedSender {
            sign_pub: *k,
            node_id: node_id(k),
        });
        Ok(Opened { payload, sender })
    }

    fn prune_consumed(&mut self, now_ms: i64) {
        let consumed = &mut self.consumed;
        self.consumed_order.retain(|d| {
            let keep = consumed
                .get(d)
                .is_some_and(|at| now_ms.saturating_sub(*at) < CONSUMED_TTL_MS);
            if !keep {
                consumed.remove(d);
            }
            keep
        });
    }

    fn record_consumed(&mut self, digest: [u8; 32], at_ms: i64) {
        if self.consumed.contains_key(&digest) {
            return;
        }
        if self.consumed_order.len() >= MAX_SEEN_DIGESTS
            && let Some(oldest) = self.consumed_order.pop_front()
        {
            self.consumed.remove(&oldest);
        }
        self.consumed.insert(digest, at_ms);
        self.consumed_order.push_back(digest);
    }

    /// Clears acking on this ticket's leases and expires them (redeliverable at once).
    fn roll_back(&mut self, ticket: u64, digests: &[[u8; 32]]) {
        for d in digests {
            if let Some(lease) = self.leases.get_mut(d)
                && lease.acking == Some(ticket)
            {
                lease.acking = None;
                lease.until_ms = i64::MIN;
            }
        }
        if self.ack_in_flight == Some(ticket) {
            self.ack_in_flight = None;
        }
    }
}

struct Parts<'e> {
    sender: Option<&'e [u8; 32]>,
    eph: &'e [u8],
    nonce: &'e [u8],
    ct: &'e [u8],
}

impl SleepIngressQueue {
    fn from_key(key: SecretKey, max_depth: usize, max_payload: usize) -> Self {
        let (max_depth, max_payload) = clamp_limits(max_depth, max_payload);
        let mut private = Zeroizing::new([0u8; 32]);
        private.copy_from_slice(&key.to_bytes());
        let public = p256_uncompressed(&key.public_key());
        Self {
            inner: Arc::new(Mutex::new(Inner {
                stopped: false,
                key: Some(key),
                private,
                public,
                max_depth,
                max_payload,
                queue: VecDeque::new(),
                pins: HashMap::new(),
                require_auth: false,
                consumed: HashMap::new(),
                consumed_order: VecDeque::new(),
                leases: HashMap::new(),
                lease_ms: 0,
                ack_in_flight: None,
                next_ticket: 1,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A queue with a fresh P-256 key. `0` limits take the defaults; larger ones are capped.
    pub fn generate(max_depth: usize, max_payload: usize) -> Result<Self> {
        Self::generate_with_entropy(max_depth, max_payload, &mut OsEntropy)
    }

    /// [Self::generate] with an explicit randomness source (vectors and tests).
    pub fn generate_with_entropy(
        max_depth: usize,
        max_payload: usize,
        entropy: &mut dyn Entropy,
    ) -> Result<Self> {
        Ok(Self::from_key(
            p256_generate(entropy)?,
            max_depth,
            max_payload,
        ))
    }

    /// A queue from a stored 32-byte P-256 scalar.
    pub fn from_private_key(private: &[u8], max_depth: usize, max_payload: usize) -> Result<Self> {
        let key = p256_secret(private).ok_or(SleepError::Argument("invalid P-256 private key"))?;
        Ok(Self::from_key(key, max_depth, max_payload))
    }

    /// Restores [Self::export_state] output, or a legacy raw 32-byte scalar. `now_ms` is the
    /// current time: a digest consumed in the future counts as consumed now, one consumed 30 days
    /// or more ago is forgotten.
    pub fn from_state(
        raw: &[u8],
        max_depth: usize,
        max_payload: usize,
        now_ms: i64,
    ) -> Result<Self> {
        if raw.len() == 32 {
            return Self::from_private_key(raw, max_depth, max_payload);
        }
        if raw.len() > MAX_STATE_BYTES {
            return Err(SleepError::State("state exceeds its size bound"));
        }
        let state: StateIn = serde_json::from_slice(raw)
            .map_err(|_| SleepError::State("invalid sleep ingress state"))?;
        let consumed = state.consumed.unwrap_or_default();
        if state.version != STATE_VERSION || consumed.len() > MAX_SEEN_DIGESTS {
            return Err(SleepError::State(
                "unsupported or oversized sleep ingress state",
            ));
        }
        let private = match state.private_key {
            Some(s) => Zeroizing::new(
                STANDARD
                    .decode(s.as_bytes())
                    .map_err(|_| SleepError::State("private key encoding"))?,
            ),
            None => Zeroizing::new(Vec::new()),
        };
        let queue = Self::from_private_key(&private, max_depth, max_payload)?;
        {
            let mut inner = queue.lock();
            for item in consumed {
                let Some(digest) = decode_digest(&item.digest) else {
                    return Err(SleepError::State("invalid consumed digest"));
                };
                if item.at <= 0 {
                    return Err(SleepError::State("invalid consumed digest"));
                }
                let at = item.at.min(now_ms);
                if inner.consumed.contains_key(&digest) {
                    return Err(SleepError::State("duplicate consumed digest"));
                }
                if now_ms.saturating_sub(at) >= CONSUMED_TTL_MS {
                    continue;
                }
                inner.record_consumed(digest, at);
            }
        }
        Ok(queue)
    }

    /// The private key and the consumed digests (at most 4096, younger than 30 days at `now_ms`),
    /// as the bytes Go's `ExportState` writes. Store it securely after each ACK.
    pub fn export_state(&self, now_ms: i64) -> Result<Zeroizing<Vec<u8>>> {
        let mut inner = self.lock();
        inner.active()?;
        inner.prune_consumed(now_ms);
        let private = Zeroizing::new(STANDARD.encode(inner.private.as_ref()));
        let consumed = inner
            .consumed_order
            .iter()
            .map(|d| ConsumedOut {
                digest: b64url(d),
                at: inner.consumed.get(d).copied().unwrap_or_default(),
            })
            .collect();
        to_go_json(&StateOut {
            version: STATE_VERSION,
            private_key: &private,
            consumed,
        })
        .map_err(|_| SleepError::State("encode"))
    }

    /// The 65-byte uncompressed public key (`None` after stop).
    pub fn public_key(&self) -> Option<[u8; P256_UNCOMPRESSED_LEN]> {
        let inner = self.lock();
        (!inner.stopped).then_some(inner.public)
    }

    /// The public key, unpadded base64url (`None` after stop).
    pub fn public_key_b64(&self) -> Option<String> {
        self.public_key().map(|k| b64url(&k))
    }

    /// The 32-byte private scalar for secure storage (`None` after stop).
    pub fn private_key(&self) -> Option<Zeroizing<[u8; 32]>> {
        let inner = self.lock();
        (!inner.stopped).then(|| inner.private.clone())
    }

    /// Trusts `sign_pub` as the sender whose nodeId is `node_id`. Refused, with nothing changed,
    /// unless `node_id` is a well-formed nodeId equal to the hash of `sign_pub`.
    pub fn pin_sender(&self, node_id_claim: &str, sign_pub: &[u8]) -> Result<()> {
        let key: [u8; 32] = sign_pub
            .try_into()
            .map_err(|_| SleepError::Argument("sender key must be a 32-byte Ed25519 public key"))?;
        if !valid_node_id(node_id_claim) || node_id(&key) != node_id_claim {
            return Err(SleepError::PinMismatch);
        }
        if ed25519_dalek::VerifyingKey::from_bytes(&key).is_err() {
            return Err(SleepError::Argument("sender key is not an Ed25519 point"));
        }
        let mut inner = self.lock();
        inner.active()?;
        inner.pins.insert(key, node_id_claim.to_owned());
        Ok(())
    }

    /// Requires every envelope to be signed by a pinned sender, even before any pin exists.
    pub fn require_authenticated_sender(&self, require: bool) -> Result<()> {
        let mut inner = self.lock();
        inner.active()?;
        inner.require_auth = require;
        Ok(())
    }

    /// Configures the relay lease (0 = 30 s, at most 1 h).
    pub fn set_lease_duration_ms(&self, ms: i64) -> Result<()> {
        if !(0..=MAX_LEASE_MS).contains(&ms) {
            return Err(SleepError::Argument("invalid sleep ingress lease duration"));
        }
        let mut inner = self.lock();
        inner.active()?;
        inner.lease_ms = ms;
        Ok(())
    }

    /// Number of locally buffered envelopes.
    pub fn pending_count(&self) -> usize {
        self.lock().queue.len()
    }

    /// Validates (bounds, trust, signature, ephemeral key) and buffers an envelope.
    pub fn enqueue_encrypted(&self, envelope: &[u8]) -> Result<()> {
        let mut inner = self.lock();
        inner.active()?;
        let parts = inner.validate(envelope)?;
        p256_public(parts.eph).ok_or(SleepError::Invalid("invalid ephemeral P-256 key"))?;
        if inner.queue.len() >= inner.max_depth {
            return Err(SleepError::QueueFull);
        }
        inner.queue.push_back(Zeroizing::new(envelope.to_vec()));
        Ok(())
    }

    /// Pops and opens the next buffered envelope; `Ok(None)` when empty.
    pub fn drain_next(&self) -> Result<Option<Opened>> {
        let mut inner = self.lock();
        inner.active()?;
        let Some(env) = inner.queue.pop_front() else {
            return Ok(None);
        };
        inner.open(&env).map(Some)
    }

    /// Pops and opens every buffered envelope with the trust in force now; a bad one is counted and
    /// never drops the others.
    pub fn drain(&self) -> Result<DrainResult> {
        let mut inner = self.lock();
        inner.active()?;
        let batch: Vec<_> = inner.queue.drain(..).collect();
        let mut out = DrainResult {
            items: Vec::with_capacity(batch.len()),
            ..DrainResult::default()
        };
        for env in batch {
            match inner.open(&env) {
                Ok(item) => out.items.push(item),
                Err(e) => {
                    out.rejected += 1;
                    out.last_error = Some(e);
                }
            }
        }
        Ok(out)
    }

    /// Verifies and opens one envelope without buffering it.
    pub fn open_sealed(&self, envelope: &[u8]) -> Result<Opened> {
        self.lock().open(envelope)
    }

    /// [Self::open_sealed] of an unpadded base64url envelope; its length is checked before decoding.
    pub fn open_sealed_b64(&self, envelope_b64: &str) -> Result<Opened> {
        if envelope_b64.is_empty() {
            return Err(SleepError::Invalid("empty base64url envelope"));
        }
        let inner = self.lock();
        inner.active()?;
        if envelope_b64.len() > b64url_len(SIGNED_OVERHEAD + inner.max_payload) {
            return Err(SleepError::Invalid("base64url envelope exceeds its cap"));
        }
        let raw = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(envelope_b64.as_bytes())
                .map_err(|_| SleepError::Invalid("invalid base64url encoding"))?,
        );
        inner.open(&raw)
    }

    /// The batch size to request from the relay for a caller's `limit` (0 or too large = the queue
    /// depth, never above 256).
    pub fn effective_pull_limit(&self, limit: usize) -> usize {
        let depth = self.lock().max_depth;
        if limit == 0 || limit > depth {
            depth
        } else {
            limit
        }
        .min(HARD_QUEUE_MAX_DEPTH)
    }

    /// Verifies, opens and leases a relay batch for `binding`. Refuses to run unless a sender is
    /// pinned. Per item: a bad id, a duplicate id, an oversized or undecodable envelope, a consumed
    /// digest (replay), a lease of another binding and an envelope that fails to open are rejected;
    /// an item under a live or in-flight lease is skipped; anything else is delivered and leased
    /// until `now_ms` + the lease duration (an expired lease of the same binding is renewed).
    pub fn accept_relay_batch(
        &self,
        binding: &RelayBinding,
        envelopes: &[RelayEnvelope],
        now_ms: i64,
    ) -> Result<RelayBatch> {
        if binding.base.is_empty()
            || binding.account.is_empty()
            || binding.device.is_empty()
            || binding.identity.is_empty()
        {
            return Err(SleepError::Argument("relay binding"));
        }
        if envelopes.len() > HARD_QUEUE_MAX_DEPTH {
            return Err(SleepError::Invalid("relay batch exceeds 256 envelopes"));
        }
        let mut inner = self.lock();
        inner.active()?;
        if inner.pins.is_empty() {
            return Err(SleepError::AuthNotConfigured);
        }
        let max_encoded = b64url_len(SIGNED_OVERHEAD + inner.max_payload);
        let lease_ms = if inner.lease_ms == 0 {
            DEFAULT_LEASE_MS
        } else {
            inner.lease_ms
        };
        let mut out = RelayBatch::default();
        let mut seen_ids = HashSet::with_capacity(envelopes.len());
        let reject = |out: &mut RelayBatch, id: Option<&str>, err: String| {
            out.rejected += 1;
            if let Some(id) = id {
                out.rejected_ids.push(id.to_owned());
            }
            out.last_error = Some(err);
        };
        for wire in envelopes {
            if !valid_envelope_id(&wire.id) {
                reject(&mut out, None, "invalid relay envelope id".into());
                continue;
            }
            if !seen_ids.insert(wire.id.as_str()) {
                reject(
                    &mut out,
                    Some(&wire.id),
                    "duplicate relay envelope id".into(),
                );
                continue;
            }
            if wire.envelope.is_empty() || wire.envelope.len() > max_encoded {
                reject(
                    &mut out,
                    Some(&wire.id),
                    SleepError::Invalid("encoded envelope size out of bounds").to_string(),
                );
                continue;
            }
            let Ok(raw) = URL_SAFE_NO_PAD
                .decode(wire.envelope.as_bytes())
                .map(Zeroizing::new)
            else {
                reject(
                    &mut out,
                    Some(&wire.id),
                    SleepError::Invalid("invalid base64url encoding").to_string(),
                );
                continue;
            };
            let digest = envelope_digest(&raw);
            inner.prune_consumed(now_ms);
            if inner.consumed.contains_key(&digest) {
                reject(&mut out, Some(&wire.id), SleepError::Replay.to_string());
                continue;
            }
            if let Some(lease) = inner.leases.get(&digest) {
                if lease.binding != *binding {
                    reject(
                        &mut out,
                        Some(&wire.id),
                        SleepError::LeaseConflict.to_string(),
                    );
                    continue;
                }
                if lease.acking.is_some() || now_ms < lease.until_ms {
                    out.leased += 1;
                    continue;
                }
            }
            if inner.leases.len() >= MAX_SEEN_DIGESTS {
                inner
                    .leases
                    .retain(|_, l| l.acking.is_some() || now_ms < l.until_ms);
            }
            if inner.leases.len() >= MAX_SEEN_DIGESTS && !inner.leases.contains_key(&digest) {
                reject(&mut out, Some(&wire.id), SleepError::LeaseLimit.to_string());
                continue;
            }
            match inner.open(&raw) {
                Ok(opened) => {
                    let Some(sender) = opened.sender else {
                        reject(
                            &mut out,
                            Some(&wire.id),
                            SleepError::Untrusted("unsigned v1 envelope rejected").to_string(),
                        );
                        continue;
                    };
                    inner.leases.insert(
                        digest,
                        Lease {
                            binding: binding.clone(),
                            relay_id: wire.id.clone(),
                            until_ms: now_ms.saturating_add(lease_ms),
                            acking: None,
                        },
                    );
                    out.items.push(RelayItem {
                        id: wire.id.clone(),
                        payload: opened.payload,
                        sender,
                        digest: b64url(&digest),
                    });
                }
                Err(e) => reject(&mut out, Some(&wire.id), e.to_string()),
            }
        }
        Ok(out)
    }

    /// Starts acknowledging delivered digests (comma-separated, base64url) for `binding`. The whole
    /// batch is checked before anything changes: an unknown lease, a lease of another binding or a
    /// lease that ran out (`now_ms >= until`) refuses it. Consumed digests are skipped; `None` when
    /// nothing is left. One ticket at a time per queue.
    pub fn begin_ack(
        &self,
        binding: &RelayBinding,
        digest_csv: &str,
        now_ms: i64,
    ) -> Result<Option<AckTicket>> {
        let ids = parse_ack_ids(digest_csv)?;
        let mut digests = Vec::with_capacity(ids.len());
        for id in &ids {
            digests.push(
                decode_digest(id).ok_or(SleepError::Argument("invalid sleep ingress digest"))?,
            );
        }
        let mut inner = self.lock();
        inner.active()?;
        if inner.ack_in_flight.is_some() {
            return Err(SleepError::AckInFlight);
        }
        let mut pending = Vec::with_capacity(digests.len());
        let mut relay_ids = Vec::with_capacity(digests.len());
        for d in digests {
            if inner.consumed.contains_key(&d) || pending.contains(&d) {
                continue;
            }
            let lease = inner.leases.get(&d).ok_or(SleepError::LeaseUnknown)?;
            if lease.binding != *binding {
                return Err(SleepError::LeaseConflict);
            }
            if lease.acking.is_some() {
                return Err(SleepError::AckInFlight);
            }
            if now_ms >= lease.until_ms {
                return Err(SleepError::LeaseExpired);
            }
            relay_ids.push(lease.relay_id.clone());
            pending.push(d);
        }
        if pending.is_empty() {
            return Ok(None);
        }
        let id = inner.next_ticket;
        inner.next_ticket = inner.next_ticket.wrapping_add(1);
        for d in &pending {
            if let Some(lease) = inner.leases.get_mut(d) {
                lease.acking = Some(id);
            }
        }
        inner.ack_in_flight = Some(id);
        Ok(Some(AckTicket {
            inner: Arc::clone(&self.inner),
            id,
            digests: pending,
            relay_ids,
            done: false,
        }))
    }

    /// Makes a delivered, unacknowledged digest redeliverable at once.
    pub fn release_lease(&self, digest_b64: &str) -> Result<()> {
        let digest = decode_digest(digest_b64)
            .ok_or(SleepError::Argument("invalid sleep ingress digest"))?;
        let mut inner = self.lock();
        inner.active()?;
        match inner.leases.get_mut(&digest) {
            Some(lease) if lease.acking.is_none() => {
                lease.until_ms = i64::MIN;
                Ok(())
            }
            _ => Err(SleepError::LeaseUnavailable),
        }
    }

    /// Stops the queue: zeroizes the private key and buffered envelopes and forgets every pin,
    /// lease and digest. Every later call returns [SleepError::Stopped].
    pub fn stop(&self) {
        let mut inner = self.lock();
        inner.stopped = true;
        inner.key = None;
        inner.private.zeroize();
        inner.public.zeroize();
        inner.queue.clear();
        inner.pins.clear();
        inner.consumed.clear();
        inner.consumed_order.clear();
        inner.leases.clear();
        inner.ack_in_flight = None;
    }
}

/// An acknowledgement in flight: send [Self::relay_ids_csv] to the relay's ACK endpoint, then call
/// [Self::finish]. Dropping it unfinished (a cancelled future, an early return) rolls the leases
/// back exactly like `finish(false)`.
#[must_use = "finish the ticket after the relay answers; dropping it rolls the ACK back"]
pub struct AckTicket {
    inner: Arc<Mutex<Inner>>,
    id: u64,
    digests: Vec<[u8; 32]>,
    relay_ids: Vec<String>,
    done: bool,
}

impl std::fmt::Debug for AckTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AckTicket")
            .field("relay_ids", &self.relay_ids)
            .finish_non_exhaustive()
    }
}

impl AckTicket {
    /// The relay envelope ids to acknowledge, in batch order.
    pub fn relay_ids(&self) -> &[String] {
        &self.relay_ids
    }

    /// The relay ids joined with commas: the list the ACK request signs (see [ack_message]).
    pub fn relay_ids_csv(&self) -> String {
        self.relay_ids.join(",")
    }

    /// The digests this ticket covers, base64url.
    pub fn digests(&self) -> Vec<String> {
        self.digests.iter().map(|d| b64url(d)).collect()
    }

    /// Completes the ACK. `delivered`: the relay accepted it, so the digests are recorded as
    /// consumed at `now_ms` (even if the lease ran out meanwhile) and their leases dropped.
    /// Otherwise the leases are expired so the next pull delivers them again. After the queue
    /// stopped this changes nothing and returns [SleepError::Stopped].
    pub fn finish(mut self, delivered: bool, now_ms: i64) -> Result<()> {
        self.done = true;
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.active()?;
        if !delivered {
            inner.roll_back(self.id, &self.digests);
            return Ok(());
        }
        for d in &self.digests {
            if inner
                .leases
                .get(d)
                .is_some_and(|l| l.acking == Some(self.id))
            {
                inner.leases.remove(d);
                inner.record_consumed(*d, now_ms);
            }
        }
        if inner.ack_in_flight == Some(self.id) {
            inner.ack_in_flight = None;
        }
        Ok(())
    }
}

impl Drop for AckTicket {
    fn drop(&mut self) {
        if !self.done {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if !inner.stopped {
                inner.roll_back(self.id, &self.digests);
            }
        }
    }
}
