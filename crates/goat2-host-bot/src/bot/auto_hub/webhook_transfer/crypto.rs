use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use goat2_contracts::public_webhook::SealedWebhookSecret;
use goat2_host_core::gateway::webhooks::{WebhookSecret, WebhookUrlSecret};
use goat2_pen_proto::identity::{x25519_dh, x25519_public_from_private};
use hkdf::Hkdf;
use rand::RngCore as _;
use sha2_11::Sha256;
use zeroize::Zeroizing;

use super::TransferError;

const KDF_INFO: &[u8] = b"goat2-public-webhook-transfer/v1";
const MAX_SECRET_BYTES: usize = 64 * 1024;

/// What a sealed value is, bound into its associated data so one sealed part can never be opened as another.
#[derive(Clone, Copy)]
enum Purpose {
    /// The gateway signing secret (no label: the original v1 associated data).
    GatewaySecret,
    /// The routine's URL token, a credential of its own.
    UrlToken,
    /// The endpoint's declared URL secret.
    UrlSecret,
    /// The token of the webhook's public address on a relay.
    RouteToken,
}

fn associated_data(recipient_node_id: &str, transfer_id: &str, purpose: Purpose) -> Vec<u8> {
    let mut out = KDF_INFO.to_vec();
    out.extend_from_slice(b"\n");
    out.extend_from_slice(recipient_node_id.as_bytes());
    out.extend_from_slice(b"\n");
    out.extend_from_slice(transfer_id.as_bytes());
    match purpose {
        Purpose::GatewaySecret => {}
        Purpose::UrlToken => out.extend_from_slice(b"\nurl-token"),
        Purpose::UrlSecret => out.extend_from_slice(b"\nurl-secret"),
        Purpose::RouteToken => out.extend_from_slice(b"\nroute-token"),
    }
    out
}

fn decode<const N: usize>(value: &str) -> Result<[u8; N], TransferError> {
    URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| TransferError::Crypto)?
        .try_into()
        .map_err(|_| TransferError::Crypto)
}

/// The cipher key for one ephemeral exchange. The caller's shared secret and this key wipe themselves on drop.
fn key(
    shared: &[u8; 32],
    ephemeral_public: &[u8; 32],
) -> Result<Zeroizing<[u8; 32]>, TransferError> {
    let hkdf = Hkdf::<Sha256>::new(Some(ephemeral_public), shared);
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf.expand(KDF_INFO, key.as_mut_slice())
        .map_err(|_| TransferError::Crypto)?;
    Ok(key)
}

pub(super) fn seal_webhook_secret(
    secret: &WebhookSecret,
    transfer_id: &str,
    recipient_node_id: &str,
    recipient_public: &[u8; 32],
) -> Result<SealedWebhookSecret, TransferError> {
    seal(
        secret.as_bytes(),
        transfer_id,
        recipient_node_id,
        recipient_public,
        Purpose::GatewaySecret,
    )
}

/// Seal a routine's URL token to the target peer, under associated data distinct from the gateway secret's.
pub(super) fn seal_url_token(
    token: &str,
    transfer_id: &str,
    recipient_node_id: &str,
    recipient_public: &[u8; 32],
) -> Result<SealedWebhookSecret, TransferError> {
    seal(
        token.as_bytes(),
        transfer_id,
        recipient_node_id,
        recipient_public,
        Purpose::UrlToken,
    )
}

pub(super) fn open_url_token(
    sealed: &SealedWebhookSecret,
    transfer_id: &str,
    own_node_id: &str,
    own_private: &[u8; 32],
) -> Result<String, TransferError> {
    let bytes = open(
        sealed,
        transfer_id,
        own_node_id,
        own_private,
        Purpose::UrlToken,
    )?;
    String::from_utf8(bytes).map_err(|_| TransferError::Crypto)
}

/// Seal an endpoint's declared URL secret to the target peer.
pub(super) fn seal_url_secret(
    secret: &WebhookUrlSecret,
    transfer_id: &str,
    recipient_node_id: &str,
    recipient_public: &[u8; 32],
) -> Result<SealedWebhookSecret, TransferError> {
    seal(
        secret.as_bytes(),
        transfer_id,
        recipient_node_id,
        recipient_public,
        Purpose::UrlSecret,
    )
}

pub(super) fn open_url_secret(
    sealed: &SealedWebhookSecret,
    transfer_id: &str,
    own_node_id: &str,
    own_private: &[u8; 32],
) -> Result<WebhookUrlSecret, TransferError> {
    let bytes = Zeroizing::new(open(
        sealed,
        transfer_id,
        own_node_id,
        own_private,
        Purpose::UrlSecret,
    )?);
    let text = std::str::from_utf8(&bytes).map_err(|_| TransferError::Crypto)?;
    WebhookUrlSecret::new(text).map_err(|_| TransferError::Crypto)
}

/// Seal the token of a webhook's public address to the target peer.
pub(super) fn seal_route_token(
    token: &str,
    transfer_id: &str,
    recipient_node_id: &str,
    recipient_public: &[u8; 32],
) -> Result<SealedWebhookSecret, TransferError> {
    seal(
        token.as_bytes(),
        transfer_id,
        recipient_node_id,
        recipient_public,
        Purpose::RouteToken,
    )
}

pub(super) fn open_route_token(
    sealed: &SealedWebhookSecret,
    transfer_id: &str,
    own_node_id: &str,
    own_private: &[u8; 32],
) -> Result<String, TransferError> {
    let bytes = open(
        sealed,
        transfer_id,
        own_node_id,
        own_private,
        Purpose::RouteToken,
    )?;
    String::from_utf8(bytes).map_err(|_| TransferError::Crypto)
}

fn seal(
    plaintext: &[u8],
    transfer_id: &str,
    recipient_node_id: &str,
    recipient_public: &[u8; 32],
    purpose: Purpose,
) -> Result<SealedWebhookSecret, TransferError> {
    if plaintext.is_empty() || plaintext.len() > MAX_SECRET_BYTES {
        return Err(TransferError::Crypto);
    }
    let mut ephemeral_private = Zeroizing::new([0u8; 32]);
    rand::rng().fill_bytes(ephemeral_private.as_mut_slice());
    let ephemeral_public = x25519_public_from_private(&ephemeral_private);
    let shared = Zeroizing::new(
        x25519_dh(&ephemeral_private, recipient_public).map_err(|_| TransferError::Crypto)?,
    );
    let key = key(&shared, &ephemeral_public)?;
    let cipher =
        ChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(|_| TransferError::Crypto)?;
    let mut nonce = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce);
    let ciphertext = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plaintext,
                aad: &associated_data(recipient_node_id, transfer_id, purpose),
            },
        )
        .map_err(|_| TransferError::Crypto)?;
    Ok(SealedWebhookSecret {
        recipient_node_id: recipient_node_id.into(),
        ephemeral_public: URL_SAFE_NO_PAD.encode(ephemeral_public),
        nonce: URL_SAFE_NO_PAD.encode(nonce),
        ciphertext: URL_SAFE_NO_PAD.encode(ciphertext),
    })
}

pub(super) fn open_webhook_secret(
    sealed: &SealedWebhookSecret,
    transfer_id: &str,
    own_node_id: &str,
    own_private: &[u8; 32],
) -> Result<WebhookSecret, TransferError> {
    let plaintext = open(
        sealed,
        transfer_id,
        own_node_id,
        own_private,
        Purpose::GatewaySecret,
    )?;
    WebhookSecret::new(plaintext).map_err(|_| TransferError::Crypto)
}

fn open(
    sealed: &SealedWebhookSecret,
    transfer_id: &str,
    own_node_id: &str,
    own_private: &[u8; 32],
    purpose: Purpose,
) -> Result<Vec<u8>, TransferError> {
    if sealed.recipient_node_id != own_node_id {
        return Err(TransferError::Crypto);
    }
    let ephemeral_public: [u8; 32] = decode(&sealed.ephemeral_public)?;
    let nonce: [u8; 12] = decode(&sealed.nonce)?;
    if sealed.ciphertext.len() > (MAX_SECRET_BYTES + 16) * 4 / 3 + 4 {
        return Err(TransferError::Crypto);
    }
    let ciphertext = URL_SAFE_NO_PAD
        .decode(&sealed.ciphertext)
        .map_err(|_| TransferError::Crypto)?;
    if !(16..=MAX_SECRET_BYTES + 16).contains(&ciphertext.len()) {
        return Err(TransferError::Crypto);
    }
    let shared = Zeroizing::new(
        x25519_dh(own_private, &ephemeral_public).map_err(|_| TransferError::Crypto)?,
    );
    let key = key(&shared, &ephemeral_public)?;
    let cipher =
        ChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(|_| TransferError::Crypto)?;
    let plaintext = cipher
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: &ciphertext,
                aad: &associated_data(own_node_id, transfer_id, purpose),
            },
        )
        .map_err(|_| TransferError::Crypto)?;
    Ok(plaintext)
}
