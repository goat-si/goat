//! Opening a sealed push (`goat.push.seal.v1`): the phone's half, in Rust. The phones run their own in Swift (the
//! notification service extension must stay small) and Kotlin; this one is the reference the shared vectors and the
//! host's tests hold them to.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::sealed_push::{
    MAX_SEALED_PUSH_PLAINTEXT_BYTES, SEALED_PUSH_TAG_BYTES, SEALED_PUSH_VERSION,
    SealedPushEnvelope, SealedPushPayload, associated_data, collapse_token, content_key_info,
    hkdf_salt, key_id, nonce_info,
};
use ring::{aead, hkdf};
use thiserror::Error;
use zeroize::Zeroizing;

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

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

impl PushSealKey {
    /// The key of a push_seal_key frame; None when it is not 32 bytes of base64url.
    pub fn new(
        account_id: &str,
        device_id: &str,
        environment_id: &str,
        epoch: u32,
        root_b64: &str,
    ) -> Option<Self> {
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
        if e.v != SEALED_PUSH_VERSION || e.kid != self.kid() || e.ep != self.epoch {
            return Err(OpenError::Key);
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
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(&self.root[..]);
        let mut key = Zeroizing::new([0u8; 32]);
        let mut nonce = [0u8; 12];
        prk.expand(&[&content_key_info(e.ep, e.seq)], Len(32))
            .and_then(|okm| okm.fill(&mut key[..]))
            .and_then(|()| {
                prk.expand(&[&nonce_info(e.ep, e.seq)], Len(12))?
                    .fill(&mut nonce)
            })
            .map_err(|_| OpenError::Authentication)?;
        let aad = associated_data(
            &self.account_id,
            &self.device_id,
            e.ep,
            e.seq,
            e.op,
            &e.collapse_token,
        );
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, &key[..])
            .map_err(|_| OpenError::Authentication)?;
        let len = aead::LessSafeKey::new(key)
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(aad),
                &mut data[..],
            )
            .map_err(|_| OpenError::Authentication)?
            .len();
        data.truncate(len);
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
