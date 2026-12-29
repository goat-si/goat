//! Sealed secret envelope, version 2.
//!
//! Version 1 proves which request an answer is for. Version 2 also proves what the person approved ([Binding]): the
//! approval offer, the destination, its config revision, how long the value may be kept and who may use it. All of it is
//! in the host's signature, the key derivation, the AEAD data and the device's signature.
//!
//! The target host alone judges the expiry. A device's clock may differ, so nothing on the device side reads one.
//!
//! The byte format is the one of version 1 with other field numbers. The purposes differ, so no signature or key of one
//! version is valid in the other.

use super::{
    Digest32, PAD_BUCKETS, SUITE_V1, SealError, TAG_BYTES, Writer, decrypt, derive_key,
    device_key_id, encrypt, expires_at,
};
use crate::pen::identity::{
    PenIdentity, fill_random, node_id, valid_x25519_public, verify_ed25519, x25519_dh,
    x25519_public_from_private,
};
use zeroize::Zeroizing;

pub const VERSION: u16 = 2;

const PURPOSE_OFFER: &str = "goat2.secret-envelope.v2.offer";
const PURPOSE_KEY: &str = "goat2.secret-envelope.v2.key";
const PURPOSE_AEAD: &str = "goat2.secret-envelope.v2.aead";
const PURPOSE_DEVICE: &str = "goat2.secret-envelope.v2.device";

/// Where the value goes. It can go nowhere else.
#[derive(Clone, PartialEq, Eq)]
pub enum Sink {
    ProviderCredential {
        instance_id: String,
        flow_id: String,
        interaction_id: String,
        field: String,
        destination_origin: String,
    },
    McpEnvSecret {
        server_id: String,
        env_key: String,
        executable_sha256: Digest32,
        argv_sha256: Digest32,
    },
    OAuthCallback {
        flow_id: String,
        state_hash: Digest32,
        redirect_uri: String,
    },
    ConnectorSecret {
        connector_id: String,
        field: String,
        destination_origin: String,
    },
    BrowserFill {
        origin: String,
        field_hint: String,
    },
}

impl Sink {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::ProviderCredential { .. } => "provider_credential",
            Self::McpEnvSecret { .. } => "mcp_env_secret",
            Self::OAuthCallback { .. } => "oauth_callback",
            Self::ConnectorSecret { .. } => "connector_secret",
            Self::BrowserFill { .. } => "browser_fill",
        }
    }

    fn bytes(&self) -> Result<Writer, SealError> {
        let fields: [&[u8]; 5] = match self {
            Self::ProviderCredential {
                instance_id,
                flow_id,
                interaction_id,
                field,
                destination_origin,
            } => [
                instance_id.as_bytes(),
                flow_id.as_bytes(),
                interaction_id.as_bytes(),
                field.as_bytes(),
                destination_origin.as_bytes(),
            ],
            Self::McpEnvSecret {
                server_id,
                env_key,
                executable_sha256,
                argv_sha256,
            } => [
                server_id.as_bytes(),
                env_key.as_bytes(),
                executable_sha256,
                argv_sha256,
                &[],
            ],
            Self::OAuthCallback {
                flow_id,
                state_hash,
                redirect_uri,
            } => [
                flow_id.as_bytes(),
                state_hash,
                redirect_uri.as_bytes(),
                &[],
                &[],
            ],
            Self::ConnectorSecret {
                connector_id,
                field,
                destination_origin,
            } => [
                connector_id.as_bytes(),
                field.as_bytes(),
                destination_origin.as_bytes(),
                &[],
                &[],
            ],
            Self::BrowserFill { origin, field_hint } => {
                [origin.as_bytes(), field_hint.as_bytes(), &[], &[], &[]]
            }
        };
        let mut writer = Writer::new(self.kind())?;
        for (number, value) in (1..).zip(fields) {
            writer.field(number, Some(value))?;
        }
        Ok(writer)
    }
}

/// Only the kind: addresses and ids of a person's accounts stay out of logs.
impl std::fmt::Debug for Sink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.kind())
    }
}

/// How long the target may keep the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Durability {
    #[default]
    Once,
    Run,
    Keep,
}

impl Durability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Run => "run",
            Self::Keep => "keep",
        }
    }
}

/// Who may use the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowedCallers {
    /// Only work that a person started.
    PersonStarted,
    /// Only these bots, in this order.
    NamedBots(Vec<String>),
}

impl AllowedCallers {
    fn bytes(&self) -> Result<Writer, SealError> {
        match self {
            Self::PersonStarted => Writer::new("person_started"),
            Self::NamedBots(bots) => {
                let mut writer = Writer::new("named_bots")?;
                for bot in bots {
                    writer.field(1, Some(bot.as_bytes()))?;
                }
                Ok(writer)
            }
        }
    }
}

/// What the person approved. The host offers it, and the device compares it with what it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub offer_id: String,
    /// SHA-256 of the approval offer the person saw.
    pub approval_offer_hash: Digest32,
    pub sink: Sink,
    pub config_revision: u64,
    pub durability: Durability,
    pub allowed_callers: AllowedCallers,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    pub version: u16,
    pub suite: String,
    /// The host's node id, derived from its signing key.
    pub host_id: String,
    pub binding: Binding,
    /// Random for each offer. It is not the nonce of the encryption.
    pub nonce: [u8; 16],
    /// Random for each start of the target host.
    pub boot_id: [u8; 16],
    /// Unix milliseconds on the target's clock.
    pub expires_at_ms: i64,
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
        f.debug_struct("OfferV2")
            .field("offer_id", &self.meta.binding.offer_id)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Envelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvelopeV2")
            .field("offer_id", &self.meta.binding.offer_id)
            .finish_non_exhaustive()
    }
}

/// The private key of one offer. [open] takes it by value, so it opens at most one envelope. Wiped on drop. It lies in
/// a box, so moving this leaves no copy behind.
pub struct IntakeKey {
    secret: Box<Zeroizing<[u8; 32]>>,
    meta: Meta,
}

impl std::fmt::Debug for IntakeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IntakeKeyV2(<redacted>)")
    }
}

/// An offer that passed [verify_offer]. [prepare] takes nothing else.
#[derive(Debug, Clone)]
pub struct VerifiedOffer(Offer);

/// An envelope whose device signature was checked by [verify_envelope]. [open] takes nothing else.
#[derive(Debug)]
pub struct VerifiedEnvelope(Envelope);

impl VerifiedEnvelope {
    pub fn envelope(&self) -> &Envelope {
        &self.0
    }
}

/// Fields 1 to 13.
fn put_meta(writer: &mut Writer, meta: &Meta) -> Result<(), SealError> {
    let binding = &meta.binding;
    writer.field(1, Some(&meta.version.to_be_bytes()))?;
    writer.field(2, Some(meta.suite.as_bytes()))?;
    writer.field(3, Some(meta.host_id.as_bytes()))?;
    writer.field(4, Some(binding.offer_id.as_bytes()))?;
    writer.field(5, Some(&binding.approval_offer_hash))?;
    writer.field(6, Some(binding.sink.bytes()?.bytes()))?;
    writer.field(7, Some(&binding.config_revision.to_be_bytes()))?;
    writer.field(8, Some(binding.durability.as_str().as_bytes()))?;
    writer.field(9, Some(binding.allowed_callers.bytes()?.bytes()))?;
    writer.field(10, Some(&meta.nonce))?;
    writer.field(11, Some(&meta.boot_id))?;
    writer.field(12, Some(&meta.expires_at_ms.to_be_bytes()))?;
    writer.field(13, Some(&meta.intake_pub))
}

fn offer_bytes(meta: &Meta) -> Result<Writer, SealError> {
    let mut writer = Writer::new(PURPOSE_OFFER)?;
    put_meta(&mut writer, meta)?;
    Ok(writer)
}

/// Fields 1 to 16, for the key derivation and the AEAD data.
fn bound_bytes(purpose: &str, envelope: &Envelope) -> Result<Writer, SealError> {
    let mut writer = Writer::new(purpose)?;
    put_meta(&mut writer, &envelope.meta)?;
    writer.field(14, Some(envelope.device_id.as_bytes()))?;
    writer.field(15, Some(&envelope.device_key_id))?;
    writer.field(16, Some(&envelope.ephemeral_pub))?;
    Ok(writer)
}

/// Fields 1 to 18: everything except the signature itself.
fn device_bytes(envelope: &Envelope) -> Result<Writer, SealError> {
    let mut writer = bound_bytes(PURPOSE_DEVICE, envelope)?;
    writer.field(17, Some(&envelope.nonce))?;
    writer.field(18, Some(&envelope.ciphertext))?;
    Ok(writer)
}

fn message_key(shared: &[u8; 32], envelope: &Envelope) -> Result<Zeroizing<[u8; 32]>, SealError> {
    Ok(derive_key(
        shared,
        &envelope.ephemeral_pub,
        &envelope.meta.intake_pub,
        bound_bytes(PURPOSE_KEY, envelope)?.bytes(),
    ))
}

fn supported(meta: &Meta) -> Result<(), SealError> {
    if meta.version != VERSION || meta.suite != SUITE_V1 {
        return Err(SealError::Unsupported);
    }
    Ok(())
}

/// Host: make the key and the nonce for one offer and sign it.
pub fn issue_offer(
    host: &PenIdentity,
    binding: Binding,
    boot_id: [u8; 16],
    now_ms: i64,
    ttl_ms: i64,
) -> Result<(IntakeKey, Offer), SealError> {
    let mut secret = Zeroizing::new([0u8; 32]);
    let mut nonce = [0u8; 16];
    fill_random(secret.as_mut())?;
    fill_random(&mut nonce)?;
    let expires_at_ms = expires_at(now_ms, ttl_ms)?;
    issue_offer_with(host, binding, (nonce, boot_id), expires_at_ms, &secret)
}

fn issue_offer_with(
    host: &PenIdentity,
    binding: Binding,
    (nonce, boot_id): ([u8; 16], [u8; 16]),
    expires_at_ms: i64,
    secret: &[u8; 32],
) -> Result<(IntakeKey, Offer), SealError> {
    let meta = Meta {
        version: VERSION,
        suite: SUITE_V1.to_owned(),
        host_id: host.node_id(),
        binding,
        nonce,
        boot_id,
        expires_at_ms,
        intake_pub: x25519_public_from_private(secret),
    };
    let host_sig = host.sign_ed25519(offer_bytes(&meta)?.bytes())?;
    let mut kept = Box::new(Zeroizing::new([0u8; 32]));
    kept.copy_from_slice(secret);
    let key = IntakeKey {
        secret: kept,
        meta: meta.clone(),
    };
    let offer = Offer {
        meta,
        host_sign_pub: *host.sign_pub(),
        host_sig,
    };
    Ok((key, offer))
}

/// Device: accept an offer only from the pinned machine, for exactly what the person approved. host_id is the node id
/// this device knows for the machine from its own pairing, never one from a machine in between.
pub fn verify_offer(
    offer: Offer,
    host_id: &str,
    approved: &Binding,
) -> Result<VerifiedOffer, SealError> {
    let meta = &offer.meta;
    supported(meta)?;
    if meta.host_id != host_id || node_id(&offer.host_sign_pub) != host_id {
        return Err(SealError::WrongHost);
    }
    verify_ed25519(
        &offer.host_sign_pub,
        offer_bytes(meta)?.bytes(),
        &offer.host_sig,
    )?;
    if meta.binding != *approved {
        return Err(SealError::WrongRequest);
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
    signed: Writer,
}

impl std::fmt::Debug for PreparedEnvelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.envelope.fmt(f)
    }
}

impl PreparedEnvelope {
    pub fn bytes_to_sign(&self) -> &[u8] {
        self.signed.bytes()
    }

    /// Refuses a signature that does not match.
    pub fn finish(mut self, signature: [u8; 64]) -> Result<Envelope, SealError> {
        verify_ed25519(&self.device_sign_pub, self.signed.bytes(), &signature)?;
        self.envelope.device_sig = signature;
        Ok(self.envelope)
    }
}

/// Device or host: seal plaintext for a verified offer and sign the envelope in one step.
pub fn seal(
    offer: &VerifiedOffer,
    device_id: &str,
    device_sign_pub: &[u8; 32],
    plain: &[u8],
    sign: impl FnOnce(&[u8]) -> Result<[u8; 64], SealError>,
) -> Result<Envelope, SealError> {
    let prepared = prepare(offer, device_id, device_sign_pub, plain)?;
    let signature = sign(prepared.bytes_to_sign())?;
    prepared.finish(signature)
}

/// Device: encrypt plain for the offer. The signing key can stay in the device's keychain.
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
    envelope.ciphertext = encrypt(&key, nonce, data.bytes(), plain)?;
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
    supported(&envelope.meta)?;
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
        device_bytes(&envelope)?.bytes(),
        &envelope.device_sig,
    )?;
    Ok(VerifiedEnvelope(envelope))
}

/// Host: decrypt. The caller has already recorded the offer as used. An envelope for any other offer than the one this
/// key was made for is refused.
pub fn open(key: IntakeKey, envelope: &VerifiedEnvelope) -> Result<Zeroizing<Vec<u8>>, SealError> {
    let envelope = &envelope.0;
    if envelope.meta != key.meta {
        return Err(SealError::WrongRequest);
    }
    let shared = x25519_dh(&key.secret, &envelope.ephemeral_pub)?;
    let message_key = message_key(&shared, envelope)?;
    let data = bound_bytes(PURPOSE_AEAD, envelope)?;
    decrypt(
        &message_key,
        envelope.nonce,
        data.bytes(),
        &envelope.ciphertext,
    )
}

#[cfg(test)]
mod tests;
