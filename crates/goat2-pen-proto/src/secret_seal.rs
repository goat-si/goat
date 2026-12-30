//! Sealed secret envelope, version 1. [v2] also binds what the person approved.
//!
//! A person's secret travels from their device to the one host that asked for it. The host makes an X25519 key for the
//! request and signs an [Offer]. The device checks the offer against what it shows ([verify_offer]), encrypts the value
//! to that key and signs the [Envelope]. Machines in between pass the envelope on and cannot read it.
//!
//! This module works on plain fields and knows nothing about the transport. The host decides whether a request was
//! already used before it calls [open].
//!
//! Signed bytes: a u32 big-endian length and the purpose, then for each field its number (u8), a present flag (u8), a
//! u32 big-endian length and the value. `Writer` is the only code that builds them.

use crate::pen::identity::{
    IdentityError, PenIdentity, fill_random, node_id, valid_x25519_public, verify_ed25519,
    x25519_dh, x25519_public_from_private,
};
use crate::pen::noise::hkdf_sha256;
use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, KeyInit, Nonce};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

pub const VERSION: u16 = 1;
pub const SUITE_V1: &str = "x25519-hkdf-sha256-chacha20poly1305-ed25519";
/// Padded sizes. The ciphertext shows only which of these a value fits.
pub const PAD_BUCKETS: [usize; 5] = [256, 1024, 4096, 16_384, 65_536];
/// Largest value: the last bucket without its length field.
pub const MAX_PLAIN_BYTES: usize = PAD_BUCKETS[PAD_BUCKETS.len() - 1] - PAD_LEN_BYTES;
/// Longest time an offer may be open.
pub const MAX_TTL_MS: i64 = 10 * 60 * 1000;
/// How far the device's clock may be behind the host's before a fresh offer looks too long.
pub const CLOCK_ALLOWANCE_MS: i64 = 2 * 60 * 1000;

/// A SHA-256 value.
pub type Digest32 = [u8; 32];

const PAD_LEN_BYTES: usize = 4;
const TAG_BYTES: usize = 16;
const PURPOSE_OFFER: &str = "goat2.secret-envelope.v1.offer";
const PURPOSE_KEY: &str = "goat2.secret-envelope.v1.key";
const PURPOSE_AEAD: &str = "goat2.secret-envelope.v1.aead";
const PURPOSE_DEVICE: &str = "goat2.secret-envelope.v1.device";

/// Why an offer or envelope was refused. No variant carries input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SealError {
    #[error("secret envelope: unsupported version or suite")]
    Unsupported,
    #[error("secret envelope: the offer is from another machine")]
    WrongHost,
    #[error("secret envelope: the offer is for another request")]
    WrongRequest,
    #[error("secret envelope: the offer expired")]
    Expired,
    #[error("secret envelope: the offer is valid for too long")]
    LifetimeTooLong,
    #[error("secret envelope: a public key was refused")]
    BadKey,
    #[error("secret envelope: a signature does not match")]
    BadSignature,
    #[error("secret envelope: the value is too long")]
    TooLong,
    #[error("secret envelope: malformed content")]
    Malformed,
    #[error("secret envelope: decryption failed")]
    Decrypt,
    #[error("secret envelope: no random numbers from the system")]
    Random,
    #[error("secret envelope: signing was refused")]
    SigningRefused,
}

impl From<IdentityError> for SealError {
    fn from(error: IdentityError) -> Self {
        match error {
            IdentityError::InvalidSignature => Self::BadSignature,
            IdentityError::RngFailed => Self::Random,
            _ => Self::BadKey,
        }
    }
}

/// What the host signs and both sides bind to: the request and the key made for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    pub version: u16,
    pub suite: String,
    /// The host's node id, derived from its signing key.
    pub host_id: String,
    pub thread_id: String,
    pub request_id: String,
    pub kind: String,
    pub delivery: Option<String>,
    pub canonical_origin: Option<String>,
    /// Unix milliseconds.
    pub expires_at: i64,
    pub intake_pub: [u8; 32],
}

#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub meta: Meta,
    pub host_sign_pub: [u8; 32],
    pub host_sig: [u8; 64],
}

#[derive(Clone, PartialEq, Eq)]
pub struct Envelope {
    pub meta: Meta,
    pub device_id: String,
    /// [device_key_id] of the key that signed.
    pub device_key_id: [u8; 16],
    pub ephemeral_pub: [u8; 32],
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
    pub device_sig: [u8; 64],
}

impl std::fmt::Debug for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Offer")
            .field("request_id", &self.meta.request_id)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Envelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Envelope")
            .field("request_id", &self.meta.request_id)
            .finish_non_exhaustive()
    }
}

/// What a host asks for in [issue_offer].
#[derive(Debug, Clone, Copy)]
pub struct OfferRequest<'a> {
    pub thread_id: &'a str,
    pub request_id: &'a str,
    pub kind: &'a str,
    pub delivery: Option<&'a str>,
    pub canonical_origin: Option<&'a str>,
    pub now_ms: i64,
    pub ttl_ms: i64,
}

/// The request as the device shows it to the person. Every field must equal the signed one.
#[derive(Debug, Clone, Copy)]
pub struct Expected<'a> {
    /// The node id this device knows for the machine from its own pairing with it. Never take it from a machine in
    /// between, a machine list or the offer: whoever supplies this id can read the value.
    pub host_id: &'a str,
    pub thread_id: &'a str,
    pub request_id: &'a str,
    pub kind: &'a str,
    pub delivery: Option<&'a str>,
    pub canonical_origin: Option<&'a str>,
    pub now_ms: i64,
}

/// The private key of one offer, together with what was offered. It cannot be copied and [open] takes it by value, so
/// it opens at most one envelope. Wiped on drop.
pub struct IntakeKey {
    secret: [u8; 32],
    meta: Meta,
}

impl Drop for IntakeKey {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

impl std::fmt::Debug for IntakeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IntakeKey(<redacted>)")
    }
}

/// An offer that passed [verify_offer]. [seal] takes nothing else.
#[derive(Debug, Clone)]
pub struct VerifiedOffer(Offer);

impl VerifiedOffer {
    pub fn meta(&self) -> &Meta {
        &self.0.meta
    }
}

/// An envelope whose device signature was checked by [verify_envelope]. [open] takes nothing else.
#[derive(Debug)]
pub struct VerifiedEnvelope(Envelope);

impl VerifiedEnvelope {
    pub fn envelope(&self) -> &Envelope {
        &self.0
    }
}

/// Id of a device's signing key: the first 16 bytes of its SHA-256.
pub fn device_key_id(sign_pub: &[u8; 32]) -> [u8; 16] {
    let sum = Sha256::digest(sign_pub);
    let mut id = [0u8; 16];
    id.copy_from_slice(&sum[..16]);
    id
}

/// Also builds the bytes of [crate::machine_check].
pub(crate) struct Writer(Vec<u8>);

impl Writer {
    pub(crate) fn new(purpose: &str) -> Result<Self, SealError> {
        let mut writer = Self(Vec::with_capacity(512));
        writer.sized(purpose.as_bytes())?;
        Ok(writer)
    }

    fn sized(&mut self, value: &[u8]) -> Result<(), SealError> {
        let len = u32::try_from(value.len()).map_err(|_| SealError::TooLong)?;
        self.0.extend_from_slice(&len.to_be_bytes());
        self.0.extend_from_slice(value);
        Ok(())
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub(crate) fn field(&mut self, number: u8, value: Option<&[u8]>) -> Result<(), SealError> {
        self.0
            .extend_from_slice(&[number, u8::from(value.is_some())]);
        self.sized(value.unwrap_or_default())
    }

    /// Fields 1 to 10.
    fn meta(&mut self, meta: &Meta) -> Result<(), SealError> {
        self.field(1, Some(&meta.version.to_be_bytes()))?;
        self.field(2, Some(meta.suite.as_bytes()))?;
        self.field(3, Some(meta.host_id.as_bytes()))?;
        self.field(4, Some(meta.thread_id.as_bytes()))?;
        self.field(5, Some(meta.request_id.as_bytes()))?;
        self.field(6, Some(meta.kind.as_bytes()))?;
        self.field(7, meta.delivery.as_deref().map(str::as_bytes))?;
        self.field(8, meta.canonical_origin.as_deref().map(str::as_bytes))?;
        self.field(9, Some(&meta.expires_at.to_be_bytes()))?;
        self.field(10, Some(&meta.intake_pub))
    }
}

fn offer_bytes(meta: &Meta) -> Result<Vec<u8>, SealError> {
    let mut writer = Writer::new(PURPOSE_OFFER)?;
    writer.meta(meta)?;
    Ok(writer.0)
}

/// Fields 1 to 13, for the key derivation and the AEAD data.
fn bound_bytes(purpose: &str, envelope: &Envelope) -> Result<Vec<u8>, SealError> {
    let mut writer = Writer::new(purpose)?;
    writer.meta(&envelope.meta)?;
    writer.field(11, Some(envelope.device_id.as_bytes()))?;
    writer.field(12, Some(&envelope.device_key_id))?;
    writer.field(13, Some(&envelope.ephemeral_pub))?;
    Ok(writer.0)
}

/// Fields 1 to 15: everything except the signature itself.
fn device_bytes(envelope: &Envelope) -> Result<Vec<u8>, SealError> {
    let mut writer = Writer(bound_bytes(PURPOSE_DEVICE, envelope)?);
    writer.field(14, Some(&envelope.nonce))?;
    writer.field(15, Some(&envelope.ciphertext))?;
    Ok(writer.0)
}

fn message_key(shared: &[u8; 32], envelope: &Envelope) -> Result<Zeroizing<[u8; 32]>, SealError> {
    Ok(derive_key(
        shared,
        &envelope.ephemeral_pub,
        &envelope.meta.intake_pub,
        &bound_bytes(PURPOSE_KEY, envelope)?,
    ))
}

fn derive_key(
    shared: &[u8; 32],
    ephemeral_pub: &[u8; 32],
    intake_pub: &[u8; 32],
    info: &[u8],
) -> Zeroizing<[u8; 32]> {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(ephemeral_pub);
    salt[32..].copy_from_slice(intake_pub);
    let okm = Zeroizing::new(hkdf_sha256(shared, &salt, info, 32));
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&okm);
    key
}

/// Pads and encrypts. The buffer never holds the value without being wiped.
fn encrypt(
    key: &[u8; 32],
    nonce: [u8; 12],
    data: &[u8],
    plain: &[u8],
) -> Result<Vec<u8>, SealError> {
    let mut buffer = pad(plain)?;
    ChaCha20Poly1305::new(key.into())
        .encrypt_in_place(&Nonce::from(nonce), data, &mut *buffer)
        .map_err(|_| SealError::TooLong)?;
    Ok(std::mem::take(&mut *buffer))
}

fn decrypt(
    key: &[u8; 32],
    nonce: [u8; 12],
    data: &[u8],
    ciphertext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, SealError> {
    let mut buffer = Zeroizing::new(ciphertext.to_vec());
    ChaCha20Poly1305::new(key.into())
        .decrypt_in_place(&Nonce::from(nonce), data, &mut *buffer)
        .map_err(|_| SealError::Decrypt)?;
    unpad(&buffer)
}

/// When an offer made now ends.
fn expires_at(now_ms: i64, ttl_ms: i64) -> Result<i64, SealError> {
    if !(1..=MAX_TTL_MS).contains(&ttl_ms) {
        return Err(SealError::LifetimeTooLong);
    }
    now_ms.checked_add(ttl_ms).ok_or(SealError::LifetimeTooLong)
}

fn pad(plain: &[u8]) -> Result<Zeroizing<Vec<u8>>, SealError> {
    let needed = plain.len() + PAD_LEN_BYTES;
    let size = PAD_BUCKETS
        .into_iter()
        .find(|bucket| *bucket >= needed)
        .ok_or(SealError::TooLong)?;
    let len = u32::try_from(plain.len()).map_err(|_| SealError::TooLong)?;
    // Room for the tag too: growing the buffer later would leave a copy of the value behind.
    let mut out = Zeroizing::new(Vec::with_capacity(size + TAG_BYTES));
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(plain);
    out.resize(size, 0);
    Ok(out)
}

fn unpad(padded: &[u8]) -> Result<Zeroizing<Vec<u8>>, SealError> {
    let (len, rest) = padded
        .split_first_chunk::<PAD_LEN_BYTES>()
        .ok_or(SealError::Malformed)?;
    let len = usize::try_from(u32::from_be_bytes(*len)).map_err(|_| SealError::Malformed)?;
    let (value, zeros) = rest.split_at_checked(len).ok_or(SealError::Malformed)?;
    let smallest = PAD_BUCKETS
        .into_iter()
        .find(|bucket| *bucket >= len + PAD_LEN_BYTES);
    if smallest != Some(padded.len()) || zeros.iter().fold(0, |all, byte| all | byte) != 0 {
        return Err(SealError::Malformed);
    }
    Ok(Zeroizing::new(value.to_vec()))
}

/// Host: make the key for one request and sign the offer.
pub fn issue_offer(
    host: &PenIdentity,
    request: &OfferRequest<'_>,
) -> Result<(IntakeKey, Offer), SealError> {
    let mut secret = Zeroizing::new([0u8; 32]);
    fill_random(secret.as_mut())?;
    issue_offer_with(host, request, &secret)
}

fn issue_offer_with(
    host: &PenIdentity,
    request: &OfferRequest<'_>,
    secret: &[u8; 32],
) -> Result<(IntakeKey, Offer), SealError> {
    let meta = Meta {
        version: VERSION,
        suite: SUITE_V1.to_owned(),
        host_id: host.node_id(),
        thread_id: request.thread_id.to_owned(),
        request_id: request.request_id.to_owned(),
        kind: request.kind.to_owned(),
        delivery: request.delivery.map(str::to_owned),
        canonical_origin: request.canonical_origin.map(str::to_owned),
        expires_at: expires_at(request.now_ms, request.ttl_ms)?,
        intake_pub: x25519_public_from_private(secret),
    };
    let host_sig = host.sign_ed25519(&offer_bytes(&meta)?)?;
    let key = IntakeKey {
        secret: *secret,
        meta: meta.clone(),
    };
    let offer = Offer {
        meta,
        host_sign_pub: *host.sign_pub(),
        host_sig,
    };
    Ok((key, offer))
}

/// Device: accept an offer only from the pinned machine, for exactly the request the person sees.
pub fn verify_offer(offer: Offer, expected: &Expected<'_>) -> Result<VerifiedOffer, SealError> {
    let meta = &offer.meta;
    if meta.version != VERSION || meta.suite != SUITE_V1 {
        return Err(SealError::Unsupported);
    }
    if meta.host_id != expected.host_id || node_id(&offer.host_sign_pub) != expected.host_id {
        return Err(SealError::WrongHost);
    }
    verify_ed25519(&offer.host_sign_pub, &offer_bytes(meta)?, &offer.host_sig)?;
    if meta.thread_id != expected.thread_id
        || meta.request_id != expected.request_id
        || meta.kind != expected.kind
        || meta.delivery.as_deref() != expected.delivery
        || meta.canonical_origin.as_deref() != expected.canonical_origin
    {
        return Err(SealError::WrongRequest);
    }
    let left = meta.expires_at.saturating_sub(expected.now_ms);
    if left <= 0 {
        return Err(SealError::Expired);
    }
    if left > MAX_TTL_MS + CLOCK_ALLOWANCE_MS {
        return Err(SealError::LifetimeTooLong);
    }
    if !valid_x25519_public(&meta.intake_pub) {
        return Err(SealError::BadKey);
    }
    Ok(VerifiedOffer(offer))
}

/// A sealed value without its signature. It holds ciphertext only.
pub struct PreparedEnvelope {
    envelope: Envelope,
    device_sign_pub: [u8; 32],
    signed: Vec<u8>,
}

impl std::fmt::Debug for PreparedEnvelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.envelope.fmt(f)
    }
}

impl PreparedEnvelope {
    pub fn bytes_to_sign(&self) -> &[u8] {
        &self.signed
    }

    /// Refuses an offer that ended while the person was asked, and a signature that does not match.
    pub fn finish(self, signature: [u8; 64], now_ms: i64) -> Result<Envelope, SealError> {
        if self.envelope.meta.expires_at <= now_ms {
            return Err(SealError::Expired);
        }
        self.sign(signature)
    }

    fn sign(mut self, signature: [u8; 64]) -> Result<Envelope, SealError> {
        verify_ed25519(&self.device_sign_pub, &self.signed, &signature)?;
        self.envelope.device_sig = signature;
        Ok(self.envelope)
    }
}

/// Device: encrypt plain for the offer. The signing key can stay in the device's keychain, and its prompt may take as
/// long as the offer lasts.
pub fn prepare(
    offer: &VerifiedOffer,
    device_id: &str,
    device_sign_pub: &[u8; 32],
    plain: &[u8],
) -> Result<PreparedEnvelope, SealError> {
    let mut secret = Zeroizing::new([0u8; 32]);
    let mut nonce = [0u8; 12];
    fill_random(secret.as_mut())?;
    fill_random(&mut nonce)?;
    prepare_with(offer, device_id, device_sign_pub, plain, &secret, nonce)
}

/// [prepare] and the signature in one step, for a signer that answers at once.
pub fn seal(
    offer: &VerifiedOffer,
    device_id: &str,
    device_sign_pub: &[u8; 32],
    plain: &[u8],
    sign: impl FnOnce(&[u8]) -> Result<[u8; 64], SealError>,
) -> Result<Envelope, SealError> {
    let prepared = prepare(offer, device_id, device_sign_pub, plain)?;
    let signature = sign(&prepared.signed)?;
    prepared.sign(signature)
}

/// [prepare] with fixed numbers, to compare with vector_v1.json. Never for a real value.
#[cfg(any(test, feature = "test-support"))]
pub fn prepare_fixed(
    offer: &VerifiedOffer,
    device_id: &str,
    device_sign_pub: &[u8; 32],
    plain: &[u8],
    secret: &[u8; 32],
    nonce: [u8; 12],
) -> Result<PreparedEnvelope, SealError> {
    prepare_with(offer, device_id, device_sign_pub, plain, secret, nonce)
}

fn prepare_with(
    offer: &VerifiedOffer,
    device_id: &str,
    device_sign_pub: &[u8; 32],
    plain: &[u8],
    secret: &[u8; 32],
    nonce: [u8; 12],
) -> Result<PreparedEnvelope, SealError> {
    let mut envelope = Envelope {
        meta: offer.0.meta.clone(),
        device_id: device_id.to_owned(),
        device_key_id: device_key_id(device_sign_pub),
        ephemeral_pub: x25519_public_from_private(secret),
        nonce,
        ciphertext: Vec::new(),
        device_sig: [0u8; 64],
    };
    let shared = x25519_dh(secret, &envelope.meta.intake_pub)?;
    let key = message_key(&shared, &envelope)?;
    let data = bound_bytes(PURPOSE_AEAD, &envelope)?;
    envelope.ciphertext = encrypt(&key, nonce, &data, plain)?;
    let signed = device_bytes(&envelope)?;
    Ok(PreparedEnvelope {
        envelope,
        device_sign_pub: *device_sign_pub,
        signed,
    })
}

/// Host: check the envelope against the signing key registered for its device.
pub fn verify_envelope(
    envelope: Envelope,
    device_sign_pub: &[u8; 32],
) -> Result<VerifiedEnvelope, SealError> {
    if envelope.meta.version != VERSION || envelope.meta.suite != SUITE_V1 {
        return Err(SealError::Unsupported);
    }
    if !PAD_BUCKETS
        .iter()
        .any(|bucket| bucket + TAG_BYTES == envelope.ciphertext.len())
    {
        return Err(SealError::Malformed);
    }
    if envelope.device_key_id != device_key_id(device_sign_pub) {
        return Err(SealError::BadKey);
    }
    verify_ed25519(
        device_sign_pub,
        &device_bytes(&envelope)?,
        &envelope.device_sig,
    )?;
    Ok(VerifiedEnvelope(envelope))
}

/// Host: decrypt. The caller has already recorded the request as used. An envelope for any other offer than the one
/// this key was made for is refused.
pub fn open(key: IntakeKey, envelope: &VerifiedEnvelope) -> Result<Zeroizing<Vec<u8>>, SealError> {
    let envelope = &envelope.0;
    if envelope.meta != key.meta {
        return Err(SealError::WrongRequest);
    }
    let shared = x25519_dh(&key.secret, &envelope.ephemeral_pub)?;
    let message_key = message_key(&shared, envelope)?;
    let data = bound_bytes(PURPOSE_AEAD, envelope)?;
    decrypt(&message_key, envelope.nonce, &data, &envelope.ciphertext)
}

pub mod v2;

#[cfg(test)]
mod tests;
