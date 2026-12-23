//! Encrypted single-file MCP OAuth token store (`<data_dir>/secrets/mcp-oauth.sealed`).
//!
//! Envelope binary format (`v1`):
//! - `[0..13]`: magic `b"GOATMCPOAUTH\x01"` (13 bytes)
//! - `[13]`: format version `1u8` (1 byte)
//! - `[14..46]`: per-write random 32-byte HKDF salt
//! - `[46..58]`: per-write random 12-byte AES-256-GCM nonce
//! - `[58..]`: AES-256-GCM ciphertext + 16-byte authentication tag over JSON bundle
//!
//! Cryptographic & operational invariants:
//! - Derives a fresh 32-byte subkey per write via `ring::hkdf::HKDF_SHA256` from the
//!   store's sealing key (a sealed record of the secret vault), binding domain info `b"goat2-mcp-oauth-sealed-v1"`.
//! - Authenticates header metadata (`magic || version || salt`) via AEAD AAD so any header,
//!   version, or salt tampering fails decryption closed.
//! - Encrypts ALL server names, access tokens, refresh tokens, and client secrets (nothing
//!   written in the clear).
//! - Persists atomically via owner-only temp file (`0600` Unix / owner-only DACL Windows) +
//!   atomic rename (`store::write_exclusive` + `store::replace_file`).
//! - Zeroizes master key bytes, derived subkeys, and plaintext JSON buffers immediately on drop.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::mcp_oauth_store::{McpOAuthRecord, RecordBody};
use crate::store::{StoreError, replace_file, write_exclusive};

/// Filename of the encrypted MCP OAuth bundle inside `<data_dir>/secrets/`.
pub const MCP_OAUTH_SEALED_FILENAME: &str = "mcp-oauth.sealed";

const SEALED_MAGIC: &[u8; 13] = b"GOATMCPOAUTH\x01";
const SEALED_VERSION: u8 = 1;
const SALT_LEN: usize = 32;
const HEADER_LEN: usize = SEALED_MAGIC.len() + 1 + SALT_LEN + NONCE_LEN;
const HKDF_INFO: &[u8] = b"goat2-mcp-oauth-sealed-v1";

struct Aes256KeyLen;
impl KeyType for Aes256KeyLen {
    fn len(&self) -> usize {
        32
    }
}

#[derive(Default, Deserialize)]
struct SealedBundlePayload {
    version: u8,
    records: BTreeMap<String, McpOAuthRecord>,
}

/// [SealedBundlePayload] as it is written, borrowed.
#[derive(Serialize)]
struct SealedBundleBody<'a> {
    version: u8,
    records: BTreeMap<&'a str, RecordBody<'a>>,
}

/// JSON for a value about to be sealed in place, in a buffer with room for the tag: it never
/// grows, so no copy of the tokens is left behind in freed memory.
pub(crate) fn sealing_json<T: Serialize>(value: &T) -> Result<Vec<u8>, StoreError> {
    struct Count(usize);
    impl io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).map_err(|_| corrupt())?;
    let mut json = Zeroizing::new(Vec::with_capacity(count.0 + AES_256_GCM.tag_len()));
    serde_json::to_writer(&mut *json, value).map_err(|_| corrupt())?;
    Ok(std::mem::take(&mut *json))
}

fn corrupt() -> StoreError {
    StoreError::Read(io::Error::other("unreadable sealed MCP OAuth bundle"))
}

fn derive_subkey(master_key: &[u8], salt: &[u8; SALT_LEN]) -> Result<LessSafeKey, StoreError> {
    if master_key.len() != 32 {
        return Err(corrupt());
    }
    let prk = Salt::new(HKDF_SHA256, salt).extract(master_key);
    let okm = prk
        .expand(&[HKDF_INFO], Aes256KeyLen)
        .map_err(|_| corrupt())?;
    let mut subkey = Zeroizing::new([0u8; 32]);
    okm.fill(subkey.as_mut()).map_err(|_| corrupt())?;
    let unbound = UnboundKey::new(&AES_256_GCM, subkey.as_ref()).map_err(|_| corrupt())?;
    Ok(LessSafeKey::new(unbound))
}

fn header_aad(salt: &[u8; SALT_LEN]) -> [u8; 13 + 1 + SALT_LEN] {
    let mut aad = [0u8; 13 + 1 + SALT_LEN];
    aad[..13].copy_from_slice(SEALED_MAGIC);
    aad[13] = SEALED_VERSION;
    aad[14..].copy_from_slice(salt);
    aad
}

/// Seal a map of MCP OAuth records into an authenticated `mcp-oauth.sealed` envelope.
pub fn seal_oauth_bundle(
    master_key: &[u8],
    records: &BTreeMap<String, McpOAuthRecord>,
) -> Result<Vec<u8>, StoreError> {
    let records = records.iter().map(|(name, record)| (name.as_str(), record));
    seal_records(master_key, records)
}

fn seal_records<'a>(
    master_key: &[u8],
    records: impl Iterator<Item = (&'a str, &'a McpOAuthRecord)>,
) -> Result<Vec<u8>, StoreError> {
    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(&mut salt).map_err(|_| corrupt())?;
    rng.fill(&mut nonce).map_err(|_| corrupt())?;

    let key = derive_subkey(master_key, &salt)?;
    let payload = SealedBundleBody {
        version: SEALED_VERSION,
        records: records
            .map(|(name, record)| (name, RecordBody::from(record)))
            .collect(),
    };
    let mut plain = Zeroizing::new(sealing_json(&payload)?);
    let aad = header_aad(&salt);
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(&aad[..]),
        &mut *plain,
    )
    .map_err(|_| corrupt())?;

    let mut out = Vec::with_capacity(HEADER_LEN + plain.len());
    out.extend_from_slice(SEALED_MAGIC);
    out.push(SEALED_VERSION);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&plain);
    Ok(out)
}

/// Open and authenticate an `mcp-oauth.sealed` envelope, failing closed on any tamper or corruption.
pub fn open_oauth_bundle(
    master_key: &[u8],
    sealed: &[u8],
) -> Result<BTreeMap<String, McpOAuthRecord>, StoreError> {
    if sealed.len() < HEADER_LEN + 16 {
        return Err(corrupt());
    }
    if &sealed[..13] != SEALED_MAGIC || sealed[13] != SEALED_VERSION {
        return Err(corrupt());
    }
    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&sealed[14..14 + SALT_LEN]);
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&sealed[14 + SALT_LEN..HEADER_LEN]);

    let key = derive_subkey(master_key, &salt)?;
    let aad = header_aad(&salt);
    let mut buf = Zeroizing::new(sealed[HEADER_LEN..].to_vec());
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(&aad[..]),
            &mut buf,
        )
        .map_err(|_| corrupt())?;
    let decoded: SealedBundlePayload = serde_json::from_slice(plain).map_err(|_| corrupt())?;
    if decoded.version != SEALED_VERSION {
        return Err(corrupt());
    }
    for (name, rec) in &decoded.records {
        if rec.storage_key() != *name {
            return Err(corrupt());
        }
    }
    Ok(decoded.records)
}

/// File-backed encrypted `mcp-oauth.sealed` store in `<secrets_dir>/mcp-oauth.sealed`.
#[derive(Debug, Clone)]
pub struct SealedMcpOAuthStore {
    path: PathBuf,
}

impl SealedMcpOAuthStore {
    /// Target `<secrets_dir>/mcp-oauth.sealed`.
    pub fn in_secrets_dir(secrets_dir: &Path) -> Self {
        Self {
            path: secrets_dir.join(MCP_OAUTH_SEALED_FILENAME),
        }
    }

    /// Path to `mcp-oauth.sealed`.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load all records from `mcp-oauth.sealed` (empty map when the file does not yet exist).
    pub fn load_all(
        &self,
        master_key: &[u8],
    ) -> Result<BTreeMap<String, McpOAuthRecord>, StoreError> {
        match fs::read(&self.path) {
            Ok(bytes) => open_oauth_bundle(master_key, &bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(StoreError::Read(e)),
        }
    }

    /// Atomically persist all records into `<secrets_dir>/mcp-oauth.sealed` with owner-only permissions.
    pub fn save_all(
        &self,
        master_key: &[u8],
        records: &BTreeMap<String, McpOAuthRecord>,
    ) -> Result<(), StoreError> {
        self.write(&seal_oauth_bundle(master_key, records)?)
    }

    fn write(&self, sealed: &[u8]) -> Result<(), StoreError> {
        let mut temp_name = self.path.as_os_str().to_owned();
        temp_name.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
        let temp_path = PathBuf::from(temp_name);

        let result = write_exclusive(&temp_path, sealed, true)
            .and_then(|()| replace_file(&temp_path, &self.path));
        result.map_err(|e| {
            let _ = fs::remove_file(&temp_path);
            StoreError::Persist(e)
        })
    }

    /// Upsert one record atomically inside `mcp-oauth.sealed`.
    pub fn upsert(&self, master_key: &[u8], record: &McpOAuthRecord) -> Result<(), StoreError> {
        let map = self.load_all(master_key)?;
        let key = record.storage_key();
        let others = map
            .iter()
            .filter(|(name, _)| **name != key)
            .map(|(name, other)| (name.as_str(), other));
        let all = others.chain(std::iter::once((key.as_str(), record)));
        self.write(&seal_records(master_key, all)?)
    }

    /// Remove one storage key's record from `mcp-oauth.sealed` (no-op if absent).
    pub fn remove(&self, master_key: &[u8], storage_key: &str) -> Result<bool, StoreError> {
        let mut map = self.load_all(master_key)?;
        let existed = map.remove(storage_key).is_some();
        if existed {
            self.save_all(master_key, &map)?;
        }
        Ok(existed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_oauth_store::TokenEndpointAuth;
    use goat2_contracts::McpOAuthClientKind;

    fn sample_record(server: &str) -> McpOAuthRecord {
        McpOAuthRecord {
            server: server.into(),
            account_id: None,
            account_label: None,
            server_url: "https://mcp.example.com/mcp".into(),
            resource: "https://mcp.example.com/mcp".into(),
            issuer: "https://auth.example.com".into(),
            authorization_endpoint: "https://auth.example.com/authorize".into(),
            token_endpoint: "https://auth.example.com/token".into(),
            revocation_endpoint: None,
            client_id: "client-1".into(),
            client_secret: Some("SEALED-CANARY-CLIENT-SECRET".into()),
            token_endpoint_auth: TokenEndpointAuth::ClientSecretPost,
            client_kind: McpOAuthClientKind::Dynamic,
            redirect_uri: "http://127.0.0.1:4000/api/mcp/oauth/callback".into(),
            scopes: vec!["read".into()],
            access_token: "SEALED-CANARY-ACCESS-TOKEN".into(),
            refresh_token: Some("SEALED-CANARY-REFRESH-TOKEN".into()),
            expires_at_ms: Some(123456),
            updated_at_ms: 123450,
            needs_sign_in: false,
            spent_refresh: false,
            last_error: None,
            allow_private_endpoints: false,
            allow_loopback_endpoints: false,
        }
    }

    #[test]
    fn sealed_store_encrypts_tokens_and_server_names_and_rejects_tamper() {
        let dir = tempfile::tempdir().unwrap();
        let store = SealedMcpOAuthStore::in_secrets_dir(dir.path());
        let key = [0x42u8; 32];
        let wrong_key = [0x99u8; 32];

        let rec = sample_record("linear-prod");
        store.upsert(&key, &rec).unwrap();
        assert!(store.path().exists());

        // Raw file on disk carries magic header and zero plaintext secrets or server names.
        let raw = fs::read(store.path()).unwrap();
        assert!(raw.starts_with(SEALED_MAGIC));
        let text = String::from_utf8_lossy(&raw);
        for canary in [
            "SEALED-CANARY-ACCESS",
            "SEALED-CANARY-REFRESH",
            "SEALED-CANARY-CLIENT",
            "linear-prod",
        ] {
            assert!(
                !text.contains(canary),
                "{canary} leaked in mcp-oauth.sealed"
            );
        }

        // Round-trip succeeds with right key, fails closed with wrong key.
        let loaded = store.load_all(&key).unwrap();
        assert_eq!(loaded.get("linear-prod"), Some(&rec));
        assert!(store.load_all(&wrong_key).is_err());

        // Flipping a salt byte, nonce byte, version byte, or ciphertext byte fails AEAD open.
        for flip_at in [13, 20, 50, raw.len() - 1] {
            let mut tampered = raw.clone();
            tampered[flip_at] ^= 0x01;
            assert!(
                open_oauth_bundle(&key, &tampered).is_err(),
                "tampering byte {flip_at} must fail closed"
            );
        }

        // Removal updates bundle cleanly.
        assert!(store.remove(&key, "linear-prod").unwrap());
        assert!(store.load_all(&key).unwrap().is_empty());
    }
}
