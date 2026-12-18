//! Offline trust envelope, version 3.
//!
//! Header (big endian):
//! `version(1)=3 | kind(1) | sequence(8) | issued_ms(8) | expires_ms(8) | key_epoch(4) |
//!  device_id(u16 len + utf8) | host_node_id(u16 len + utf8) | request_id(u16 len + utf8)`
//!
//! Downlink (host to phone, kinds 1 and 2):
//! `header | signer_pub(32) | ephemeral_p256_pub(65) | nonce(12) | ciphertext+tag | signature(64)`
//! key = HKDF-SHA256(ikm = ECDH(ephemeral, recipient), salt = ephemeral_pub | recipient_pub,
//! info = "goat-offline-trust-v3/downlink"); AAD = AAD_PREFIX | header | signer_pub | ephemeral_pub |
//! recipient_pub; signature = Ed25519(SIG_PREFIX | recipient_pub | everything before the signature).
//!
//! Uplink (phone to host, kind 3):
//! `header | signer_pub(32) | salt(32) | nonce(12) | ciphertext+tag | signature(64)`
//! key = HKDF-SHA256(ikm = uplink key, salt, info = "goat-offline-trust-v3/uplink"); AAD = AAD_PREFIX |
//! header | signer_pub; signature = Ed25519(SIG_PREFIX | everything before the signature).
//!
//! The phone side (Go oracle `pen/internal/phoneoracle/offline.go`, Rust `goat2-mobile-transport` `svc/outbox.rs`)
//! implements the same bytes; the interop tests pin both directions with fixtures produced by the other side.

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair};
use ring::{digest, hkdf};
use zeroize::Zeroizing;

use super::{OfflineTrustError, Result};

pub const ENVELOPE_VERSION: u8 = 3;
/// Largest plaintext one envelope carries.
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
/// Longest device id, host node id or request id.
pub const MAX_ID_LEN: usize = 128;
/// Longest lifetime one envelope may claim (7 days).
pub const MAX_ENVELOPE_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;
pub const UPLINK_KEY_LEN: usize = 32;
pub(crate) const P256_PUB_LEN: usize = 65;
pub(crate) const ED25519_PUB_LEN: usize = 32;
const SIG_LEN: usize = 64;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const UPLINK_SALT_LEN: usize = 32;
const FIXED_HEADER_LEN: usize = 1 + 1 + 8 + 8 + 8 + 4;
const AAD_PREFIX: &[u8] = b"goat-offline-trust-v3-aad\0";
pub(super) const SIG_PREFIX: &[u8] = b"goat-offline-trust-v3-sig\0";
const DOWNLINK_INFO: &[u8] = b"goat-offline-trust-v3/downlink";
const UPLINK_INFO: &[u8] = b"goat-offline-trust-v3/uplink";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EnvelopeKind {
    /// Host to phone: an opaque message.
    Message = 1,
    /// Host to phone: `key_epoch(4) | uplink_key(32)`, the key the phone seals approvals with.
    UplinkKeyGrant = 2,
    /// Phone to host: an approval decision.
    Approval = 3,
}

impl EnvelopeKind {
    fn from_byte(b: u8) -> Result<Self> {
        match b {
            1 => Ok(Self::Message),
            2 => Ok(Self::UplinkKeyGrant),
            3 => Ok(Self::Approval),
            _ => Err(OfflineTrustError::Malformed("unknown envelope kind")),
        }
    }

    pub fn is_downlink(self) -> bool {
        matches!(self, Self::Message | Self::UplinkKeyGrant)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvelopeHeader {
    pub kind: EnvelopeKind,
    pub sequence: u64,
    pub issued_ms: u64,
    pub expires_ms: u64,
    pub key_epoch: u32,
    pub device_id: String,
    pub host_node_id: String,
    pub request_id: String,
}

impl EnvelopeHeader {
    fn validate(&self) -> Result<()> {
        for id in [&self.device_id, &self.host_node_id, &self.request_id] {
            if id.is_empty() || id.len() > MAX_ID_LEN {
                return Err(OfflineTrustError::Malformed("id is empty or too long"));
            }
        }
        if self.sequence == 0 {
            return Err(OfflineTrustError::Malformed("sequence starts at 1"));
        }
        if self.expires_ms <= self.issued_ms
            || self.expires_ms - self.issued_ms > MAX_ENVELOPE_TTL_MS
        {
            return Err(OfflineTrustError::Malformed(
                "expiry outside the allowed window",
            ));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut out = Vec::with_capacity(
            FIXED_HEADER_LEN
                + 6
                + self.device_id.len()
                + self.host_node_id.len()
                + self.request_id.len(),
        );
        out.push(ENVELOPE_VERSION);
        out.push(self.kind as u8);
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(&self.issued_ms.to_be_bytes());
        out.extend_from_slice(&self.expires_ms.to_be_bytes());
        out.extend_from_slice(&self.key_epoch.to_be_bytes());
        for id in [&self.device_id, &self.host_node_id, &self.request_id] {
            let len =
                u16::try_from(id.len()).map_err(|_| OfflineTrustError::Malformed("id too long"))?;
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(id.as_bytes());
        }
        Ok(out)
    }

    /// Decodes the header at the start of an envelope; returns it and its length. The header is
    /// untrusted until the envelope's signature verified.
    pub fn decode(buf: &[u8]) -> Result<(Self, usize)> {
        let short = OfflineTrustError::Malformed("truncated header");
        if buf.len() < FIXED_HEADER_LEN {
            return Err(short);
        }
        if buf[0] != ENVELOPE_VERSION {
            return Err(OfflineTrustError::Malformed("unsupported envelope version"));
        }
        let kind = EnvelopeKind::from_byte(buf[1])?;
        let u64_at = |at: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&buf[at..at + 8]);
            u64::from_be_bytes(b)
        };
        let sequence = u64_at(2);
        let issued_ms = u64_at(10);
        let expires_ms = u64_at(18);
        let mut epoch = [0u8; 4];
        epoch.copy_from_slice(&buf[26..30]);
        let mut at = FIXED_HEADER_LEN;
        let mut ids = Vec::with_capacity(3);
        for _ in 0..3 {
            if buf.len() < at + 2 {
                return Err(OfflineTrustError::Malformed("truncated header"));
            }
            let len = usize::from(u16::from_be_bytes([buf[at], buf[at + 1]]));
            at += 2;
            if len > MAX_ID_LEN || buf.len() < at + len {
                return Err(OfflineTrustError::Malformed("truncated or oversized id"));
            }
            let id = std::str::from_utf8(&buf[at..at + len])
                .map_err(|_| OfflineTrustError::Malformed("id is not utf-8"))?;
            ids.push(id.to_owned());
            at += len;
        }
        let request_id = ids.pop().unwrap_or_default();
        let host_node_id = ids.pop().unwrap_or_default();
        let device_id = ids.pop().unwrap_or_default();
        let header = Self {
            kind,
            sequence,
            issued_ms,
            expires_ms,
            key_epoch: u32::from_be_bytes(epoch),
            device_id,
            host_node_id,
            request_id,
        };
        header.validate()?;
        Ok((header, at))
    }
}

/// An Ed25519 signing key (the host's for downlink, the phone's in tests for uplink).
pub struct EnvelopeSigner {
    pair: Ed25519KeyPair,
}

impl EnvelopeSigner {
    pub fn from_seed(seed: &[u8; 32]) -> Result<Self> {
        Ed25519KeyPair::from_seed_unchecked(seed)
            .map(|pair| Self { pair })
            .map_err(|_| OfflineTrustError::Crypto)
    }

    pub fn public_key(&self) -> [u8; ED25519_PUB_LEN] {
        let mut out = [0u8; ED25519_PUB_LEN];
        out.copy_from_slice(self.pair.public_key().as_ref());
        out
    }

    pub(super) fn sign(&self, msg: &[u8]) -> Vec<u8> {
        self.pair.sign(msg).as_ref().to_vec()
    }
}

/// A verified and decrypted envelope.
pub struct OpenedEnvelope {
    pub header: EnvelopeHeader,
    pub plaintext: Zeroizing<Vec<u8>>,
    /// SHA-256 of the whole envelope (the replay ledger key).
    pub digest: [u8; 32],
}

pub fn digest_of(envelope: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(digest::digest(&digest::SHA256, envelope).as_ref());
    out
}

struct KeyLen32;

impl hkdf::KeyType for KeyLen32 {
    fn len(&self) -> usize {
        32
    }
}

fn hkdf32(ikm: &[u8], salt: &[u8], info: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(ikm);
    let info = [info];
    let okm = prk
        .expand(&info, KeyLen32)
        .map_err(|_| OfflineTrustError::Crypto)?;
    let mut out = Zeroizing::new([0u8; 32]);
    okm.fill(&mut out[..])
        .map_err(|_| OfflineTrustError::Crypto)?;
    Ok(out)
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    SystemRandom::new()
        .fill(&mut out)
        .map_err(|_| OfflineTrustError::Crypto)?;
    Ok(out)
}

fn aead_key(key: &[u8; 32]) -> Result<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| OfflineTrustError::Crypto)
}

/// AES-256-GCM seal of `plaintext` with a fresh random nonce: `nonce | ciphertext+tag`.
pub(crate) fn seal_with(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    let nonce = random::<NONCE_LEN>()?;
    let mut buf = plaintext.to_vec();
    aead_key(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut buf,
        )
        .map_err(|_| OfflineTrustError::Crypto)?;
    let mut out = Vec::with_capacity(NONCE_LEN + buf.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&buf);
    Ok(out)
}

/// Opens what [`seal_with`] made.
pub(crate) fn open_with(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if sealed.len() < NONCE_LEN + TAG_LEN {
        return Err(OfflineTrustError::Tampered);
    }
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&sealed[..NONCE_LEN]);
    let mut buf = Zeroizing::new(sealed[NONCE_LEN..].to_vec());
    let len = aead_key(key)?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut buf,
        )
        .map_err(|_| OfflineTrustError::Tampered)?
        .len();
    buf.truncate(len);
    Ok(buf)
}

fn aad(header: &[u8], signer_pub: &[u8], extra: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(AAD_PREFIX.len() + header.len() + 32 + 130);
    out.extend_from_slice(AAD_PREFIX);
    out.extend_from_slice(header);
    out.extend_from_slice(signer_pub);
    for part in extra {
        out.extend_from_slice(part);
    }
    out
}

fn verify(signer_pub: &[u8], msg: &[u8], sig: &[u8]) -> Result<()> {
    ring::signature::UnparsedPublicKey::new(&ED25519, signer_pub)
        .verify(msg, sig)
        .map_err(|_| OfflineTrustError::Untrusted)
}

/// Seals a downlink envelope for the phone whose static P-256 public key (65 bytes, uncompressed) is
/// `recipient_p256`.
pub fn seal_downlink(
    signer: &EnvelopeSigner,
    recipient_p256: &[u8],
    header: &EnvelopeHeader,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    if !header.kind.is_downlink() {
        return Err(OfflineTrustError::Malformed("not a downlink kind"));
    }
    if plaintext.len() > MAX_PAYLOAD_BYTES {
        return Err(OfflineTrustError::PayloadTooLarge {
            max: MAX_PAYLOAD_BYTES,
        });
    }
    if recipient_p256.len() != P256_PUB_LEN {
        return Err(OfflineTrustError::Malformed(
            "recipient key is not an uncompressed P-256 key",
        ));
    }
    let hdr = header.encode()?;
    let rng = SystemRandom::new();
    let eph =
        EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| OfflineTrustError::Crypto)?;
    let eph_pub = eph
        .compute_public_key()
        .map_err(|_| OfflineTrustError::Crypto)?;
    let eph_pub = eph_pub.as_ref().to_vec();
    let mut salt = Vec::with_capacity(2 * P256_PUB_LEN);
    salt.extend_from_slice(&eph_pub);
    salt.extend_from_slice(recipient_p256);
    let key = agree_ephemeral(
        eph,
        &UnparsedPublicKey::new(&ECDH_P256, recipient_p256),
        |shared| hkdf32(shared, &salt, DOWNLINK_INFO),
    )
    .map_err(|_| OfflineTrustError::Malformed("recipient key is not a valid P-256 point"))??;
    let signer_pub = signer.public_key();
    let sealed = seal_with(
        &key,
        &aad(&hdr, &signer_pub, &[&eph_pub, recipient_p256]),
        plaintext,
    )?;
    let mut out =
        Vec::with_capacity(hdr.len() + ED25519_PUB_LEN + P256_PUB_LEN + sealed.len() + SIG_LEN);
    out.extend_from_slice(&hdr);
    out.extend_from_slice(&signer_pub);
    out.extend_from_slice(&eph_pub);
    out.extend_from_slice(&sealed);
    let mut msg = Vec::with_capacity(SIG_PREFIX.len() + P256_PUB_LEN + out.len());
    msg.extend_from_slice(SIG_PREFIX);
    msg.extend_from_slice(recipient_p256);
    msg.extend_from_slice(&out);
    out.extend_from_slice(&signer.sign(&msg));
    Ok(out)
}

/// Checks a downlink envelope's structure and host signature (the host cannot decrypt it: only the
/// phone holds the recipient key). Used before relaying a stored envelope.
pub fn verify_downlink(
    host_pub: &[u8; 32],
    recipient_p256: &[u8],
    envelope: &[u8],
) -> Result<EnvelopeHeader> {
    let (header, at) = EnvelopeHeader::decode(envelope)?;
    if !header.kind.is_downlink() {
        return Err(OfflineTrustError::Malformed("not a downlink kind"));
    }
    if envelope.len() < at + ED25519_PUB_LEN + P256_PUB_LEN + NONCE_LEN + TAG_LEN + SIG_LEN {
        return Err(OfflineTrustError::Malformed("truncated envelope"));
    }
    if &envelope[at..at + ED25519_PUB_LEN] != host_pub {
        return Err(OfflineTrustError::Untrusted);
    }
    let (body, sig) = envelope.split_at(envelope.len() - SIG_LEN);
    let mut msg = Vec::with_capacity(SIG_PREFIX.len() + recipient_p256.len() + body.len());
    msg.extend_from_slice(SIG_PREFIX);
    msg.extend_from_slice(recipient_p256);
    msg.extend_from_slice(body);
    verify(host_pub, &msg, sig)?;
    Ok(header)
}

/// Seals an uplink (phone to host) envelope. The phone does this in Go; the host uses it in tests.
pub fn seal_uplink(
    signer: &EnvelopeSigner,
    uplink_key: &[u8; UPLINK_KEY_LEN],
    header: &EnvelopeHeader,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    if header.kind != EnvelopeKind::Approval {
        return Err(OfflineTrustError::Malformed("not an uplink kind"));
    }
    if plaintext.len() > MAX_PAYLOAD_BYTES {
        return Err(OfflineTrustError::PayloadTooLarge {
            max: MAX_PAYLOAD_BYTES,
        });
    }
    let hdr = header.encode()?;
    let salt = random::<UPLINK_SALT_LEN>()?;
    let key = hkdf32(uplink_key, &salt, UPLINK_INFO)?;
    let signer_pub = signer.public_key();
    let sealed = seal_with(&key, &aad(&hdr, &signer_pub, &[]), plaintext)?;
    let mut out =
        Vec::with_capacity(hdr.len() + ED25519_PUB_LEN + UPLINK_SALT_LEN + sealed.len() + SIG_LEN);
    out.extend_from_slice(&hdr);
    out.extend_from_slice(&signer_pub);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&sealed);
    let mut msg = Vec::with_capacity(SIG_PREFIX.len() + out.len());
    msg.extend_from_slice(SIG_PREFIX);
    msg.extend_from_slice(&out);
    out.extend_from_slice(&signer.sign(&msg));
    Ok(out)
}

/// Verifies (signature by `expected_signer` first) and decrypts an uplink envelope.
pub fn open_uplink(
    expected_signer: &[u8; ED25519_PUB_LEN],
    uplink_key: &[u8; UPLINK_KEY_LEN],
    envelope: &[u8],
) -> Result<OpenedEnvelope> {
    let (header, at) = EnvelopeHeader::decode(envelope)?;
    if header.kind != EnvelopeKind::Approval {
        return Err(OfflineTrustError::Malformed("not an uplink kind"));
    }
    if envelope.len() < at + ED25519_PUB_LEN + UPLINK_SALT_LEN + NONCE_LEN + TAG_LEN + SIG_LEN {
        return Err(OfflineTrustError::Malformed("truncated envelope"));
    }
    let signer_pub = &envelope[at..at + ED25519_PUB_LEN];
    if signer_pub != expected_signer {
        return Err(OfflineTrustError::Untrusted);
    }
    let (body, sig) = envelope.split_at(envelope.len() - SIG_LEN);
    let mut msg = Vec::with_capacity(SIG_PREFIX.len() + body.len());
    msg.extend_from_slice(SIG_PREFIX);
    msg.extend_from_slice(body);
    verify(signer_pub, &msg, sig)?;
    let salt = &body[at + ED25519_PUB_LEN..at + ED25519_PUB_LEN + UPLINK_SALT_LEN];
    let key = hkdf32(uplink_key, salt, UPLINK_INFO)?;
    let plaintext = open_with(
        &key,
        &aad(&body[..at], signer_pub, &[]),
        &body[at + ED25519_PUB_LEN + UPLINK_SALT_LEN..],
    )?;
    if plaintext.len() > MAX_PAYLOAD_BYTES {
        return Err(OfflineTrustError::PayloadTooLarge {
            max: MAX_PAYLOAD_BYTES,
        });
    }
    Ok(OpenedEnvelope {
        header,
        plaintext,
        digest: digest_of(envelope),
    })
}
