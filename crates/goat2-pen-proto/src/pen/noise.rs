//! Pen 2 Noise handshakes (`Noise_IK_25519_ChaChaPoly_BLAKE2s`, `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s`),
//! ML-KEM-768 hybrid key exchange (v1.14), negotiated 65536 rekeying, explained refusals (v1.8/v1.15),
//! and invite/pairing key derivations.

use crate::pen::identity::{
    IdentityError, PenIdentity, decode_b64url, encode_b64url, fill_random, valid_x25519_public,
    x25519_dh, x25519_public_from_private,
};
use crate::pen::login::{Assertion, TempWebGrantV1};
use crate::pen::wire::{ChannelTag, close_code};
use blake2::Blake2s256;
use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, KeyInit, Nonce};
use hmac::{Hmac, Mac, SimpleHmac};
use ml_kem::array::Array;
use ml_kem::{B32, Decapsulate, EncapsulationKey, KeyExport, MlKem768, Seed};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

pub const KIND_SESSION: u8 = 0x01;
pub const KIND_JOIN: u8 = 0x03;
pub const KIND_ACCOUNT: u8 = 0x04;

pub const MAX_PLAINTEXT: usize = 65_519;
pub const MAX_FIRST_MESSAGE: usize = 4_096;
pub const MAX_PAYLOAD: usize = 2_048;
pub const LEGACY_REKEY_INTERVAL: u64 = 1 << 20;
pub const NEGOTIATED_REKEY_INTERVAL: u64 = 1 << 16;

pub const PQ_KEM_NAME: &str = "mlkem768";
pub const MLKEM768_EK_LEN: usize = 1184;
pub const MLKEM768_CT_LEN: usize = 1088;

pub const REFUSED_UNLISTED: &str = "unlisted";
pub const REFUSED_UNREGISTERED: &str = "unregistered";

const PROTOCOL_IK: &[u8] = b"Noise_IK_25519_ChaChaPoly_BLAKE2s";
const PROTOCOL_IKPSK2: &[u8] = b"Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s";
const PAIR_SAS_PREFIX: &[u8] = b"goat-pair/1 sas";
const MSG2_CLASSICAL_PAYLOAD: &[u8] = b"{\"v\":1}\n";

type HmacBlake2s = SimpleHmac<Blake2s256>;
type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PqMode {
    Prefer,
    Require,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NoiseError {
    #[error("noise: invalid session kind 0x{0:02x}")]
    InvalidKind(u8),
    #[error("noise: message 1 exceeds 4096 bytes")]
    Message1TooLarge,
    #[error("noise: handshake payload exceeds 2048 bytes")]
    PayloadTooLarge,
    #[error("noise: payload is not a valid single JSON line")]
    MalformedPayload,
    #[error("noise: message 2 did not verify")]
    BadMessage2,
    #[error("noise: PQ_REQUIRED: peer answered classically")]
    PqRequired,
    #[error("noise: peer refused key (4401): {reason}")]
    ExplainedRefusal { reason: String },
    #[error("noise: record exceeds 65519 bytes")]
    RecordTooLarge,
    #[error("noise: nonce exhausted")]
    NonceExhausted,
    #[error("noise: AEAD crypto error")]
    Crypto,
    #[error("noise: key confirmation record must be empty")]
    NonEmptyConfirmation,
    #[error("noise: invalid ML-KEM-768 key or ciphertext")]
    InvalidMlKem,
    #[error("noise: identity error: {0}")]
    Identity(#[from] IdentityError),
}

impl NoiseError {
    pub fn close_code(&self) -> u16 {
        match self {
            Self::ExplainedRefusal { .. } => close_code::NOT_ADMITTED,
            _ => close_code::CRYPTO,
        }
    }
}

/// Handshake message 1 payload (`pen/internal/session/session.go:53-74`).
/// Field order matches Go struct serialization exactly.
///
/// `assertion` and `tempWebGrant` are a non-member client's credentials (`session.go:62-67`), decoded as Go decodes
/// them: an assertion it cannot read, or a grant with a member of the wrong type, fails the payload; `null` is absent.
/// Both may decode together; admission never accepts that ([`SessionPayload::client_credential`]).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPayload {
    pub v: i32,
    pub stream: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invite: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<i32>,
    /// A login service assertion binding the initiator's Noise key to the account this node is bound to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assertion: Option<Assertion>,
    /// A phone-signed temporary web session grant.
    #[serde(
        default,
        rename = "tempWebGrant",
        skip_serializing_if = "Option::is_none"
    )]
    pub temp_web_grant: Option<TempWebGrantV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pq: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rekey: Option<u64>,
}

impl std::fmt::Debug for SessionPayload {
    /// Every member, with the credentials shown only as present: an assertion names the account's email.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct Redacted;
        impl std::fmt::Debug for Redacted {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("<redacted>")
            }
        }
        f.debug_struct("SessionPayload")
            .field("v", &self.v)
            .field("stream", &self.stream)
            .field("port", &self.port)
            .field("invite", &self.invite)
            .field("name", &self.name)
            .field("refusal", &self.refusal)
            .field("assertion", &self.assertion.as_ref().map(|_| Redacted))
            .field(
                "temp_web_grant",
                &self.temp_web_grant.as_ref().map(|_| Redacted),
            )
            .field("pq", &self.pq)
            .field("rekey", &self.rekey)
            .finish()
    }
}

/// The one client credential a payload carries.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClientCredential<'a> {
    Assertion(&'a Assertion),
    TempWebGrant(&'a TempWebGrantV1),
}

/// A payload carrying both an `assertion` and a `tempWebGrant`, which Go never admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("noise: payload carries both assertion and tempWebGrant")]
pub struct ConflictingCredentials;

impl SessionPayload {
    /// The client credential, if any. Both at once is Go's first refusal of a non-member client, before any other
    /// check (`pen/internal/daemon/clients.go:160-163`, plain 4401).
    pub fn client_credential(
        &self,
    ) -> Result<Option<ClientCredential<'_>>, ConflictingCredentials> {
        match (&self.assertion, &self.temp_web_grant) {
            (Some(_), Some(_)) => Err(ConflictingCredentials),
            (Some(a), None) => Ok(Some(ClientCredential::Assertion(a))),
            (None, Some(g)) => Ok(Some(ClientCredential::TempWebGrant(g))),
            (None, None) => Ok(None),
        }
    }

    pub fn service(name: impl Into<String>, ask_refusal: bool) -> Self {
        Self {
            v: 1,
            stream: "service".into(),
            port: None,
            invite: None,
            name: Some(name.into()),
            refusal: ask_refusal.then_some(1),
            assertion: None,
            temp_web_grant: None,
            pq: None,
            rekey: None,
        }
    }

    pub fn service_pair(invite: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            v: 1,
            stream: "service-pair".into(),
            port: None,
            invite: Some(invite.into()),
            name: Some(name.into()),
            refusal: None,
            assertion: None,
            temp_web_grant: None,
            pq: None,
            rekey: None,
        }
    }

    pub fn tcp(port: u16) -> Self {
        Self {
            v: 1,
            stream: "tcp".into(),
            port: Some(port),
            invite: None,
            name: None,
            refusal: None,
            assertion: None,
            temp_web_grant: None,
            pq: None,
            rekey: None,
        }
    }

    pub fn join(invite: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            v: 1,
            stream: "join".into(),
            port: None,
            invite: Some(invite.into()),
            name: Some(name.into()),
            refusal: None,
            assertion: None,
            temp_web_grant: None,
            pq: None,
            rekey: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PqAcceptLine {
    v: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pq: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rekey: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RefusalLine {
    v: i32,
    refused: String,
}

/// Encode a payload as one JSON line (`...\n`) capped at 2048 bytes (`session.go:77-87`).
pub fn encode_payload_line<T: Serialize>(value: &T) -> Result<Vec<u8>, NoiseError> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| NoiseError::MalformedPayload)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_PAYLOAD {
        return Err(NoiseError::PayloadTooLarge);
    }
    Ok(bytes)
}

/// Validate a single JSON line ending with `\n` and <= 2048 bytes (`session.go:89-97`).
pub fn validate_json_line(bytes: &[u8]) -> Result<&[u8], NoiseError> {
    if bytes.is_empty() || bytes.len() > MAX_PAYLOAD || bytes[bytes.len() - 1] != b'\n' {
        return Err(NoiseError::MalformedPayload);
    }
    let body = &bytes[..bytes.len() - 1];
    if body.contains(&b'\n') {
        return Err(NoiseError::MalformedPayload);
    }
    Ok(body)
}

/// Apply PQ + rekey offers within the 2048-byte bound, matching `pen/internal/session/session.go:323-359`:
/// drops `rekey` first, then `pq` under `Prefer`, failing `PqRequired` under `Require`.
pub fn encode_payload_with_offer(
    payload: &SessionPayload,
    pq_mode: PqMode,
    offer_rekey: bool,
) -> Result<(Vec<u8>, bool), NoiseError> {
    let mut p = payload.clone();
    p.pq = None;
    p.rekey = None;
    let want_pq = pq_mode != PqMode::Off;
    if want_pq {
        p.pq = Some(PQ_KEM_NAME.into());
    }
    if offer_rekey {
        p.rekey = Some(NEGOTIATED_REKEY_INTERVAL);
        if let Ok(line) = encode_payload_line(&p) {
            return Ok((line, want_pq));
        }
        p.rekey = None;
    }
    if let Ok(line) = encode_payload_line(&p) {
        return Ok((line, want_pq));
    }
    if want_pq && pq_mode == PqMode::Require {
        return Err(NoiseError::PqRequired);
    }
    if want_pq {
        p.pq = None;
        let line = encode_payload_line(&p)?;
        return Ok((line, false));
    }
    Err(NoiseError::PayloadTooLarge)
}

/// Read the optional `rekey` field of a handshake JSON line (`pen/internal/session/rekey.go:13-30`).
/// Absent => `Ok(LEGACY_REKEY_INTERVAL)`; literal `65536` => `Ok(NEGOTIATED_REKEY_INTERVAL)`;
/// any other value or invalid JSON => `Err(NoiseError::MalformedPayload)`.
pub fn parse_rekey_interval(line: &[u8]) -> Result<u64, NoiseError> {
    let body = line.strip_suffix(b"\n").unwrap_or(line);
    let obj: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(body).map_err(|_| NoiseError::MalformedPayload)?;
    match obj.get("rekey") {
        None => Ok(LEGACY_REKEY_INTERVAL),
        Some(serde_json::Value::Number(n)) if n.as_u64() == Some(NEGOTIATED_REKEY_INTERVAL) => {
            Ok(NEGOTIATED_REKEY_INTERVAL)
        }
        Some(_) => Err(NoiseError::MalformedPayload),
    }
}

/// Parse an explained refusal message 2 payload (`{"v":1,"refused":"..."}\n`).
pub fn parse_explained_refusal(p2: &[u8]) -> Option<String> {
    let body = validate_json_line(p2).ok()?;
    let line: RefusalLine = serde_json::from_slice(body).ok()?;
    if line.v != 1 || line.refused.is_empty() {
        return None;
    }
    let again = encode_payload_line(&line).ok()?;
    (again == p2).then_some(line.refused)
}

/// Parse a hybrid PQ accept message 2 payload (`{"v":1,"pq":"...","rekey"?:65536}\n`).
pub fn parse_pq_accept(p2: &[u8]) -> Option<EncapsulationKey<MlKem768>> {
    let body = validate_json_line(p2).ok()?;
    let line: PqAcceptLine = serde_json::from_slice(body).ok()?;
    if line.v != 1 {
        return None;
    }
    let again = encode_payload_line(&line).ok()?;
    if again != p2 {
        return None;
    }
    let pq_b64 = line.pq.as_deref()?;
    let raw = decode_b64url(pq_b64).ok()?;
    if raw.len() != MLKEM768_EK_LEN {
        return None;
    }
    let arr: [u8; MLKEM768_EK_LEN] = raw.try_into().ok()?;
    EncapsulationKey::<MlKem768>::new(&Array::from(arr)).ok()
}

/// Build the Pen Noise prologue: `P + "/1" || responderNodeId || kind`.
pub fn prologue(channel: ChannelTag, responder_node_id: &str, kind: u8) -> Vec<u8> {
    let prefix = channel.prologue_prefix();
    let mut out = Vec::with_capacity(prefix.len() + responder_node_id.len() + 1);
    out.extend_from_slice(prefix.as_bytes());
    out.extend_from_slice(responder_node_id.as_bytes());
    out.push(kind);
    out
}

/// Join invite id: `b64(SHA-256(P + "/1 invite" || secret)[0..12])`.
pub fn invite_id(channel: ChannelTag, secret: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(channel.join_invite_label().as_bytes());
    hasher.update(secret);
    let sum = hasher.finalize();
    encode_b64url(&sum[..12])
}

/// Service invite id: `b64(SHA-256(P + "/1 service invite" || secret)[0..12])`.
pub fn service_invite_id(channel: ChannelTag, secret: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(channel.service_invite_label().as_bytes());
    hasher.update(secret);
    let sum = hasher.finalize();
    encode_b64url(&sum[..12])
}

/// RFC 5869 HKDF-SHA256 (used by Pen for JoinPSK, ServicePSK, and ML-KEM hybrid keys).
pub(crate) fn hkdf_sha256(
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    out_len: usize,
) -> Zeroizing<Vec<u8>> {
    let salt_key = if salt.is_empty() {
        &[0u8; 32][..]
    } else {
        salt
    };
    let Ok(mut extract) = <HmacSha256 as Mac>::new_from_slice(salt_key) else {
        unreachable!("HMAC accepts any key length");
    };
    extract.update(ikm);
    let mut prk = Zeroizing::new([0u8; 32]);
    prk.copy_from_slice(&extract.finalize().into_bytes());

    let mut okm = Zeroizing::new(Vec::with_capacity(out_len));
    let mut prev: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::new());
    let mut counter: u8 = 1;
    while okm.len() < out_len {
        let Ok(mut expand) = <HmacSha256 as Mac>::new_from_slice(prk.as_ref()) else {
            unreachable!("HMAC accepts any key length");
        };
        expand.update(prev.as_ref());
        expand.update(info);
        expand.update(&[counter]);
        let block = expand.finalize().into_bytes();
        let take = (out_len - okm.len()).min(block.len());
        okm.extend_from_slice(&block[..take]);
        prev = Zeroizing::new(block.to_vec());
        counter = counter.wrapping_add(1);
    }
    okm
}

/// Join PSK: `HKDF-SHA256(ikm = secret, salt = "", info = P + "/1 join psk" || nodeId || noisePub, L = 32)`.
pub fn join_psk(
    channel: ChannelTag,
    secret: &[u8],
    node_id: &str,
    noise_pub: &[u8; 32],
) -> Zeroizing<[u8; 32]> {
    let label = channel.join_psk_label();
    let mut info = Vec::with_capacity(label.len() + node_id.len() + 32);
    info.extend_from_slice(label.as_bytes());
    info.extend_from_slice(node_id.as_bytes());
    info.extend_from_slice(noise_pub);
    let okm = hkdf_sha256(secret, &[], &info, 32);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&okm[..32]);
    out
}

/// Service PSK: `HKDF-SHA256(ikm = secret, salt = "", info = P + "/1 service psk" || nodeId || noisePub || name, L = 32)`.
pub fn service_psk(
    channel: ChannelTag,
    secret: &[u8],
    node_id: &str,
    noise_pub: &[u8; 32],
    service_name: &str,
) -> Zeroizing<[u8; 32]> {
    let label = channel.service_psk_label();
    let mut info = Vec::with_capacity(label.len() + node_id.len() + 32 + service_name.len());
    info.extend_from_slice(label.as_bytes());
    info.extend_from_slice(node_id.as_bytes());
    info.extend_from_slice(noise_pub);
    info.extend_from_slice(service_name.as_bytes());
    let okm = hkdf_sha256(secret, &[], &info, 32);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&okm[..32]);
    out
}

/// Pairing SAS: `SHA-256("goat-pair/1 sas" || h)`.
pub fn pair_sas(handshake_hash: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(PAIR_SAS_PREFIX);
    hasher.update(handshake_hash);
    let sum = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&sum);
    out
}

/// Six-digit pairing code from the first 8 bytes of `sas` (big-endian u64 mod 1,000,000).
pub fn pair_code(sas: &[u8]) -> String {
    let mut buf = [0u8; 8];
    let n_bytes = sas.len().min(8);
    buf[..n_bytes].copy_from_slice(&sas[..n_bytes]);
    let n = u64::from_be_bytes(buf);
    format!("{:06}", n % 1_000_000)
}

/// Derive hybrid transport keys (`pen/internal/session/pq.go:150-165`), explicitly wiping all
/// intermediate key material (`ss`, `k_i2r`, `k_r2i`, `ikm`, `okm`).
pub fn derive_hybrid_keys(
    channel: ChannelTag,
    ss: &mut Zeroizing<[u8; 32]>,
    k_i2r: &[u8; 32],
    k_r2i: &[u8; 32],
    handshake_hash: &[u8; 32],
    ct: &[u8],
) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    let mut ikm = Zeroizing::new(Vec::with_capacity(96));
    ikm.extend_from_slice(ss.as_ref());
    ikm.extend_from_slice(k_i2r);
    ikm.extend_from_slice(k_r2i);
    ss.zeroize();

    let label = channel.hybrid_pq_label();
    let mut info = Vec::with_capacity(label.len() + ct.len());
    info.extend_from_slice(label.as_bytes());
    info.extend_from_slice(ct);

    let okm = hkdf_sha256(ikm.as_ref(), handshake_hash, &info, 64);
    let mut send = Zeroizing::new([0u8; 32]);
    let mut recv = Zeroizing::new([0u8; 32]);
    send.copy_from_slice(&okm[..32]);
    recv.copy_from_slice(&okm[32..64]);
    (send, recv)
}

// ---- Noise primitives: BLAKE2s-256, HMAC-BLAKE2s HKDF, ChaCha20-Poly1305 CipherState ----

fn blake2s_hash(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Blake2s256::new();
    for p in parts {
        h.update(p);
    }
    let out = h.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

fn hmac_blake2s(key: &[u8], parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let Ok(mut mac) = <HmacBlake2s as Mac>::new_from_slice(key) else {
        unreachable!("HMAC-BLAKE2s accepts any key length");
    };
    for p in parts {
        mac.update(p);
    }
    let out = mac.finalize().into_bytes();
    let mut arr = Zeroizing::new([0u8; 32]);
    arr.copy_from_slice(&out);
    arr
}

fn noise_hkdf2(ck: &[u8; 32], ikm: &[u8]) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    let temp = hmac_blake2s(ck, &[ikm]);
    let out1 = hmac_blake2s(temp.as_ref(), &[&[1u8]]);
    let out2 = hmac_blake2s(temp.as_ref(), &[out1.as_ref(), &[2u8]]);
    (out1, out2)
}

type Hkdf3Output = (
    Zeroizing<[u8; 32]>,
    Zeroizing<[u8; 32]>,
    Zeroizing<[u8; 32]>,
);

fn noise_hkdf3(ck: &[u8; 32], ikm: &[u8]) -> Hkdf3Output {
    let temp = hmac_blake2s(ck, &[ikm]);
    let out1 = hmac_blake2s(temp.as_ref(), &[&[1u8]]);
    let out2 = hmac_blake2s(temp.as_ref(), &[out1.as_ref(), &[2u8]]);
    let out3 = hmac_blake2s(temp.as_ref(), &[out2.as_ref(), &[3u8]]);
    (out1, out2, out3)
}

fn noise_nonce(n: u64) -> Nonce {
    let mut raw = [0u8; 12];
    raw[4..12].copy_from_slice(&n.to_le_bytes());
    Nonce::from(raw)
}

fn chacha_seal(key: &[u8; 32], n: u64, ad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, NoiseError> {
    let mut buf = Vec::with_capacity(plaintext.len() + 16);
    buf.extend_from_slice(plaintext);
    ChaCha20Poly1305::new(key.into())
        .encrypt_in_place(&noise_nonce(n), ad, &mut buf)
        .map_err(|_| NoiseError::Crypto)?;
    Ok(buf)
}

fn chacha_open(
    key: &[u8; 32],
    n: u64,
    ad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, NoiseError> {
    if ciphertext.len() < 16 {
        return Err(NoiseError::Crypto);
    }
    let mut buf = ciphertext.to_vec();
    ChaCha20Poly1305::new(key.into())
        .decrypt_in_place(&noise_nonce(n), ad, &mut buf)
        .map_err(|_| NoiseError::Crypto)?;
    Ok(buf)
}

/// Noise transport `CipherState` matching `flynn/noise` & `pen/internal/session`:
/// permits nonces `0..=u64::MAX - 1`, reserves `u64::MAX` for `REKEY()`, and keeps the nonce
/// counting monotonically across rekeys.
pub struct CipherState {
    key: Zeroizing<[u8; 32]>,
    nonce: u64,
    rekey_interval: u64,
}

impl CipherState {
    pub fn new(key: [u8; 32], nonce: u64, rekey_interval: u64) -> Self {
        Self {
            key: Zeroizing::new(key),
            nonce,
            rekey_interval: if rekey_interval == 0 {
                LEGACY_REKEY_INTERVAL
            } else {
                rekey_interval
            },
        }
    }

    pub fn key_bytes(&self) -> &[u8; 32] {
        &self.key
    }

    pub fn nonce(&self) -> u64 {
        self.nonce
    }

    pub fn rekey_interval(&self) -> u64 {
        self.rekey_interval
    }

    /// Noise `REKEY(k) = ENCRYPT(k, u64::MAX, "", [0u8; 32])[0..32]` without resetting nonce.
    pub fn rekey(&mut self) -> Result<(), NoiseError> {
        let out = Zeroizing::new(chacha_seal(&self.key, u64::MAX, &[], &[0u8; 32])?);
        self.key.copy_from_slice(&out[..32]);
        Ok(())
    }

    /// Encrypt one transport record (plaintext <= 65,519 bytes) and apply Pen's rekey rule.
    pub fn encrypt_record(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        if plaintext.len() > MAX_PLAINTEXT {
            return Err(NoiseError::RecordTooLarge);
        }
        if self.nonce == u64::MAX {
            return Err(NoiseError::NonceExhausted);
        }
        let ct = chacha_seal(&self.key, self.nonce, &[], plaintext)?;
        self.nonce += 1;
        if self.nonce.is_multiple_of(self.rekey_interval) {
            self.rekey()?;
        }
        Ok(ct)
    }

    /// Decrypt one transport record and apply Pen's rekey rule.
    pub fn decrypt_record(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        if self.nonce == u64::MAX {
            return Err(NoiseError::NonceExhausted);
        }
        let pt = chacha_open(&self.key, self.nonce, &[], ciphertext)?;
        self.nonce += 1;
        if self.nonce.is_multiple_of(self.rekey_interval) {
            self.rekey()?;
        }
        Ok(pt)
    }
}

struct SymmetricState {
    ck: Zeroizing<[u8; 32]>,
    h: [u8; 32],
    key: Option<Zeroizing<[u8; 32]>>,
    nonce: u64,
}

impl SymmetricState {
    fn new(protocol_name: &[u8]) -> Self {
        let h = if protocol_name.len() <= 32 {
            let mut arr = [0u8; 32];
            arr[..protocol_name.len()].copy_from_slice(protocol_name);
            arr
        } else {
            blake2s_hash(&[protocol_name])
        };
        Self {
            ck: Zeroizing::new(h),
            h,
            key: None,
            nonce: 0,
        }
    }

    fn mix_hash(&mut self, data: &[u8]) {
        self.h = blake2s_hash(&[&self.h, data]);
    }

    fn mix_key(&mut self, ikm: &[u8]) {
        let (ck, temp_k) = noise_hkdf2(&self.ck, ikm);
        self.ck = ck;
        self.key = Some(temp_k);
        self.nonce = 0;
    }

    fn mix_key_and_hash(&mut self, ikm: &[u8]) {
        let (ck, temp_h, temp_k) = noise_hkdf3(&self.ck, ikm);
        self.ck = ck;
        self.mix_hash(temp_h.as_ref());
        self.key = Some(temp_k);
        self.nonce = 0;
    }

    fn encrypt_and_hash(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let out = if let Some(ref key) = self.key {
            if self.nonce == u64::MAX {
                return Err(NoiseError::NonceExhausted);
            }
            let ct = chacha_seal(key, self.nonce, &self.h, plaintext)?;
            self.nonce += 1;
            ct
        } else {
            plaintext.to_vec()
        };
        self.mix_hash(&out);
        Ok(out)
    }

    fn decrypt_and_hash(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let pt = if let Some(ref key) = self.key {
            if self.nonce == u64::MAX {
                return Err(NoiseError::NonceExhausted);
            }
            let plain = chacha_open(key, self.nonce, &self.h, ciphertext)?;
            self.nonce += 1;
            plain
        } else {
            ciphertext.to_vec()
        };
        self.mix_hash(ciphertext);
        Ok(pt)
    }

    fn split(&self) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
        noise_hkdf2(&self.ck, &[])
    }
}

/// Confirmed Noise transport session (both directions encrypted with Pen rekey rules).
pub struct NoiseSession {
    pub send: CipherState,
    pub recv: CipherState,
    pub handshake_hash: [u8; 32],
    pub remote_static: [u8; 32],
    pub kind: u8,
    pub hybrid: bool,
    pub rekey_interval: u64,
}

/// Verified initiator handshake waiting for `confirm()` (used by `PathRace` so losing paths close
/// `1000` before sending KEM ciphertext or key confirmation).
pub struct PendingInitiatorSession {
    classical_send: CipherState,
    classical_recv: CipherState,
    hybrid_send: Option<CipherState>,
    hybrid_recv: Option<CipherState>,
    kem_ct: Option<Vec<u8>>,
    pub handshake_hash: [u8; 32],
    pub remote_static: [u8; 32],
    pub kind: u8,
    pub rekey_interval: u64,
    pub split_key_i2r: Zeroizing<[u8; 32]>,
    pub split_key_r2i: Zeroizing<[u8; 32]>,
    pub hybrid_key_i2r: Option<Zeroizing<[u8; 32]>>,
    pub hybrid_key_r2i: Option<Zeroizing<[u8; 32]>>,
}

impl PendingInitiatorSession {
    pub fn is_hybrid(&self) -> bool {
        self.kem_ct.is_some()
    }

    /// Produce the confirmation wire records to send (either `[confirm]` for classical or
    /// `[kem_record, hybrid_confirm]` for hybrid) and return the active `NoiseSession`.
    pub fn confirm(mut self) -> Result<(Vec<Vec<u8>>, NoiseSession), NoiseError> {
        let mut records = Vec::with_capacity(2);
        let (mut send, recv, hybrid) = if let (Some(ct), Some(h_send), Some(h_recv)) = (
            self.kem_ct.take(),
            self.hybrid_send.take(),
            self.hybrid_recv.take(),
        ) {
            records.push(self.classical_send.encrypt_record(&ct)?);
            (h_send, h_recv, true)
        } else {
            (self.classical_send, self.classical_recv, false)
        };
        records.push(send.encrypt_record(&[])?);
        Ok((
            records,
            NoiseSession {
                send,
                recv,
                handshake_hash: self.handshake_hash,
                remote_static: self.remote_static,
                kind: self.kind,
                hybrid,
                rekey_interval: self.rekey_interval,
            },
        ))
    }
}

/// Initiator handshake state machine (one message 1 out, one message 2 in).
pub struct InitiatorHandshake {
    channel: ChannelTag,
    kind: u8,
    has_psk: bool,
    psk: Option<Zeroizing<[u8; 32]>>,
    local_static_priv: Zeroizing<[u8; 32]>,
    local_eph_priv: Zeroizing<[u8; 32]>,
    remote_static: [u8; 32],
    sym: SymmetricState,
    asks_refusal: bool,
    offered_pq: bool,
    offered_rekey: bool,
    pq_mode: PqMode,
}

impl InitiatorHandshake {
    /// Start an initiator handshake using the OS CSPRNG for the ephemeral key.
    // discipline-allow: suppression-reason mirrors Go session.Initiate handshake parameter set 1:1
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        channel: ChannelTag,
        kind: u8,
        responder_node_id: &str,
        remote_noise_pub: [u8; 32],
        local: &PenIdentity,
        psk: Option<[u8; 32]>,
        payload: &SessionPayload,
        pq_mode: PqMode,
        offer_rekey: bool,
    ) -> Result<(Self, Vec<u8>), NoiseError> {
        let mut eph_priv = Zeroizing::new([0u8; 32]);
        fill_random(eph_priv.as_mut())?;
        Self::start_with_ephemeral(
            channel,
            kind,
            responder_node_id,
            remote_noise_pub,
            local,
            psk,
            payload,
            pq_mode,
            offer_rekey,
            *eph_priv,
        )
    }

    /// Start an initiator handshake with an explicit 32-byte ephemeral private key (for golden vector tests).
    // discipline-allow: suppression-reason deterministic test entrypoint mirroring start() plus explicit ephemeral key
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_ephemeral(
        channel: ChannelTag,
        kind: u8,
        responder_node_id: &str,
        remote_noise_pub: [u8; 32],
        local: &PenIdentity,
        psk: Option<[u8; 32]>,
        payload: &SessionPayload,
        pq_mode: PqMode,
        offer_rekey: bool,
        eph_priv: [u8; 32],
    ) -> Result<(Self, Vec<u8>), NoiseError> {
        if !matches!(kind, KIND_SESSION | KIND_JOIN | KIND_ACCOUNT) {
            return Err(NoiseError::InvalidKind(kind));
        }
        if !valid_x25519_public(&remote_noise_pub) {
            return Err(NoiseError::Identity(IdentityError::InvalidX25519Public));
        }
        let has_psk = kind == KIND_JOIN;
        let psk_val = if has_psk {
            Some(Zeroizing::new(psk.ok_or(NoiseError::Crypto)?))
        } else {
            None
        };
        let (line, offered_pq) = encode_payload_with_offer(payload, pq_mode, offer_rekey)?;
        let offered_rekey = parse_rekey_interval(&line)? == NEGOTIATED_REKEY_INTERVAL;

        let proto = if has_psk {
            PROTOCOL_IKPSK2
        } else {
            PROTOCOL_IK
        };
        let mut sym = SymmetricState::new(proto);
        sym.mix_hash(&prologue(channel, responder_node_id, kind));
        sym.mix_hash(&remote_noise_pub);

        let eph_pub = x25519_public_from_private(&eph_priv);
        sym.mix_hash(&eph_pub);
        if has_psk {
            sym.mix_key(&eph_pub);
        }
        let es = x25519_dh(&eph_priv, &remote_noise_pub)?;
        sym.mix_key(es.as_ref());
        let enc_s = sym.encrypt_and_hash(local.noise_pub())?;
        let ss = x25519_dh(local.noise_priv(), &remote_noise_pub)?;
        sym.mix_key(ss.as_ref());
        let enc_payload = sym.encrypt_and_hash(&line)?;

        let mut msg1 = Vec::with_capacity(1 + 32 + enc_s.len() + enc_payload.len());
        msg1.push(kind);
        msg1.extend_from_slice(&eph_pub);
        msg1.extend_from_slice(&enc_s);
        msg1.extend_from_slice(&enc_payload);
        if msg1.len() > MAX_FIRST_MESSAGE {
            return Err(NoiseError::Message1TooLarge);
        }

        let state = Self {
            channel,
            kind,
            has_psk,
            psk: psk_val,
            local_static_priv: Zeroizing::new(*local.noise_priv()),
            local_eph_priv: Zeroizing::new(eph_priv),
            remote_static: remote_noise_pub,
            sym,
            asks_refusal: payload.refusal == Some(1),
            offered_pq,
            offered_rekey,
            pq_mode,
        };
        Ok((state, msg1))
    }

    /// Process responder's message 2 using the OS CSPRNG for ML-KEM-768 encapsulation.
    pub fn read_message2(self, msg2: &[u8]) -> Result<PendingInitiatorSession, NoiseError> {
        let mut kem_rand = Zeroizing::new([0u8; 32]);
        fill_random(kem_rand.as_mut())?;
        self.read_message2_with_kem_random(msg2, *kem_rand)
    }

    /// Process responder's message 2 with explicit 32-byte ML-KEM encapsulation randomness (golden vectors).
    pub fn read_message2_with_kem_random(
        mut self,
        msg2: &[u8],
        kem_random: [u8; 32],
    ) -> Result<PendingInitiatorSession, NoiseError> {
        if msg2.len() < 32 + 16 {
            return Err(NoiseError::BadMessage2);
        }
        let re = &msg2[..32];
        if !valid_x25519_public(re) {
            return Err(NoiseError::BadMessage2);
        }
        self.sym.mix_hash(re);
        if self.has_psk {
            self.sym.mix_key(re);
        }
        let ee = x25519_dh(&self.local_eph_priv, re).map_err(|_| NoiseError::BadMessage2)?;
        self.sym.mix_key(ee.as_ref());
        let se = x25519_dh(&self.local_static_priv, re).map_err(|_| NoiseError::BadMessage2)?;
        self.sym.mix_key(se.as_ref());
        if self.has_psk {
            let psk = self.psk.as_ref().ok_or(NoiseError::BadMessage2)?;
            self.sym.mix_key_and_hash(psk.as_ref());
        }
        let p2 = self
            .sym
            .decrypt_and_hash(&msg2[32..])
            .map_err(|_| NoiseError::BadMessage2)?;

        if self.asks_refusal
            && let Some(reason) = parse_explained_refusal(&p2)
        {
            return Err(NoiseError::ExplainedRefusal { reason });
        }

        let interval = parse_rekey_interval(&p2).map_err(|_| NoiseError::BadMessage2)?;
        if !self.offered_rekey && interval == NEGOTIATED_REKEY_INTERVAL {
            return Err(NoiseError::BadMessage2);
        }

        let (k_i2r, k_r2i) = self.sym.split();
        let h = self.sym.h;

        let classical_send = CipherState::new(*k_i2r, 0, interval);
        let classical_recv = CipherState::new(*k_r2i, 0, interval);

        if p2 == MSG2_CLASSICAL_PAYLOAD {
            if self.offered_pq && self.pq_mode == PqMode::Require {
                return Err(NoiseError::PqRequired);
            }
            return Ok(PendingInitiatorSession {
                classical_send,
                classical_recv,
                hybrid_send: None,
                hybrid_recv: None,
                kem_ct: None,
                handshake_hash: h,
                remote_static: self.remote_static,
                kind: self.kind,
                rekey_interval: interval,
                split_key_i2r: k_i2r,
                split_key_r2i: k_r2i,
                hybrid_key_i2r: None,
                hybrid_key_r2i: None,
            });
        }

        if let Some(ek) = parse_pq_accept(&p2) {
            if !self.offered_pq {
                return Err(NoiseError::BadMessage2);
            }
            let m = Zeroizing::new(kem_random);
            let (ct_arr, mut ss_arr) = ek.encapsulate_deterministic(&B32::from(*m));
            let ct = ct_arr.as_slice().to_vec();
            if ct.len() != MLKEM768_CT_LEN {
                ss_arr.as_mut_slice().zeroize();
                return Err(NoiseError::InvalidMlKem);
            }
            let mut ss = Zeroizing::new([0u8; 32]);
            ss.copy_from_slice(ss_arr.as_slice());
            ss_arr.as_mut_slice().zeroize();
            let (h_i2r, h_r2i) = derive_hybrid_keys(self.channel, &mut ss, &k_i2r, &k_r2i, &h, &ct);
            let hybrid_send = CipherState::new(*h_i2r, 0, interval);
            let hybrid_recv = CipherState::new(*h_r2i, 0, interval);
            return Ok(PendingInitiatorSession {
                classical_send,
                classical_recv,
                hybrid_send: Some(hybrid_send),
                hybrid_recv: Some(hybrid_recv),
                kem_ct: Some(ct),
                handshake_hash: h,
                remote_static: self.remote_static,
                kind: self.kind,
                rekey_interval: interval,
                split_key_i2r: k_i2r,
                split_key_r2i: k_r2i,
                hybrid_key_i2r: Some(h_i2r),
                hybrid_key_r2i: Some(h_r2i),
            });
        }

        // Classical answer that echoes rekey:65536 without pq.
        if self.offered_pq && self.pq_mode == PqMode::Require {
            return Err(NoiseError::PqRequired);
        }
        let expected = encode_payload_line(&PqAcceptLine {
            v: 1,
            pq: None,
            rekey: Some(NEGOTIATED_REKEY_INTERVAL),
        })
        .map_err(|_| NoiseError::BadMessage2)?;
        if interval != NEGOTIATED_REKEY_INTERVAL || p2 != expected {
            return Err(NoiseError::BadMessage2);
        }
        Ok(PendingInitiatorSession {
            classical_send,
            classical_recv,
            hybrid_send: None,
            hybrid_recv: None,
            kem_ct: None,
            handshake_hash: h,
            remote_static: self.remote_static,
            kind: self.kind,
            rekey_interval: interval,
            split_key_i2r: k_i2r,
            split_key_r2i: k_r2i,
            hybrid_key_i2r: None,
            hybrid_key_r2i: None,
        })
    }
}

/// Responder handshake state machine (used in Rust golden-vector verification and loopback tests).
pub struct ResponderHandshake {
    channel: ChannelTag,
    kind: u8,
    has_psk: bool,
    sym: SymmetricState,
    remote_eph: [u8; 32],
    pub remote_static: [u8; 32],
    pub payload: SessionPayload,
    pub rekey_interval: u64,
    pub offered_pq: bool,
}

impl ResponderHandshake {
    pub fn read_message1(
        channel: ChannelTag,
        local: &PenIdentity,
        responder_node_id: &str,
        msg1: &[u8],
        pq_mode: PqMode,
    ) -> Result<Self, NoiseError> {
        if msg1.is_empty() || msg1.len() > MAX_FIRST_MESSAGE {
            return Err(NoiseError::Message1TooLarge);
        }
        let kind = msg1[0];
        if !matches!(kind, KIND_SESSION | KIND_JOIN | KIND_ACCOUNT) {
            return Err(NoiseError::InvalidKind(kind));
        }
        if msg1.len() < 1 + 32 + 48 + 16 {
            return Err(NoiseError::Crypto);
        }
        let re_slice = &msg1[1..33];
        if !valid_x25519_public(re_slice) {
            return Err(NoiseError::Identity(IdentityError::InvalidX25519Public));
        }
        let mut remote_eph = [0u8; 32];
        remote_eph.copy_from_slice(re_slice);
        let has_psk = kind == KIND_JOIN;
        let proto = if has_psk {
            PROTOCOL_IKPSK2
        } else {
            PROTOCOL_IK
        };
        let mut sym = SymmetricState::new(proto);
        sym.mix_hash(&prologue(channel, responder_node_id, kind));
        sym.mix_hash(local.noise_pub());

        sym.mix_hash(&remote_eph);
        if has_psk {
            sym.mix_key(&remote_eph);
        }
        let es = x25519_dh(local.noise_priv(), &remote_eph)?;
        sym.mix_key(es.as_ref());
        let rs_vec = sym.decrypt_and_hash(&msg1[33..81])?;
        if !valid_x25519_public(&rs_vec) {
            return Err(NoiseError::Identity(IdentityError::InvalidX25519Public));
        }
        let remote_static: [u8; 32] = rs_vec.try_into().map_err(|_| NoiseError::Crypto)?;
        let ss = x25519_dh(local.noise_priv(), &remote_static)?;
        sym.mix_key(ss.as_ref());
        let line = sym.decrypt_and_hash(&msg1[81..])?;
        let body = validate_json_line(&line)?;
        let payload: SessionPayload =
            serde_json::from_slice(body).map_err(|_| NoiseError::MalformedPayload)?;
        if payload.v != 1 {
            return Err(NoiseError::MalformedPayload);
        }
        let rekey_interval = parse_rekey_interval(&line)?;
        let offered_pq = payload.pq.as_deref() == Some(PQ_KEM_NAME) && pq_mode != PqMode::Off;
        if pq_mode == PqMode::Require && !offered_pq {
            return Err(NoiseError::PqRequired);
        }

        Ok(Self {
            channel,
            kind,
            has_psk,
            sym,
            remote_eph,
            remote_static,
            payload,
            rekey_interval,
            offered_pq,
        })
    }

    /// Write an explained refusal message 2 (`{"v":1,"refused":reason}\n`).
    pub fn write_explained_refusal(
        mut self,
        reason: &str,
        eph_priv: [u8; 32],
    ) -> Result<Vec<u8>, NoiseError> {
        let eph_pub = x25519_public_from_private(&eph_priv);
        self.sym.mix_hash(&eph_pub);
        let ee = x25519_dh(&eph_priv, &self.remote_eph)?;
        self.sym.mix_key(ee.as_ref());
        let se = x25519_dh(&eph_priv, &self.remote_static)?;
        self.sym.mix_key(se.as_ref());
        let line = encode_payload_line(&RefusalLine {
            v: 1,
            refused: reason.to_owned(),
        })?;
        let ct = self.sym.encrypt_and_hash(&line)?;
        let mut msg2 = Vec::with_capacity(32 + ct.len());
        msg2.extend_from_slice(&eph_pub);
        msg2.extend_from_slice(&ct);
        Ok(msg2)
    }

    /// Write message 2 and return `(msg2, PendingResponderSession)`.
    pub fn write_message2(
        mut self,
        psk: Option<[u8; 32]>,
        eph_priv: [u8; 32],
        mlkem_seed: Option<[u8; 64]>,
    ) -> Result<(Vec<u8>, PendingResponderSession), NoiseError> {
        let eph_pub = x25519_public_from_private(&eph_priv);
        self.sym.mix_hash(&eph_pub);
        if self.has_psk {
            self.sym.mix_key(&eph_pub);
        }
        let ee = x25519_dh(&eph_priv, &self.remote_eph)?;
        self.sym.mix_key(ee.as_ref());
        let se = x25519_dh(&eph_priv, &self.remote_static)?;
        self.sym.mix_key(se.as_ref());
        if self.has_psk {
            let psk_bytes = psk.ok_or(NoiseError::Crypto)?;
            self.sym.mix_key_and_hash(&psk_bytes);
        }

        let rekey_echo =
            (self.rekey_interval == NEGOTIATED_REKEY_INTERVAL).then_some(NEGOTIATED_REKEY_INTERVAL);
        let mut dk_opt = None;
        let answer = if self.offered_pq {
            let seed_bytes = match mlkem_seed {
                Some(s) => Zeroizing::new(s),
                None => {
                    let mut s = Zeroizing::new([0u8; 64]);
                    fill_random(s.as_mut())?;
                    s
                }
            };
            let dk = ml_kem::DecapsulationKey::<MlKem768>::from_seed(Seed::from(*seed_bytes));
            let ek_bytes = dk.encapsulation_key().to_bytes();
            let line = encode_payload_line(&PqAcceptLine {
                v: 1,
                pq: Some(encode_b64url(ek_bytes.as_slice())),
                rekey: rekey_echo,
            })?;
            dk_opt = Some(dk);
            line
        } else if let Some(rekey) = rekey_echo {
            encode_payload_line(&PqAcceptLine {
                v: 1,
                pq: None,
                rekey: Some(rekey),
            })?
        } else {
            MSG2_CLASSICAL_PAYLOAD.to_vec()
        };

        let ct = self.sym.encrypt_and_hash(&answer)?;
        let mut msg2 = Vec::with_capacity(32 + ct.len());
        msg2.extend_from_slice(&eph_pub);
        msg2.extend_from_slice(&ct);

        let (k_i2r, k_r2i) = self.sym.split();
        let h = self.sym.h;
        let pending = PendingResponderSession {
            channel: self.channel,
            send: CipherState::new(*k_r2i, 0, self.rekey_interval),
            recv: CipherState::new(*k_i2r, 0, self.rekey_interval),
            dk: dk_opt,
            handshake_hash: h,
            remote_static: self.remote_static,
            kind: self.kind,
            rekey_interval: self.rekey_interval,
        };
        Ok((msg2, pending))
    }
}

pub struct PendingResponderSession {
    channel: ChannelTag,
    send: CipherState,
    recv: CipherState,
    dk: Option<ml_kem::DecapsulationKey<MlKem768>>,
    pub handshake_hash: [u8; 32],
    pub remote_static: [u8; 32],
    pub kind: u8,
    pub rekey_interval: u64,
}

impl PendingResponderSession {
    /// Complete responder confirmation from the 1 (classical) or 2 (hybrid) confirmation records.
    pub fn confirm(mut self, confirm_records: &[&[u8]]) -> Result<NoiseSession, NoiseError> {
        let (send, mut recv, hybrid) = if let Some(dk) = self.dk.take() {
            if confirm_records.len() != 2 {
                return Err(NoiseError::Crypto);
            }
            let ct = self.recv.decrypt_record(confirm_records[0])?;
            if ct.len() != MLKEM768_CT_LEN {
                return Err(NoiseError::InvalidMlKem);
            }
            let ct_arr: [u8; MLKEM768_CT_LEN] = ct
                .as_slice()
                .try_into()
                .map_err(|_| NoiseError::InvalidMlKem)?;
            let mut ss_arr = dk.decapsulate(&Array::from(ct_arr));
            let mut ss = Zeroizing::new([0u8; 32]);
            ss.copy_from_slice(ss_arr.as_slice());
            ss_arr.as_mut_slice().zeroize();
            let k_i2r = *self.recv.key_bytes();
            let k_r2i = *self.send.key_bytes();
            let (h_i2r, h_r2i) = derive_hybrid_keys(
                self.channel,
                &mut ss,
                &k_i2r,
                &k_r2i,
                &self.handshake_hash,
                &ct,
            );
            let mut h_recv = CipherState::new(*h_i2r, 0, self.rekey_interval);
            let confirm = h_recv.decrypt_record(confirm_records[1])?;
            if !confirm.is_empty() {
                return Err(NoiseError::NonEmptyConfirmation);
            }
            (
                CipherState::new(*h_r2i, 0, self.rekey_interval),
                h_recv,
                true,
            )
        } else {
            if confirm_records.len() != 1 {
                return Err(NoiseError::Crypto);
            }
            let confirm = self.recv.decrypt_record(confirm_records[0])?;
            if !confirm.is_empty() {
                return Err(NoiseError::NonEmptyConfirmation);
            }
            (self.send, self.recv, false)
        };
        let _ = &mut recv;
        Ok(NoiseSession {
            send,
            recv,
            handshake_hash: self.handshake_hash,
            remote_static: self.remote_static,
            kind: self.kind,
            hybrid,
            rekey_interval: self.rekey_interval,
        })
    }
}
