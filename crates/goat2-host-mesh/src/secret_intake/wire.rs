//! Between the wire types, which hold base64url text, and the plain fields of the sealing module.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{
    SealedSecretEnvelope, SecretDelivery, SecretEnvelopeMeta, SecretIntakeOffer,
};
use goat2_pen_proto::secret_seal::{Envelope, Meta, Offer, SealError};

use super::IntakeRequest;

pub(super) fn bytes<const N: usize>(text: &str) -> Option<[u8; N]> {
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The request supplies the typed fields that the offer was made from.
pub(super) fn offer(offer: &Offer, request: &IntakeRequest<'_>) -> SecretIntakeOffer {
    let meta = &offer.meta;
    SecretIntakeOffer {
        meta: SecretEnvelopeMeta {
            version: meta.version,
            suite: meta.suite.clone(),
            host_id: meta.host_id.clone(),
            thread_id: request.thread_id.clone(),
            request_id: request.request_id.clone(),
            kind: request.kind.clone(),
            delivery: request.delivery.cloned(),
            canonical_origin: meta.canonical_origin.clone(),
            expires_at: meta.expires_at,
            intake_pub: URL_SAFE_NO_PAD.encode(meta.intake_pub),
        },
        host_sign_pub: URL_SAFE_NO_PAD.encode(offer.host_sign_pub),
        host_sig: URL_SAFE_NO_PAD.encode(offer.host_sig),
    }
}

pub(super) fn envelope(sealed: &SealedSecretEnvelope) -> Result<Envelope, SealError> {
    Ok(Envelope {
        meta: plain_meta(&sealed.meta)?,
        device_id: sealed.device_id.clone(),
        device_key_id: field(&sealed.device_key_id)?,
        ephemeral_pub: field(&sealed.ephemeral_pub)?,
        nonce: field(&sealed.nonce)?,
        ciphertext: URL_SAFE_NO_PAD
            .decode(&sealed.ciphertext)
            .map_err(|_| SealError::Malformed)?,
        device_sig: field(&sealed.device_sig)?,
    })
}

/// An offer of another machine, for the checks of the sealing module.
pub(crate) fn plain_offer(offer: &SecretIntakeOffer) -> Result<Offer, SealError> {
    Ok(Offer {
        meta: plain_meta(&offer.meta)?,
        host_sign_pub: field(&offer.host_sign_pub)?,
        host_sig: field(&offer.host_sig)?,
    })
}

fn plain_meta(meta: &SecretEnvelopeMeta) -> Result<Meta, SealError> {
    Ok(Meta {
        version: meta.version,
        suite: meta.suite.clone(),
        host_id: meta.host_id.clone(),
        thread_id: meta.thread_id.as_str().to_owned(),
        request_id: meta.request_id.as_str().to_owned(),
        kind: meta.kind.as_str().to_owned(),
        delivery: meta
            .delivery
            .as_ref()
            .map(SecretDelivery::as_str)
            .map(str::to_owned),
        canonical_origin: meta.canonical_origin.clone(),
        expires_at: meta.expires_at,
        intake_pub: field(&meta.intake_pub)?,
    })
}

pub(super) fn field<const N: usize>(text: &str) -> Result<[u8; N], SealError> {
    bytes(text).ok_or(SealError::Malformed)
}
