//! Offline trust outbox v3, the phone side of `pen/internal/phoneoracle/offline.go` (host side:
//! `goat2-host-mesh` `offline_trust::envelope`), as a pure core.
//!
//! Header (big endian): `3 | kind | seq u64 | issued_ms u64 | expires_ms u64 | key_epoch u32 |`
//! three times `u16 len | utf8 id` (device id, host node id, request id; 1..=128 bytes each).
//!
//! - Downlink (host to phone, kinds 1 message and 2 uplink key grant):
//!   `header | signer(32) | eph(65) | nonce(12) | ciphertext+tag | sig(64)`; key = HKDF-SHA256(ECDH(eph,
//!   recipient), salt = eph | recipient, info `goat-offline-trust-v3/downlink`); AAD = `AAD_PREFIX |
//!   header | signer | eph | recipient`; signature over `SIG_PREFIX | recipient | everything before
//!   the signature`, checked against the pinned host key before any decryption.
//! - Uplink (phone to host, kind 3 approval): `header | signer(32) | salt(32) | nonce(12) |
//!   ciphertext+tag | sig(64)`; key = HKDF-SHA256(uplink key, salt, info
//!   `goat-offline-trust-v3/uplink`); AAD = `AAD_PREFIX | header | signer`; signature over
//!   `SIG_PREFIX | everything before the signature`.
//! - Sealed state (snapshot v1): `nonce(12) | AES-256-GCM(JSON state, aad
//!   "goat-offline-outbox-state-v1")` under a 32-byte data key; the JSON is byte-identical to Go's.
//!
//! The outbox holds at most 256 approvals of at most 64 KiB, answers a request once (first reply
//! wins, remembered 7 days), applies a host message only on [OfflineOutbox::commit_downlink], and
//! after [OfflineOutbox::revoke] keeps only a tombstone.

use std::collections::BTreeMap;
use std::sync::Arc;

use p256::SecretKey;
use serde::{Deserialize, Deserializer, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::{
    Entropy, GCM_NONCE_LEN, GCM_TAG_LEN, MapOnly, OsEntropy, P256_UNCOMPRESSED_LEN, gcm_open,
    gcm_seal, go_bytes, hkdf_sha256_32, objects_max_256, p256_ecdh, p256_public, p256_secret,
    p256_uncompressed, to_go_json,
};
use crate::pen::identity::{PenIdentity, verify_ed25519};

/// A host-to-phone message.
pub const KIND_MESSAGE: u8 = 1;
/// A host-to-phone uplink key grant: `epoch(4) | uplink key(32)`.
pub const KIND_UPLINK_KEY_GRANT: u8 = 2;
/// A phone-to-host approval.
pub const KIND_APPROVAL: u8 = 3;
/// Most queued approvals.
pub const MAX_QUEUE_ENTRIES: usize = 256;
/// Largest plaintext payload.
pub const MAX_PAYLOAD: usize = 64 << 10;
/// Longest lifetime an envelope may claim (7 days).
pub const MAX_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

const ENVELOPE_VERSION: u8 = 3;
const MAX_ID_LEN: usize = 128;
const FIXED_HEADER_LEN: usize = 1 + 1 + 8 + 8 + 8 + 4;
const ED25519_PUB_LEN: usize = 32;
const ED25519_SIG_LEN: usize = 64;
const UPLINK_SALT_LEN: usize = 32;
const UPLINK_KEY_LEN: usize = 32;
const AAD_PREFIX: &[u8] = b"goat-offline-trust-v3-aad\0";
const SIG_PREFIX: &[u8] = b"goat-offline-trust-v3-sig\0";
const DOWNLINK_INFO: &[u8] = b"goat-offline-trust-v3/downlink";
const UPLINK_INFO: &[u8] = b"goat-offline-trust-v3/uplink";
const STATE_AAD: &[u8] = b"goat-offline-outbox-state-v1";
const STATE_VERSION: i64 = 1;
const MAX_SEEN_DOWN: usize = 4096;

/// Outbox failures, one per Go sentinel.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OutboxError {
    #[error("offline outbox: invalid envelope: {0}")]
    Invalid(&'static str),
    #[error("offline outbox: untrusted envelope signer")]
    Untrusted,
    #[error("offline outbox: envelope failed authenticated decryption")]
    Tampered,
    #[error("offline outbox: envelope addressed to another device or host")]
    Misaddressed,
    #[error("offline outbox: envelope expired")]
    Expired,
    #[error("offline outbox: replayed envelope")]
    Replay,
    #[error("offline outbox: outbox is full")]
    QueueFull,
    #[error("offline outbox: payload too large")]
    PayloadTooLarge,
    #[error("offline outbox: request already answered")]
    AlreadyAnswered,
    #[error("offline outbox: revoked")]
    Revoked,
    #[error("offline outbox: data key lost")]
    SealedKeyLost,
    #[error("offline outbox: no uplink key granted")]
    NoUplinkKey,
    #[error("offline outbox: stale key epoch")]
    StaleKey,
    #[error("offline outbox: unknown or expired lease")]
    UnknownLease,
    #[error("offline outbox: randomness source failed")]
    Entropy,
}

type Result<T> = std::result::Result<T, OutboxError>;

impl From<super::EntropyError> for OutboxError {
    fn from(_: super::EntropyError) -> Self {
        Self::Entropy
    }
}

/// An envelope header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub kind: u8,
    pub seq: u64,
    pub issued_ms: u64,
    pub expires_ms: u64,
    pub epoch: u32,
    pub device_id: String,
    pub host_id: String,
    pub request_id: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_LEN
}

impl Header {
    fn validate(&self) -> Result<()> {
        if !(KIND_MESSAGE..=KIND_APPROVAL).contains(&self.kind) {
            return Err(OutboxError::Invalid("unknown kind"));
        }
        if !valid_id(&self.device_id) || !valid_id(&self.host_id) || !valid_id(&self.request_id) {
            return Err(OutboxError::Invalid("id is empty or too long"));
        }
        if self.seq == 0 {
            return Err(OutboxError::Invalid("sequence starts at 1"));
        }
        if self.expires_ms <= self.issued_ms || self.expires_ms - self.issued_ms > MAX_TTL_MS as u64
        {
            return Err(OutboxError::Invalid("expiry outside the allowed window"));
        }
        Ok(())
    }

    /// The header bytes (validated first).
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut out = Vec::with_capacity(
            FIXED_HEADER_LEN
                + 6
                + self.device_id.len()
                + self.host_id.len()
                + self.request_id.len(),
        );
        out.push(ENVELOPE_VERSION);
        out.push(self.kind);
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&self.issued_ms.to_be_bytes());
        out.extend_from_slice(&self.expires_ms.to_be_bytes());
        out.extend_from_slice(&self.epoch.to_be_bytes());
        for id in [&self.device_id, &self.host_id, &self.request_id] {
            // validate() bounds every id to 128 bytes
            out.extend_from_slice(&(id.len() as u16).to_be_bytes());
            out.extend_from_slice(id.as_bytes());
        }
        Ok(out)
    }

    /// Decodes and validates the header at the start of `buf`; returns it and its length. The
    /// header is untrusted until the envelope's signature verified.
    pub fn decode(buf: &[u8]) -> Result<(Self, usize)> {
        if buf.len() < FIXED_HEADER_LEN {
            return Err(OutboxError::Invalid("truncated header"));
        }
        if buf[0] != ENVELOPE_VERSION {
            return Err(OutboxError::Invalid("unsupported version"));
        }
        let u64_at = |i: usize| u64::from_be_bytes(buf[i..i + 8].try_into().unwrap_or([0; 8]));
        let mut at = FIXED_HEADER_LEN;
        let mut ids: [String; 3] = Default::default();
        for slot in &mut ids {
            if buf.len() < at + 2 {
                return Err(OutboxError::Invalid("truncated header"));
            }
            let n = u16::from_be_bytes([buf[at], buf[at + 1]]) as usize;
            at += 2;
            if n > MAX_ID_LEN || buf.len() < at + n {
                return Err(OutboxError::Invalid("truncated or oversized id"));
            }
            *slot = String::from_utf8(buf[at..at + n].to_vec())
                .map_err(|_| OutboxError::Invalid("id is empty or too long"))?;
            at += n;
        }
        let [device_id, host_id, request_id] = ids;
        let h = Header {
            kind: buf[1],
            seq: u64_at(2),
            issued_ms: u64_at(10),
            expires_ms: u64_at(18),
            epoch: u32::from_be_bytes([buf[26], buf[27], buf[28], buf[29]]),
            device_id,
            host_id,
            request_id,
        };
        h.validate()?;
        Ok((h, at))
    }
}

fn aad(parts: &[&[u8]]) -> Vec<u8> {
    let mut out =
        Vec::with_capacity(AAD_PREFIX.len() + parts.iter().map(|p| p.len()).sum::<usize>());
    out.extend_from_slice(AAD_PREFIX);
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

/// Seals a phone-to-host approval under the granted uplink key, signed by `signer`.
pub fn seal_uplink(
    signer: &PenIdentity,
    uplink_key: &[u8; 32],
    header: &Header,
    plaintext: &[u8],
    entropy: &mut dyn Entropy,
) -> Result<Vec<u8>> {
    if header.kind != KIND_APPROVAL {
        return Err(OutboxError::Invalid("not an uplink kind"));
    }
    if plaintext.len() > MAX_PAYLOAD {
        return Err(OutboxError::PayloadTooLarge);
    }
    let hdr = header.encode()?;
    let mut salt = [0u8; UPLINK_SALT_LEN];
    entropy.fill(&mut salt)?;
    let key = hkdf_sha256_32(uplink_key, &salt, UPLINK_INFO);
    let mut nonce = [0u8; GCM_NONCE_LEN];
    entropy.fill(&mut nonce)?;
    let signer_pub = signer.sign_pub();
    let ct = gcm_seal(&key, &nonce, &aad(&[&hdr, signer_pub]), plaintext);
    let mut out = Vec::with_capacity(
        hdr.len() + ED25519_PUB_LEN + UPLINK_SALT_LEN + GCM_NONCE_LEN + ct.len() + ED25519_SIG_LEN,
    );
    out.extend_from_slice(&hdr);
    out.extend_from_slice(signer_pub);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    let mut msg = Vec::with_capacity(SIG_PREFIX.len() + out.len());
    msg.extend_from_slice(SIG_PREFIX);
    msg.extend_from_slice(&out);
    let sig = signer
        .sign_ed25519(&msg)
        .map_err(|_| OutboxError::Invalid("signer identity"))?;
    out.extend_from_slice(&sig);
    Ok(out)
}

/// Verifies (the pinned host key first, then its signature) and decrypts a host-to-phone envelope.
pub fn open_downlink(
    recipient: &SecretKey,
    host_sign_pub: &[u8; 32],
    envelope: &[u8],
) -> Result<(Header, Zeroizing<Vec<u8>>)> {
    let (h, at) = Header::decode(envelope)?;
    if h.kind != KIND_MESSAGE && h.kind != KIND_UPLINK_KEY_GRANT {
        return Err(OutboxError::Invalid("not a downlink kind"));
    }
    let fixed = at
        + ED25519_PUB_LEN
        + P256_UNCOMPRESSED_LEN
        + GCM_NONCE_LEN
        + GCM_TAG_LEN
        + ED25519_SIG_LEN;
    if envelope.len() < fixed {
        return Err(OutboxError::Invalid("truncated envelope"));
    }
    // A ciphertext longer than the payload cap could never be accepted; refuse it before any work.
    if envelope.len() - fixed > MAX_PAYLOAD {
        return Err(OutboxError::PayloadTooLarge);
    }
    let signer = &envelope[at..at + ED25519_PUB_LEN];
    if signer != host_sign_pub {
        return Err(OutboxError::Untrusted);
    }
    let recipient_pub = p256_uncompressed(&recipient.public_key());
    let (body, sig) = envelope.split_at(envelope.len() - ED25519_SIG_LEN);
    let mut msg = Vec::with_capacity(SIG_PREFIX.len() + recipient_pub.len() + body.len());
    msg.extend_from_slice(SIG_PREFIX);
    msg.extend_from_slice(&recipient_pub);
    msg.extend_from_slice(body);
    verify_ed25519(host_sign_pub, &msg, sig).map_err(|_| OutboxError::Untrusted)?;
    let eph_bytes = &body[at + ED25519_PUB_LEN..at + ED25519_PUB_LEN + P256_UNCOMPRESSED_LEN];
    let sealed = &body[at + ED25519_PUB_LEN + P256_UNCOMPRESSED_LEN..];
    let eph = p256_public(eph_bytes).ok_or(OutboxError::Invalid("bad ephemeral key"))?;
    let shared = p256_ecdh(recipient, &eph);
    let mut salt = Vec::with_capacity(2 * P256_UNCOMPRESSED_LEN);
    salt.extend_from_slice(eph_bytes);
    salt.extend_from_slice(&recipient_pub);
    let key = hkdf_sha256_32(shared.as_ref(), &salt, DOWNLINK_INFO);
    let (nonce, ct) = sealed.split_at(GCM_NONCE_LEN);
    let pt = gcm_open(
        &key,
        nonce,
        &aad(&[&body[..at], signer, eph_bytes, &recipient_pub]),
        ct,
    )
    .ok_or(OutboxError::Tampered)?;
    if pt.len() > MAX_PAYLOAD {
        return Err(OutboxError::PayloadTooLarge);
    }
    Ok((h, pt))
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

fn null_default<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    seq: i64,
    #[serde(default)]
    epoch: u32,
    #[serde(rename = "requestId", default)]
    request_id: String,
    #[serde(with = "go_bytes", default)]
    envelope: Zeroizing<Vec<u8>>,
    #[serde(rename = "expiresMs", default)]
    expires_ms: i64,
    #[serde(
        rename = "leaseToken",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    lease_token: String,
    #[serde(rename = "leaseUntilMs", default, skip_serializing_if = "is_zero_i64")]
    lease_until_ms: i64,
}

/// Field order, names and omitempty follow Go's `offlineState` so the JSON is byte-identical.
#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    v: i64,
    #[serde(rename = "deviceId", default)]
    device_id: String,
    #[serde(rename = "hostNodeId", default)]
    host_node_id: String,
    #[serde(rename = "recipientPriv", with = "go_bytes", default)]
    recipient_priv: Zeroizing<Vec<u8>>,
    #[serde(rename = "hostSignPub", with = "go_bytes", default)]
    host_sign_pub: Zeroizing<Vec<u8>>,
    #[serde(rename = "uplinkEpoch", default)]
    uplink_epoch: u32,
    #[serde(
        rename = "uplinkKey",
        with = "go_bytes",
        default,
        skip_serializing_if = "is_empty_bytes"
    )]
    uplink_key: Zeroizing<Vec<u8>>,
    #[serde(rename = "nextSeq", default)]
    next_seq: i64,
    #[serde(
        rename = "seenDown",
        default,
        deserialize_with = "null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    seen_down: Vec<u64>,
    #[serde(rename = "downFloor", default)]
    down_floor: u64,
    #[serde(
        default,
        deserialize_with = "null_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    answered: BTreeMap<String, i64>,
    #[serde(
        default,
        deserialize_with = "objects_max_256",
        skip_serializing_if = "Vec::is_empty"
    )]
    entries: Vec<Entry>,
    #[serde(rename = "maxDepth", default)]
    max_depth: i64,
    #[serde(rename = "maxPayload", default)]
    max_payload: i64,
}

fn is_empty_bytes(b: &Zeroizing<Vec<u8>>) -> bool {
    b.is_empty()
}

#[derive(Serialize)]
struct Tombstone<'a> {
    reason: &'a str,
    #[serde(rename = "atMs")]
    at_ms: i64,
}

/// An opened host-to-phone envelope.
#[derive(Debug)]
pub struct Downlink {
    pub kind: u8,
    pub request_id: String,
    pub seq: i64,
    /// The message payload (`None` for a key grant, which the outbox keeps).
    pub payload: Option<Zeroizing<Vec<u8>>>,
}

/// Queued approvals handed out under one token.
#[derive(Debug, Clone)]
pub struct Lease {
    pub token: String,
    pub entries: Vec<LeasedApproval>,
}

/// One leased approval.
#[derive(Debug, Clone)]
pub struct LeasedApproval {
    pub seq: i64,
    pub request_id: String,
    pub envelope: Vec<u8>,
}

/// The phone's bounded, end-to-end encrypted offline queue for one host. Callers serialize access
/// (methods take `&mut self`).
pub struct OfflineOutbox {
    st: State,
    recipient: Option<SecretKey>,
    host_sign_pub: [u8; 32],
    /// Dropped on revoke.
    signer: Option<Arc<PenIdentity>>,
    tombstone: Option<String>,
}

impl std::fmt::Debug for OfflineOutbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfflineOutbox")
            .field("device_id", &self.st.device_id)
            .field("host_node_id", &self.st.host_node_id)
            .finish_non_exhaustive()
    }
}

fn clamp_limits(max_depth: i64, max_payload: i64) -> (i64, i64) {
    let depth = if max_depth <= 0 || max_depth > MAX_QUEUE_ENTRIES as i64 {
        MAX_QUEUE_ENTRIES as i64
    } else {
        max_depth
    };
    let payload = if max_payload <= 0 || max_payload > MAX_PAYLOAD as i64 {
        MAX_PAYLOAD as i64
    } else {
        max_payload
    };
    (depth, payload)
}

impl OfflineOutbox {
    /// An outbox for one paired host. `recipient_priv` is this phone's 32-byte P-256 scalar (the host
    /// seals to its public key), `host_sign_pub` the host's pinned Ed25519 key, `signer` this phone's
    /// identity (its Ed25519 key signs approvals). `0` limits take the maximum.
    pub fn new(
        device_id: &str,
        host_node_id: &str,
        recipient_priv: &[u8],
        signer: Arc<PenIdentity>,
        host_sign_pub: &[u8],
        max_depth: i64,
        max_payload: i64,
    ) -> Result<Self> {
        if !valid_id(device_id) || !valid_id(host_node_id) {
            return Err(OutboxError::Invalid("device or host id"));
        }
        let host: [u8; 32] = host_sign_pub.try_into().map_err(|_| {
            OutboxError::Invalid("host signing key must be a 32-byte Ed25519 public key")
        })?;
        let recipient =
            p256_secret(recipient_priv).ok_or(OutboxError::Invalid("invalid P-256 private key"))?;
        let (max_depth, max_payload) = clamp_limits(max_depth, max_payload);
        Ok(Self {
            st: State {
                v: STATE_VERSION,
                device_id: device_id.to_owned(),
                host_node_id: host_node_id.to_owned(),
                recipient_priv: Zeroizing::new(recipient_priv.to_vec()),
                host_sign_pub: Zeroizing::new(host.to_vec()),
                next_seq: 1,
                max_depth,
                max_payload,
                ..State::default()
            },
            recipient: Some(recipient),
            host_sign_pub: host,
            signer: Some(signer),
            tombstone: None,
        })
    }

    fn active(&self) -> Result<&SecretKey> {
        match (&self.tombstone, &self.recipient) {
            (None, Some(key)) => Ok(key),
            _ => Err(OutboxError::Revoked),
        }
    }

    /// The 65-byte P-256 key the host seals to (`None` once revoked).
    pub fn recipient_public_key(&self) -> Option<[u8; P256_UNCOMPRESSED_LEN]> {
        self.active()
            .ok()
            .map(|k| p256_uncompressed(&k.public_key()))
    }

    /// The epoch of the granted uplink key (0 before a grant and after revoke).
    pub fn uplink_epoch(&self) -> u32 {
        self.st.uplink_epoch
    }

    fn seen_down(&self, seq: u64) -> bool {
        seq <= self.st.down_floor || self.st.seen_down.binary_search(&seq).is_ok()
    }

    fn record_down(&mut self, seq: u64) {
        if let Err(i) = self.st.seen_down.binary_search(&seq) {
            self.st.seen_down.insert(i, seq);
        }
        while self.st.seen_down.len() > MAX_SEEN_DOWN {
            // anything at or below a forgotten sequence counts as applied
            self.st.down_floor = self.st.seen_down.remove(0);
        }
    }

    /// Verifies and decrypts a host envelope. A key grant is applied at once (strictly newer epoch
    /// only; approvals of other epochs are dropped). A message counts as applied only after
    /// [Self::commit_downlink]; until then the host's redelivery opens again. An applied sequence is
    /// [OutboxError::Replay]: ack it to the host, do not apply it again.
    pub fn open_downlink(&mut self, envelope: &[u8], now_ms: i64) -> Result<Downlink> {
        let key = self.active()?;
        let (h, pt) = open_downlink(key, &self.host_sign_pub, envelope)?;
        if h.device_id != self.st.device_id || h.host_id != self.st.host_node_id {
            return Err(OutboxError::Misaddressed);
        }
        if now_ms < 0 || h.expires_ms <= now_ms as u64 {
            return Err(OutboxError::Expired);
        }
        if self.seen_down(h.seq) {
            return Err(OutboxError::Replay);
        }
        let seq = i64::try_from(h.seq).map_err(|_| OutboxError::Invalid("sequence"))?;
        if h.kind != KIND_UPLINK_KEY_GRANT {
            return Ok(Downlink {
                kind: h.kind,
                request_id: h.request_id,
                seq,
                payload: Some(pt),
            });
        }
        if pt.len() != 4 + UPLINK_KEY_LEN
            || u32::from_be_bytes([pt[0], pt[1], pt[2], pt[3]]) != h.epoch
        {
            return Err(OutboxError::Invalid("bad key grant"));
        }
        if h.epoch <= self.st.uplink_epoch {
            return Err(OutboxError::StaleKey);
        }
        self.st.uplink_key = Zeroizing::new(pt[4..].to_vec());
        self.st.uplink_epoch = h.epoch;
        // approvals sealed under another key would be refused by the host
        self.st.entries.retain(|e| e.epoch == h.epoch);
        self.record_down(h.seq);
        Ok(Downlink {
            kind: h.kind,
            request_id: h.request_id,
            seq,
            payload: None,
        })
    }

    /// Records a message sequence as applied (after the caller applied and persisted it). Idempotent.
    pub fn commit_downlink(&mut self, seq: i64) -> Result<()> {
        self.active()?;
        let seq = u64::try_from(seq)
            .ok()
            .filter(|s| *s > 0)
            .ok_or(OutboxError::Invalid("sequence"))?;
        if !self.seen_down(seq) {
            self.record_down(seq);
        }
        Ok(())
    }

    fn purge_inner(&mut self, now_ms: i64) -> usize {
        let before = self.st.entries.len();
        self.st.entries.retain(|e| e.expires_ms > now_ms);
        self.st
            .answered
            .retain(|_, at| at.saturating_add(MAX_TTL_MS) > now_ms);
        before - self.st.entries.len()
    }

    /// Seals and queues an approval; returns its sequence. The first answer for a request wins.
    pub fn enqueue_approval(
        &mut self,
        request_id: &str,
        payload: &[u8],
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<i64> {
        self.enqueue_approval_with_entropy(request_id, payload, ttl_ms, now_ms, &mut OsEntropy)
    }

    /// [Self::enqueue_approval] with an explicit randomness source (vectors and tests).
    pub fn enqueue_approval_with_entropy(
        &mut self,
        request_id: &str,
        payload: &[u8],
        ttl_ms: i64,
        now_ms: i64,
        entropy: &mut dyn Entropy,
    ) -> Result<i64> {
        self.active()?;
        if !valid_id(request_id) || ttl_ms <= 0 || ttl_ms > MAX_TTL_MS || now_ms < 0 {
            return Err(OutboxError::Invalid("request id, ttl or time"));
        }
        let expires_ms = now_ms
            .checked_add(ttl_ms)
            .ok_or(OutboxError::Invalid("request id, ttl or time"))?;
        let signer = Arc::clone(self.signer.as_ref().ok_or(OutboxError::Revoked)?);
        if payload.len() as i64 > self.st.max_payload {
            return Err(OutboxError::PayloadTooLarge);
        }
        let uplink_key: [u8; UPLINK_KEY_LEN] = self
            .st
            .uplink_key
            .as_slice()
            .try_into()
            .map_err(|_| OutboxError::NoUplinkKey)?;
        let uplink_key = Zeroizing::new(uplink_key);
        self.purge_inner(now_ms);
        if self.st.answered.contains_key(request_id) {
            return Err(OutboxError::AlreadyAnswered);
        }
        if self.st.entries.len() as i64 >= self.st.max_depth {
            return Err(OutboxError::QueueFull);
        }
        let seq = self.st.next_seq;
        let header = Header {
            kind: KIND_APPROVAL,
            seq: seq as u64,
            issued_ms: now_ms as u64,
            expires_ms: expires_ms as u64,
            epoch: self.st.uplink_epoch,
            device_id: self.st.device_id.clone(),
            host_id: self.st.host_node_id.clone(),
            request_id: request_id.to_owned(),
        };
        let env = seal_uplink(&signer, &uplink_key, &header, payload, entropy)?;
        self.st.next_seq += 1;
        self.st.answered.insert(request_id.to_owned(), now_ms);
        self.st.entries.push(Entry {
            seq,
            epoch: self.st.uplink_epoch,
            request_id: request_id.to_owned(),
            envelope: Zeroizing::new(env),
            expires_ms,
            ..Entry::default()
        });
        Ok(seq)
    }

    /// Hands out up to `max` unexpired approvals that are not under a live lease.
    pub fn lease(&mut self, max: usize, lease_ms: i64, now_ms: i64) -> Result<Lease> {
        self.lease_with_entropy(max, lease_ms, now_ms, &mut OsEntropy)
    }

    /// [Self::lease] with an explicit randomness source (vectors and tests).
    pub fn lease_with_entropy(
        &mut self,
        max: usize,
        lease_ms: i64,
        now_ms: i64,
        entropy: &mut dyn Entropy,
    ) -> Result<Lease> {
        self.active()?;
        let lease_ms = lease_ms.max(1);
        self.purge_inner(now_ms);
        let mut tok = [0u8; 16];
        entropy.fill(&mut tok)?;
        let token: String = tok.iter().map(|b| format!("{b:02x}")).collect();
        let mut entries = Vec::new();
        for e in &mut self.st.entries {
            if entries.len() >= max {
                break;
            }
            if !e.lease_token.is_empty() && e.lease_until_ms > now_ms {
                continue;
            }
            e.lease_token.clone_from(&token);
            e.lease_until_ms = now_ms.saturating_add(lease_ms);
            entries.push(LeasedApproval {
                seq: e.seq,
                request_id: e.request_id.clone(),
                envelope: e.envelope.to_vec(),
            });
        }
        Ok(Lease { token, entries })
    }

    /// Removes leased approvals (comma-separated sequences) while the lease holds; returns how many.
    /// A non-empty list that removes nothing is [OutboxError::UnknownLease].
    pub fn ack(&mut self, token: &str, seq_csv: &str, now_ms: i64) -> Result<usize> {
        self.active()?;
        let mut want = std::collections::HashSet::new();
        for part in seq_csv.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            want.insert(
                part.parse::<i64>()
                    .map_err(|_| OutboxError::Invalid("bad sequence"))?,
            );
        }
        let before = self.st.entries.len();
        self.st.entries.retain(|e| {
            !(!token.is_empty()
                && want.contains(&e.seq)
                && e.lease_token == token
                && e.lease_until_ms > now_ms)
        });
        let n = before - self.st.entries.len();
        if n == 0 && !want.is_empty() {
            return Err(OutboxError::UnknownLease);
        }
        Ok(n)
    }

    /// Returns a lease's approvals to the queue at once; returns how many.
    pub fn release(&mut self, token: &str) -> usize {
        let mut n = 0;
        for e in &mut self.st.entries {
            if !token.is_empty() && e.lease_token == token {
                e.lease_token.clear();
                e.lease_until_ms = 0;
                n += 1;
            }
        }
        n
    }

    /// Drops expired approvals and forgets answers older than 7 days; returns how many approvals.
    pub fn purge(&mut self, now_ms: i64) -> usize {
        self.purge_inner(now_ms)
    }

    /// Number of queued approvals (0 once revoked).
    pub fn pending_count(&self) -> usize {
        self.st.entries.len()
    }

    /// Fails the outbox closed: zeroizes every key and queued approval and returns the tombstone
    /// JSON (`{"reason":..,"atMs":..}`) to persist outside the sealed state. Calling it again returns
    /// the first tombstone. Every later call except the getters fails with [OutboxError::Revoked].
    pub fn revoke(&mut self, reason: &str, now_ms: i64) -> String {
        if let Some(t) = &self.tombstone {
            return t.clone();
        }
        let reason = if reason.is_empty() { "revoked" } else { reason };
        let device_id = std::mem::take(&mut self.st.device_id);
        let host_node_id = std::mem::take(&mut self.st.host_node_id);
        for e in &mut self.st.entries {
            e.envelope.zeroize();
        }
        self.st = State {
            v: STATE_VERSION,
            device_id,
            host_node_id,
            ..State::default()
        };
        self.recipient = None;
        self.signer = None;
        let tomb = to_go_json(&Tombstone {
            reason,
            at_ms: now_ms,
        })
        .ok()
        .and_then(|b| String::from_utf8(b.to_vec()).ok())
        .unwrap_or_else(|| r#"{"reason":"revoked"}"#.to_owned());
        self.tombstone = Some(tomb.clone());
        tomb
    }

    /// The tombstone JSON (`None` while active).
    pub fn tombstone(&self) -> Option<&str> {
        self.tombstone.as_deref()
    }

    /// Seals the whole outbox (keys, queue, replay and answer records) under the 32-byte data key:
    /// `nonce(12) | AES-256-GCM(JSON)`.
    pub fn export_sealed_state(&self, dek: &[u8]) -> Result<Vec<u8>> {
        self.export_sealed_state_with_entropy(dek, &mut OsEntropy)
    }

    /// The JSON plaintext of the sealed state (the bytes Go's `json.Marshal` writes).
    fn state_json(&self) -> Result<Zeroizing<Vec<u8>>> {
        to_go_json(&self.st).map_err(|_| OutboxError::Invalid("state encoding"))
    }

    /// [Self::export_sealed_state] with an explicit randomness source (vectors and tests).
    pub fn export_sealed_state_with_entropy(
        &self,
        dek: &[u8],
        entropy: &mut dyn Entropy,
    ) -> Result<Vec<u8>> {
        self.active()?;
        let dek: &[u8; 32] = dek.try_into().map_err(|_| OutboxError::SealedKeyLost)?;
        let plain = self.state_json()?;
        let mut nonce = [0u8; GCM_NONCE_LEN];
        entropy.fill(&mut nonce)?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&gcm_seal(dek, &nonce, STATE_AAD, &plain));
        Ok(out)
    }

    /// Opens what [Self::export_sealed_state] (or Go's `ExportSealedState`) wrote. A missing or
    /// wrong data key is [OutboxError::SealedKeyLost]: nothing is restored; the caller wipes the
    /// sealed state and writes a tombstone.
    pub fn restore(sealed: &[u8], dek: &[u8], signer: Arc<PenIdentity>) -> Result<Self> {
        let dek: &[u8; 32] = dek.try_into().map_err(|_| OutboxError::SealedKeyLost)?;
        if sealed.len() < GCM_NONCE_LEN + GCM_TAG_LEN {
            return Err(OutboxError::SealedKeyLost);
        }
        let (nonce, ct) = sealed.split_at(GCM_NONCE_LEN);
        let plain = gcm_open(dek, nonce, STATE_AAD, ct).ok_or(OutboxError::SealedKeyLost)?;
        let st: State = serde_json::from_slice::<MapOnly<State>>(&plain)
            .map_err(|_| OutboxError::Invalid("sealed state"))?
            .0;
        Self::from_state(st, signer)
    }

    fn from_state(st: State, signer: Arc<PenIdentity>) -> Result<Self> {
        if st.v != STATE_VERSION {
            return Err(OutboxError::Invalid("sealed state"));
        }
        let mut o = Self::new(
            &st.device_id,
            &st.host_node_id,
            &st.recipient_priv,
            signer,
            &st.host_sign_pub,
            st.max_depth,
            st.max_payload,
        )?;
        let sorted = st.seen_down.windows(2).all(|w| w[0] < w[1]);
        if !sorted || st.seen_down.len() > MAX_SEEN_DOWN {
            return Err(OutboxError::Invalid("sealed state replay record"));
        }
        if !st.uplink_key.is_empty() && st.uplink_key.len() != UPLINK_KEY_LEN {
            return Err(OutboxError::Invalid("sealed state uplink key"));
        }
        if st.next_seq < 1 || st.entries.len() as i64 > o.st.max_depth {
            return Err(OutboxError::Invalid("sealed state over the queue cap"));
        }
        o.st.uplink_epoch = st.uplink_epoch;
        o.st.uplink_key = st.uplink_key;
        o.st.next_seq = st.next_seq;
        o.st.seen_down = st.seen_down;
        o.st.down_floor = st.down_floor;
        o.st.entries = st.entries;
        o.st.answered = st.answered;
        Ok(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trips_and_refuses_bad_fields() {
        let h = Header {
            kind: KIND_MESSAGE,
            seq: 1,
            issued_ms: 10,
            expires_ms: 20,
            epoch: 7,
            device_id: "d".into(),
            host_id: "h".into(),
            request_id: "r".into(),
        };
        let bytes = h.encode().expect("encode");
        assert_eq!(
            Header::decode(&bytes).expect("decode"),
            (h.clone(), bytes.len())
        );
        for bad in [
            Header {
                kind: 4,
                ..h.clone()
            },
            Header {
                seq: 0,
                ..h.clone()
            },
            Header {
                expires_ms: 10,
                ..h.clone()
            },
            Header {
                expires_ms: 10 + MAX_TTL_MS as u64 + 1,
                ..h.clone()
            },
            Header {
                device_id: String::new(),
                ..h.clone()
            },
            Header {
                request_id: "x".repeat(129),
                ..h.clone()
            },
        ] {
            assert!(bad.encode().is_err(), "{bad:?}");
        }
        assert!(
            Header::decode(&bytes[..bytes.len() - 1]).is_err(),
            "truncated id"
        );
        let mut bad_utf8 = bytes.clone();
        let last = bad_utf8.len() - 1;
        bad_utf8[last] = 0xff;
        assert!(Header::decode(&bad_utf8).is_err(), "invalid utf-8 id");
    }
}
