//! Opening a sealed push (`goat.push.seal.v1`): the phone's half, in Rust. The phones run their own in Swift (the
//! notification service extension must stay small) and Kotlin; this one is the reference the shared vectors and the
//! host's tests hold them to.

use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::AeadInOut};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::sealed_push::{
    MAX_SEALED_PUSH_CT_CHARS, MAX_SEALED_PUSH_PLAINTEXT_BYTES, MAX_SEALED_PUSH_SEQ,
    SEALED_PUSH_TAG_BYTES, SEALED_PUSH_VERSION, SealedPushEnvelope, SealedPushPayload,
    associated_data, collapse_token, content_key_info, hkdf_salt, key_id, nonce_info,
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use thiserror::Error;
use zeroize::Zeroizing;

/// Exact base64url (no-padding) length of a 32-byte sealed-push root key.
const SEALED_PUSH_ROOT_KEY_B64_CHARS: usize = (32 * 4usize).div_ceil(3);
/// Exact base64url (no-padding) length of a 16-byte `kid`.
const SEALED_PUSH_KID_CHARS: usize = (16 * 4usize).div_ceil(3);
/// Shortest valid `ct`: at least 1 byte of plaintext plus the 16-byte AES-GCM tag.
const MIN_SEALED_PUSH_CT_CHARS: usize = ((SEALED_PUSH_TAG_BYTES + 1) * 4).div_ceil(3);
/// Exact lowercase hex length of a 16-byte `collapse_token`.
const SEALED_PUSH_COLLAPSE_TOKEN_CHARS: usize = 32;
/// Maximum byte length of sealed-push identifiers (`account_id`, `device_id`, `environment_id`).
const MAX_SEALED_PUSH_ID_BYTES: usize = 256;

/// Why an envelope was not opened. None of these may touch the replay ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum OpenError {
    #[error("the envelope is for another key or version")]
    Key,
    #[error("the envelope is malformed or too long")]
    Envelope,
    #[error("the envelope does not authenticate")]
    Authentication,
    #[error("the sealed payload is not valid")]
    Payload,
}

/// A phone's key, with the address it is good for.
pub struct PushSealKey {
    pub account_id: String,
    pub device_id: String,
    pub environment_id: String,
    pub epoch: u32,
    root: Zeroizing<[u8; 32]>,
}

impl std::fmt::Debug for PushSealKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushSealKey")
            .field("epoch", &self.epoch)
            .field("root", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

/// HMAC-SHA256 of `parts` joined.
fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> Result<Zeroizing<[u8; 32]>, OpenError> {
    let mut mac =
        <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| OpenError::Authentication)?;
    for part in parts {
        mac.update(part);
    }
    Ok(Zeroizing::new(mac.finalize().into_bytes().into()))
}

/// HKDF-SHA256 (RFC 5869) for an output of at most one hash, which is all a seal needs. Not `ring`: its assembly
/// keeps the linker from dropping dead code in the Apple archive (`check-apple-deps.sh`).
fn hkdf_sha256<const N: usize>(
    salt: &[u8],
    root: &[u8],
    info: &[u8],
) -> Result<Zeroizing<[u8; N]>, OpenError> {
    const { assert!(N <= 32) };
    let prk = hmac_sha256(salt, &[root])?;
    let block = hmac_sha256(&prk[..], &[info, &[1]])?;
    let mut out = Zeroizing::new([0u8; N]);
    out.copy_from_slice(&block[..N]);
    Ok(out)
}

impl PushSealKey {
    /// The key of a push_seal_key frame; None when it is not 32 bytes of base64url or identifiers
    /// exceed protocol bounds.
    pub fn new(
        account_id: &str,
        device_id: &str,
        environment_id: &str,
        epoch: u32,
        root_b64: &str,
    ) -> Option<Self> {
        let valid_id = |s: &str| !s.is_empty() && s.len() <= MAX_SEALED_PUSH_ID_BYTES;
        if !valid_id(account_id)
            || !valid_id(device_id)
            || !valid_id(environment_id)
            || root_b64.len() != SEALED_PUSH_ROOT_KEY_B64_CHARS
        {
            return None;
        }
        let raw = Zeroizing::new(URL_SAFE_NO_PAD.decode(root_b64).ok()?);
        Some(Self {
            account_id: account_id.to_owned(),
            device_id: device_id.to_owned(),
            environment_id: environment_id.to_owned(),
            epoch,
            root: Zeroizing::new(raw.as_slice().try_into().ok()?),
        })
    }

    pub fn kid(&self) -> String {
        key_id(&self.root)
    }

    /// The authenticated plaintext, before it is read as a payload.
    pub fn open_bytes(&self, e: &SealedPushEnvelope) -> Result<Zeroizing<Vec<u8>>, OpenError> {
        if e.v != SEALED_PUSH_VERSION
            || e.ep != self.epoch
            || e.kid.len() != SEALED_PUSH_KID_CHARS
            || e.kid != self.kid()
        {
            return Err(OpenError::Key);
        }
        // P2-9c: Enforce strict bounded field and ciphertext lengths BEFORE base64url decoding,
        // HKDF derivation, AAD allocation, or AEAD decryption.
        if e.ct.len() < MIN_SEALED_PUSH_CT_CHARS
            || e.ct.len() > MAX_SEALED_PUSH_CT_CHARS
            || e.collapse_token.len() != SEALED_PUSH_COLLAPSE_TOKEN_CHARS
            || !e
                .collapse_token
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || e.device_id.len() > MAX_SEALED_PUSH_ID_BYTES
            || e.seq == 0
            || e.seq > MAX_SEALED_PUSH_SEQ
        {
            return Err(OpenError::Envelope);
        }
        let mut data = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(&e.ct)
                .map_err(|_| OpenError::Envelope)?,
        );
        if data.len() <= SEALED_PUSH_TAG_BYTES
            || data.len() > MAX_SEALED_PUSH_PLAINTEXT_BYTES + SEALED_PUSH_TAG_BYTES
        {
            return Err(OpenError::Envelope);
        }
        let salt = hkdf_salt(&self.account_id, &self.device_id);
        let key = hkdf_sha256::<32>(&salt, &self.root[..], &content_key_info(e.ep, e.seq))?;
        let nonce = hkdf_sha256::<12>(&salt, &self.root[..], &nonce_info(e.ep, e.seq))?;
        let aad = associated_data(
            &self.account_id,
            &self.device_id,
            e.ep,
            e.seq,
            e.op,
            &e.collapse_token,
        );
        Aes256Gcm::new((&*key).into())
            .decrypt_in_place(&Nonce::from(*nonce), &aad, &mut *data)
            .map_err(|_| OpenError::Authentication)?;
        Ok(data)
    }

    /// The payload, when it authenticates and says what its envelope says: the same operation and collapse slot, from
    /// the computer this key belongs to. One computer cannot speak for another.
    pub fn open(&self, e: &SealedPushEnvelope) -> Result<SealedPushPayload, OpenError> {
        let data = self.open_bytes(e)?;
        let payload: SealedPushPayload =
            serde_json::from_slice(&data).map_err(|_| OpenError::Payload)?;
        let agrees = payload.is_valid()
            && payload.op == e.op
            && payload.environment_id == self.environment_id
            && collapse_token(&self.root, &payload.structural_key) == e.collapse_token;
        agrees.then_some(payload).ok_or(OpenError::Payload)
    }
}
