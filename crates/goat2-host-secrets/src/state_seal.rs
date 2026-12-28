//! AEAD sealing for consent-gated, origin-scoped browser state handoff (`browser.export_state`
//! and `browser.import_state`).
//!
//! Security invariants:
//! - Payloads are encrypted in-transit with AES-256-GCM + HKDF-SHA256 subkeys + fresh 96-bit
//!   CSPRNG nonces per seal.
//! - Additional Authenticated Data (AAD) binds `(schema_version, session_id, sorted_origins)` so
//!   sealed blobs cannot be replayed across sessions or widened to unconsented origins.
//! - Cookie and storage values are zeroized on drop and NEVER printed by `Debug`.

use std::collections::BTreeSet;

use base64::Engine as _;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::requests::normalize_secret_origin;

pub const STATE_SEAL_SCHEMA_VERSION: u32 = 1;
const SUBKEY_SALT: &[u8] = b"goat2-browser-state-handoff-v1";
const KEY_ID_BYTES: usize = 8;

/// 256-bit ephemeral/session sealing key for browser state handoff. Redacted `Debug`, zeroized on drop.
pub struct StateSealKey {
    key_id: String,
    bytes: Zeroizing<[u8; 32]>,
}

impl ZeroizeOnDrop for StateSealKey {}

impl std::fmt::Debug for StateSealKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StateSealKey")
            .field("key_id", &self.key_id)
            .field("bytes", &"<redacted>")
            .finish()
    }
}

impl StateSealKey {
    pub fn generate() -> Result<Self, StateSealError> {
        let rng = SystemRandom::new();
        let mut raw = Zeroizing::new([0u8; 32]);
        rng.fill(raw.as_mut()).map_err(|_| StateSealError::Crypto)?;
        let mut id_bytes = [0u8; KEY_ID_BYTES];
        rng.fill(&mut id_bytes)
            .map_err(|_| StateSealError::Crypto)?;
        let mut key_id = String::with_capacity(KEY_ID_BYTES * 2);
        for b in id_bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut key_id, "{b:02x}");
        }
        Ok(Self { key_id, bytes: raw })
    }

    pub fn from_bytes(key_id: impl Into<String>, bytes: [u8; 32]) -> Self {
        Self {
            key_id: key_id.into(),
            bytes: Zeroizing::new(bytes),
        }
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }
}

/// One browser cookie captured for a consented origin. `Debug` never prints `value`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserCookieRecord {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
}

impl Drop for BrowserCookieRecord {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

impl std::fmt::Debug for BrowserCookieRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserCookieRecord")
            .field("name", &self.name)
            .field("domain", &self.domain)
            .field("path", &self.path)
            .field("secure", &self.secure)
            .field("http_only", &self.http_only)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// `localStorage` and `sessionStorage` entries for one consented origin. `Debug` never prints values.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OriginStorageRecords {
    pub origin: String,
    #[serde(default)]
    pub local_storage: Vec<(String, String)>,
    #[serde(default)]
    pub session_storage: Vec<(String, String)>,
}

impl Drop for OriginStorageRecords {
    fn drop(&mut self) {
        for (_, v) in &mut self.local_storage {
            v.zeroize();
        }
        for (_, v) in &mut self.session_storage {
            v.zeroize();
        }
    }
}

impl std::fmt::Debug for OriginStorageRecords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OriginStorageRecords")
            .field("origin", &self.origin)
            .field("local_storage_count", &self.local_storage.len())
            .field("session_storage_count", &self.session_storage.len())
            .finish()
    }
}

/// Unsealed origin-scoped browser state payload. `Debug` prints only counts, never values.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStatePayload {
    #[serde(default)]
    pub cookies: Vec<BrowserCookieRecord>,
    #[serde(default)]
    pub storage: Vec<OriginStorageRecords>,
}

impl std::fmt::Debug for BrowserStatePayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserStatePayload")
            .field("cookie_count", &self.cookies.len())
            .field("storage_origin_count", &self.storage.len())
            .finish()
    }
}

/// AEAD-sealed browser state envelope safe for in-transit handoff.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealedBrowserStateEnvelope {
    pub schema_version: u32,
    pub key_id: String,
    pub origins: Vec<String>,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

impl std::fmt::Debug for SealedBrowserStateEnvelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedBrowserStateEnvelope")
            .field("schema_version", &self.schema_version)
            .field("key_id", &self.key_id)
            .field("origins", &self.origins)
            .field("ciphertext_b64_len", &self.ciphertext_b64.len())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum StateSealError {
    #[error("Session id and at least one valid consented origin are required.")]
    InvalidScope,
    #[error("Browser state envelope failed AEAD authentication or decryption.")]
    DecryptionFailed,
    #[error("Browser state cryptographic operation failed.")]
    Crypto,
}

struct SubkeyLen;
impl KeyType for SubkeyLen {
    fn len(&self) -> usize {
        32
    }
}

fn push_field(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), StateSealError> {
    let len = u32::try_from(bytes.len()).map_err(|_| StateSealError::Crypto)?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn canonical_origins(origins: &[String]) -> Result<Vec<String>, StateSealError> {
    let mut set = BTreeSet::new();
    for raw in origins {
        let Some(canonical) = normalize_secret_origin(raw) else {
            return Err(StateSealError::InvalidScope);
        };
        set.insert(canonical);
    }
    if set.is_empty() {
        return Err(StateSealError::InvalidScope);
    }
    Ok(set.into_iter().collect())
}

fn derive_aead_key(key: &StateSealKey, session_id: &str) -> Result<LessSafeKey, StateSealError> {
    let mut info = Vec::new();
    push_field(&mut info, session_id.as_bytes())?;
    push_field(&mut info, key.key_id.as_bytes())?;
    let mut subkey = Zeroizing::new([0u8; 32]);
    Salt::new(HKDF_SHA256, SUBKEY_SALT)
        .extract(key.bytes.as_ref())
        .expand(&[&info], SubkeyLen)
        .and_then(|okm| okm.fill(subkey.as_mut()))
        .map_err(|_| StateSealError::Crypto)?;
    UnboundKey::new(&AES_256_GCM, subkey.as_ref())
        .map(LessSafeKey::new)
        .map_err(|_| StateSealError::Crypto)
}

fn build_aad(session_id: &str, origins: &[String]) -> Result<Vec<u8>, StateSealError> {
    let mut aad = Vec::new();
    push_field(&mut aad, &STATE_SEAL_SCHEMA_VERSION.to_be_bytes())?;
    push_field(&mut aad, session_id.as_bytes())?;
    for origin in origins {
        push_field(&mut aad, origin.as_bytes())?;
    }
    Ok(aad)
}

/// Seals `payload` with AES-256-GCM bound to `(session_id, canonical_sorted(origins))`.
pub fn seal_browser_state(
    key: &StateSealKey,
    session_id: &str,
    origins: &[String],
    payload: &BrowserStatePayload,
) -> Result<SealedBrowserStateEnvelope, StateSealError> {
    if session_id.trim().is_empty() {
        return Err(StateSealError::InvalidScope);
    }
    let sorted_origins = canonical_origins(origins)?;
    let aead_key = derive_aead_key(key, session_id)?;
    let aad = build_aad(session_id, &sorted_origins)?;
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| StateSealError::Crypto)?;

    let mut buffer =
        Zeroizing::new(serde_json::to_vec(payload).map_err(|_| StateSealError::Crypto)?);
    let tag = aead_key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            buffer.as_mut(),
        )
        .map_err(|_| StateSealError::Crypto)?;
    buffer.extend_from_slice(tag.as_ref());

    Ok(SealedBrowserStateEnvelope {
        schema_version: STATE_SEAL_SCHEMA_VERSION,
        key_id: key.key_id.clone(),
        origins: sorted_origins,
        nonce_b64: base64::engine::general_purpose::STANDARD.encode(nonce),
        ciphertext_b64: base64::engine::general_purpose::STANDARD.encode(buffer.as_slice()),
    })
}

/// Opens and authenticates `envelope` against `(key, session_id, expected_origins)`.
pub fn open_browser_state(
    key: &StateSealKey,
    session_id: &str,
    expected_origins: &[String],
    envelope: &SealedBrowserStateEnvelope,
) -> Result<BrowserStatePayload, StateSealError> {
    if session_id.trim().is_empty() {
        return Err(StateSealError::InvalidScope);
    }
    if envelope.schema_version != STATE_SEAL_SCHEMA_VERSION || envelope.key_id != key.key_id {
        return Err(StateSealError::DecryptionFailed);
    }
    let sorted_expected = canonical_origins(expected_origins)?;
    if envelope.origins != sorted_expected {
        return Err(StateSealError::DecryptionFailed);
    }
    let nonce_bytes = base64::engine::general_purpose::STANDARD
        .decode(&envelope.nonce_b64)
        .map_err(|_| StateSealError::DecryptionFailed)?;
    let nonce: [u8; NONCE_LEN] = nonce_bytes
        .try_into()
        .map_err(|_| StateSealError::DecryptionFailed)?;
    let mut ciphertext = Zeroizing::new(
        base64::engine::general_purpose::STANDARD
            .decode(&envelope.ciphertext_b64)
            .map_err(|_| StateSealError::DecryptionFailed)?,
    );
    let aead_key = derive_aead_key(key, session_id)?;
    let aad = build_aad(session_id, &sorted_expected)?;
    let plaintext = aead_key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            ciphertext.as_mut(),
        )
        .map_err(|_| StateSealError::DecryptionFailed)?;
    serde_json::from_slice::<BrowserStatePayload>(plaintext)
        .map_err(|_| StateSealError::DecryptionFailed)
}
