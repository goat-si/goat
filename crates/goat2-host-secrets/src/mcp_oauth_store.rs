//! Encrypted OAuth token records for external HTTP MCP servers (W4-5 centralized MCP OAuth
//! gateway).
//!
//! One record per server lives in the host secret directory (`<dataDir>/secrets`, owner-only
//! files) under an opaque name (`mcp-oauth-record-<sha256(server)>`). Each record is sealed with
//! AES-256-GCM; the additional data binds it to its server name, so a record copied onto another
//! server's name fails to open. The 32-byte sealing key is a separate owner-only file in the same
//! store (`mcp-oauth-seal-key`). Sealing keeps tokens out of plain-text backups, greps and
//! accidental file reads; it does not defend against someone who can read the key file as the
//! same user.
//!
//! Secret invariants: access tokens, refresh tokens and client secrets never appear in `Debug`
//! output, in [McpOAuthRecord::connection] (the only shape that leaves the host) or in error
//! strings ([StoreError] messages are fixed).
//!
//! A sealed index (`mcp-oauth-index`, its own additional data) names the servers that have a record, so the records of
//! a server removed from the settings can still be found, opened and revoked (#5560): a record's file name is a hash and
//! its seal needs the server's name.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use goat2_contracts::{McpOAuthClientKind, McpOAuthConnection, McpOAuthErrorCode, McpOAuthState};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::mcp_oauth_sealed::SealedMcpOAuthStore;
use crate::store::{FileSecretStore, SecretStore, StoreError};

/// Store name of the sealing key.
pub const MCP_OAUTH_KEY_NAME: &str = "mcp-oauth-seal-key";
/// Prefix of every sealed record name.
pub const MCP_OAUTH_RECORD_PREFIX: &str = "mcp-oauth-record-";
/// Prefix of every sealed pending-revocation entry (#5822). Kept disjoint from
/// [`MCP_OAUTH_RECORD_PREFIX`] so no authentication path can ever load a pending revocation as a
/// live OAuth connection.
pub const MCP_OAUTH_REVOKE_PREFIX: &str = "mcp-oauth-revoke-";
/// Every name this module owns starts with this; other secret writers must leave it alone.
pub const MCP_OAUTH_RESERVED_PREFIX: &str = "mcp-oauth-";
/// Store name of the sealed index of the servers that have a record.
pub const MCP_OAUTH_INDEX_NAME: &str = "mcp-oauth-index";
const SEAL_VERSION: u8 = 1;
const AAD_DOMAIN: &[u8] = b"goat2-mcp-oauth-record-v1\0";
const REVOKE_AAD_DOMAIN: &[u8] = b"goat2-mcp-oauth-revoke-v1\0";
const INDEX_AAD: &[u8] = b"goat2-mcp-oauth-index-v1\0";

/// How GOAT authenticates its client at the token endpoint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenEndpointAuth {
    /// Public client (PKCE only).
    #[default]
    None,
    ClientSecretPost,
    ClientSecretBasic,
}

/// Everything GOAT keeps for one server's OAuth session.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthRecord {
    pub server: String,
    /// Optional multi-account identifier (`None` = default account for backward compatibility).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Optional human-readable account label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    /// The configured MCP server URL at sign-in. A record whose URL differs from the server's
    /// current URL is never used, so editing the URL can never send tokens somewhere new.
    pub server_url: String,
    /// The RFC 8707 resource indicator the tokens were issued for (the server's advertised
    /// protected resource).
    pub resource: String,
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default)]
    pub revocation_endpoint: Option<String>,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub token_endpoint_auth: TokenEndpointAuth,
    pub client_kind: McpOAuthClientKind,
    pub redirect_uri: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    pub updated_at_ms: i64,
    /// Set when the server refused the tokens and refresh failed.
    #[serde(default)]
    pub needs_sign_in: bool,
    /// Preserved marker indicating a refresh token was already spent/rotated or rejected.
    #[serde(default)]
    pub spent_refresh: bool,
    #[serde(default)]
    pub last_error: Option<McpOAuthErrorCode>,
    /// The address classes the server's OAuth endpoints and the server itself may use, fixed at
    /// sign-in from the server's own class (never widened later by a changed DNS answer).
    #[serde(default)]
    pub allow_private_endpoints: bool,
    #[serde(default)]
    pub allow_loopback_endpoints: bool,
}

impl std::fmt::Debug for McpOAuthRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpOAuthRecord")
            .field("server", &self.server)
            .field("server_url", &self.server_url)
            .field("resource", &self.resource)
            .field("issuer", &self.issuer)
            .field("client_kind", &self.client_kind)
            .field("scopes", &self.scopes)
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_at_ms", &self.expires_at_ms)
            .field("needs_sign_in", &self.needs_sign_in)
            .finish()
    }
}

impl McpOAuthRecord {
    /// Canonical storage key separating server identity from optional multi-account ID.
    /// Default account uses `server` verbatim for 100% backward compatibility.
    pub fn storage_key(&self) -> String {
        goat2_contracts::oauth_storage_key(&self.server, self.account_id.as_deref())
    }

    /// The metadata-only view sent to the UI and agents.
    pub fn connection(&self) -> McpOAuthConnection {
        McpOAuthConnection {
            server: self.server.clone(),
            account_id: self.account_id.clone(),
            account_label: self.account_label.clone(),
            state: if self.needs_sign_in {
                McpOAuthState::NeedsSignIn
            } else {
                McpOAuthState::Connected
            },
            issuer: Some(self.issuer.clone()),
            scopes: self.scopes.clone(),
            client: Some(self.client_kind),
            expires_at_ms: self.expires_at_ms,
            updated_at_ms: Some(self.updated_at_ms),
            error: self.last_error,
        }
    }

    /// Every secret value in this record, for output redaction.
    pub fn secret_values(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.access_token.as_str())
            .chain(self.refresh_token.as_deref())
            .chain(self.client_secret.as_deref())
            .filter(|v| !v.is_empty())
    }
}

/// Sealed, non-authenticating pending RFC 7009 revocation record (#5822).
///
/// Persisted under [`MCP_OAUTH_REVOKE_PREFIX`] *before* deleting the live [`McpOAuthRecord`] so
/// upstream revocation survives network outages and host restarts without ever being usable as a
/// live connection.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingMcpRevocation {
    pub id: String,
    pub server: String,
    pub revocation_endpoint: String,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub token_endpoint_auth: TokenEndpointAuth,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub allow_private_endpoints: bool,
    #[serde(default)]
    pub allow_loopback_endpoints: bool,
    pub created_at_ms: i64,
    #[serde(default)]
    pub record_updated_at_ms: i64,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub next_retry_at_ms: i64,
}

impl std::fmt::Debug for PendingMcpRevocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingMcpRevocation")
            .field("id", &self.id)
            .field("server", &self.server)
            .field("has_access_token", &self.access_token.is_some())
            .field("has_refresh_token", &self.refresh_token.is_some())
            .field("has_client_secret", &self.client_secret.is_some())
            .field("attempts", &self.attempts)
            .field("next_retry_at_ms", &self.next_retry_at_ms)
            .finish()
    }
}

impl PendingMcpRevocation {
    /// Builds a pending revocation from a live record when the authorization server advertised an
    /// RFC 7009 revocation endpoint.
    pub fn from_record(record: &McpOAuthRecord, id: String, now_ms: i64) -> Option<Self> {
        let revocation_endpoint = record.revocation_endpoint.clone()?;
        let access_token = (!record.access_token.is_empty()).then(|| record.access_token.clone());
        let refresh_token = record
            .refresh_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if access_token.is_none() && refresh_token.is_none() {
            return None;
        }
        Some(Self {
            id,
            server: record.server.clone(),
            revocation_endpoint,
            client_id: record.client_id.clone(),
            client_secret: record.client_secret.clone(),
            token_endpoint_auth: record.token_endpoint_auth,
            access_token,
            refresh_token,
            allow_private_endpoints: record.allow_private_endpoints,
            allow_loopback_endpoints: record.allow_loopback_endpoints,
            created_at_ms: now_ms,
            record_updated_at_ms: record.updated_at_ms,
            attempts: 0,
            next_retry_at_ms: now_ms,
        })
    }

    pub fn has_remaining_tokens(&self) -> bool {
        self.refresh_token.is_some() || self.access_token.is_some()
    }

    /// True when `live` is the exact pre-crash record queued in this pending revocation
    /// (matching server, `updated_at_ms`, and `access_token`), closing the crash window between
    /// persisting the pending entry and removing the live record without ever touching a newer
    /// sign-in for the same server (even if the provider reuses a refresh token).
    pub fn matches_live_record(&self, live: &McpOAuthRecord) -> bool {
        live.server == self.server
            && live.updated_at_ms == self.record_updated_at_ms
            && self
                .access_token
                .as_deref()
                .is_some_and(|t| !t.is_empty() && t == live.access_token)
    }
}

/// Sealed per-server (and per-account) OAuth records in the host secret store.
pub struct McpOAuthTokenStore {
    secrets: Arc<dyn SecretStore>,
    key: OnceLock<LessSafeKey>,
    /// Optional 32-byte master key injected from OS keychain bridge (`GOAT2_KEYCHAIN_MASTER_KEY_HEX`
    /// or desktop keychain provider). Falls back to owner-only `0600` file key when absent.
    keychain_master_key: Option<Zeroizing<[u8; 32]>>,
    /// Fail-closed lock flag set if an existing `mcp-oauth.sealed` fails decryption/AAD verification.
    locked: std::sync::atomic::AtomicBool,
    rng: SystemRandom,
    /// Held across each record write or removal together with its index update, and across the sweep of unindexed
    /// records, so the sweep never sees a record whose index entry is still to come.
    index_lock: Mutex<()>,
}

impl std::fmt::Debug for McpOAuthTokenStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpOAuthTokenStore")
            .field("directory", &self.secrets.directory())
            .finish()
    }
}

fn corrupt() -> StoreError {
    StoreError::Read(std::io::Error::other("unreadable MCP OAuth record"))
}

/// Opaque store name for a server's record.
pub fn record_name(server: &str) -> String {
    let digest = Sha256::digest(server.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!("{MCP_OAUTH_RECORD_PREFIX}{hex}")
}

fn aad_for(server: &str) -> Vec<u8> {
    let mut aad = AAD_DOMAIN.to_vec();
    aad.extend_from_slice(server.as_bytes());
    aad
}

fn revoke_name(id: &str) -> String {
    format!("{MCP_OAUTH_REVOKE_PREFIX}{id}")
}

fn revoke_aad_for(id: &str) -> Vec<u8> {
    let mut aad = REVOKE_AAD_DOMAIN.to_vec();
    aad.extend_from_slice(id.as_bytes());
    aad
}

/// A record's store name exactly: the prefix and 64 lowercase hex digits.
fn is_record_name(name: &str) -> bool {
    name.strip_prefix(MCP_OAUTH_RECORD_PREFIX)
        .is_some_and(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

#[derive(Default, Serialize, Deserialize)]
struct IndexBody {
    servers: BTreeSet<String>,
}

impl McpOAuthTokenStore {
    /// Opens `<data_dir>/secrets` and checks for an injected OS keychain master key env var
    /// (`GOAT2_KEYCHAIN_MASTER_KEY_HEX`, read once and scrubbed immediately). If the env var is
    /// present but malformed (or `GOAT2_REQUIRE_OS_KEYCHAIN=1` is set without a key), the store
    /// opens fail-closed locked rather than silently falling back to a file key.
    pub fn open(data_dir: &std::path::Path) -> Result<Self, StoreError> {
        let store = FileSecretStore::open(data_dir.join("secrets"))?;
        let require_keychain = std::env::var("GOAT2_REQUIRE_OS_KEYCHAIN")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"));
        match take_keychain_master_key_from_env() {
            Ok(Some(key)) => Ok(Self::with_secret_store_and_keychain(
                Arc::new(store),
                Some(key),
            )),
            Ok(None) if require_keychain => {
                let s = Self::with_secret_store_and_keychain(Arc::new(store), None);
                s.locked.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(s)
            }
            Ok(None) => Ok(Self::with_secret_store_and_keychain(Arc::new(store), None)),
            Err(()) => {
                let s = Self::with_secret_store_and_keychain(Arc::new(store), None);
                s.locked.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(s)
            }
        }
    }

    pub fn with_secret_store(secrets: Arc<dyn SecretStore>) -> Self {
        Self::with_secret_store_and_keychain(secrets, None)
    }

    /// Creates a store backed by `secrets` and an optional explicit 32-byte OS keychain master key.
    pub fn with_secret_store_and_keychain(
        secrets: Arc<dyn SecretStore>,
        keychain_master_key: Option<[u8; 32]>,
    ) -> Self {
        Self {
            secrets,
            key: OnceLock::new(),
            keychain_master_key: keychain_master_key.map(Zeroizing::new),
            locked: std::sync::atomic::AtomicBool::new(false),
            rng: SystemRandom::new(),
            index_lock: Mutex::new(()),
        }
    }

    /// Returns `true` when the store detected an undecryptable/tampered `mcp-oauth.sealed` bundle
    /// and transitioned to fail-closed locked mode.
    pub fn is_locked(&self) -> bool {
        self.locked.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Authoritative fail-closed lock gate: verifies that an existing `mcp-oauth.sealed` bundle
    /// decrypts cleanly with the active master key BEFORE allowing any write/delete/index mutation.
    /// Never overwrites or truncates a locked bundle.
    pub fn ensure_unlocked(&self) -> Result<(), StoreError> {
        if self.is_locked() {
            return Err(StoreError::Locked(
                "MCP OAuth token store is locked; refusing mutation to preserve sealed bundle."
                    .to_owned(),
            ));
        }
        if let Some(bundle) = self.sealed_store()
            && bundle.path().exists()
        {
            let master_key = self.master_key_bytes()?;
            if bundle.load_all(&master_key).is_err() {
                self.locked.store(true, std::sync::atomic::Ordering::SeqCst);
                return Err(StoreError::Locked(
                    "Existing mcp-oauth.sealed failed decryption/AAD verification; store locked fail-closed."
                        .to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn master_key_bytes(&self) -> Result<Zeroizing<Vec<u8>>, StoreError> {
        if self.is_locked() {
            return Err(StoreError::Locked(
                "MCP OAuth token store is locked; refusing key access.".to_owned(),
            ));
        }
        if let Some(key) = &self.keychain_master_key {
            return Ok(Zeroizing::new(key.as_ref().to_vec()));
        }
        let bytes = Zeroizing::new(self.secrets.get_or_create_random(MCP_OAUTH_KEY_NAME, 32)?);
        if bytes.len() != 32 {
            return Err(corrupt());
        }
        Ok(bytes)
    }

    /// Seals a connector vault secret (e.g. BYO OAuth client secret or API key) under the active
    /// OS keychain / master key with AES-256-GCM and domain-separated AAD. Fails closed if locked.
    pub fn save_sealed_connector_secret(
        &self,
        slot_key: &str,
        plaintext: &[u8],
    ) -> Result<(), StoreError> {
        self.ensure_unlocked()?;
        let mut aad = b"goat2-connector-vault-v1:".to_vec();
        aad.extend_from_slice(slot_key.as_bytes());
        let sealed = self.seal_with(aad, plaintext.to_vec())?;
        self.secrets.set(&format!("sealed-{slot_key}"), &sealed)
    }

    /// Opens a sealed connector vault secret (`sealed-<slot_key>`).
    pub fn load_sealed_connector_secret(
        &self,
        slot_key: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        self.ensure_unlocked()?;
        let Some(sealed) = self.secrets.get(&format!("sealed-{slot_key}"))? else {
            return Ok(None);
        };
        let mut aad = b"goat2-connector-vault-v1:".to_vec();
        aad.extend_from_slice(slot_key.as_bytes());
        self.open_with(aad, &sealed).map(Some)
    }

    fn key(&self) -> Result<&LessSafeKey, StoreError> {
        if let Some(key) = self.key.get() {
            return Ok(key);
        }
        let bytes = self.master_key_bytes()?;
        let unbound = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| corrupt())?;
        Ok(self.key.get_or_init(|| LessSafeKey::new(unbound)))
    }

    fn sealed_store(&self) -> Option<SealedMcpOAuthStore> {
        self.secrets
            .directory()
            .map(SealedMcpOAuthStore::in_secrets_dir)
    }

    /// Seals `body` under the additional data `aad`.
    fn seal_with(&self, aad: Vec<u8>, body: Vec<u8>) -> Result<Vec<u8>, StoreError> {
        let mut body = Zeroizing::new(body);
        let key = self.key()?;
        let mut nonce = [0u8; NONCE_LEN];
        self.rng.fill(&mut nonce).map_err(|_| corrupt())?;
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut *body,
        )
        .map_err(|_| corrupt())?;
        let mut out = Vec::with_capacity(1 + NONCE_LEN + body.len());
        out.push(SEAL_VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&body);
        Ok(out)
    }

    /// Opens what [Self::seal_with] sealed under `aad`.
    fn open_with(&self, aad: Vec<u8>, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, StoreError> {
        let key = self.key()?;
        if sealed.len() < 1 + NONCE_LEN || sealed[0] != SEAL_VERSION {
            return Err(corrupt());
        }
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&sealed[1..1 + NONCE_LEN]);
        let mut body = Zeroizing::new(sealed[1 + NONCE_LEN..].to_vec());
        let plain = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut body,
            )
            .map_err(|_| corrupt())?;
        Ok(Zeroizing::new(plain.to_vec()))
    }

    /// Seals `record` under its canonical storage key (`server` or `server#account-<id>`).
    fn seal(&self, record: &McpOAuthRecord) -> Result<Vec<u8>, StoreError> {
        let body = serde_json::to_vec(record).map_err(|_| corrupt())?;
        self.seal_with(aad_for(&record.storage_key()), body)
    }

    fn unseal(&self, storage_key: &str, sealed: &[u8]) -> Result<McpOAuthRecord, StoreError> {
        let plain = self.open_with(aad_for(storage_key), sealed)?;
        let record: McpOAuthRecord = serde_json::from_slice(&plain).map_err(|_| corrupt())?;
        if record.storage_key() != storage_key {
            return Err(corrupt());
        }
        Ok(record)
    }

    fn lock_index(&self) -> MutexGuard<'_, ()> {
        self.index_lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The index; empty when there is none yet (records saved before it existed are not in it).
    fn read_index(&self) -> Result<BTreeSet<String>, StoreError> {
        match self.secrets.get(MCP_OAUTH_INDEX_NAME)? {
            None => Ok(BTreeSet::new()),
            Some(sealed) => {
                let plain = self.open_with(INDEX_AAD.to_vec(), &sealed)?;
                let body: IndexBody = serde_json::from_slice(&plain).map_err(|_| corrupt())?;
                Ok(body.servers)
            }
        }
    }

    fn write_index(&self, servers: BTreeSet<String>) -> Result<(), StoreError> {
        let body = serde_json::to_vec(&IndexBody { servers }).map_err(|_| corrupt())?;
        let sealed = self.seal_with(INDEX_AAD.to_vec(), body)?;
        self.secrets.set(MCP_OAUTH_INDEX_NAME, &sealed)
    }

    /// The server's record, or None when it has never signed in (or signed out).
    ///
    /// Serialized under `index_lock` with `save`/`remove` so a crash-recovery purge can never
    /// race with and delete a newer sign-in. Fails closed if the pending-revocation list cannot
    /// be read (#5822).
    pub fn load(&self, server: &str) -> Result<Option<McpOAuthRecord>, StoreError> {
        let _index = self.lock_index();
        let Some(sealed) = self.secrets.get(&record_name(server))? else {
            return Ok(None);
        };
        let record = self.unseal(server, &sealed)?;
        let pending = self.list_pending_revocations()?;
        if pending.iter().any(|p| p.matches_live_record(&record)) {
            self.ensure_unlocked()?;
            let _ = self.secrets.remove_present(&record_name(server));
            if let Ok(mut servers) = self.read_index()
                && servers.remove(server)
            {
                let _ = self.write_index(servers);
            }
            return Ok(None);
        }
        Ok(Some(record))
    }

    /// Loads a specific account record (`None` = default account for backward compatibility).
    pub fn load_account(
        &self,
        server: &str,
        account_id: Option<&str>,
    ) -> Result<Option<McpOAuthRecord>, StoreError> {
        let key = goat2_contracts::oauth_storage_key(server, account_id);
        self.load(&key)
    }

    /// Replaces the record under its canonical storage key (`server` or `server#account-<id>`).
    /// Fails closed with `StoreError::Locked` BEFORE touching any file if `mcp-oauth.sealed`
    /// cannot be decrypted with the active master key.
    pub fn save(&self, record: &McpOAuthRecord) -> Result<(), StoreError> {
        let _index = self.lock_index();
        self.ensure_unlocked()?;
        let storage_key = record.storage_key();
        let sealed = self.seal(record)?;
        match self.read_index() {
            Ok(mut servers) => {
                if servers.insert(storage_key.clone()) {
                    self.write_index(servers)?;
                }
            }
            Err(error) => {
                tracing::warn!(
                    kind = error.kind(),
                    "MCP OAuth index unreadable; record saved without it"
                );
            }
        }
        self.secrets.set(&record_name(&storage_key), &sealed)?;
        if let Some(bundle) = self.sealed_store() {
            let master_key = self.master_key_bytes()?;
            bundle.upsert(&master_key, record)?;
        }
        Ok(())
    }

    /// Deletes one storage key's record and its index entry; fails closed if store is locked.
    pub fn remove(&self, storage_key: &str) -> Result<bool, StoreError> {
        let _index = self.lock_index();
        self.ensure_unlocked()?;
        let removed = self.secrets.remove_present(&record_name(storage_key))?;
        if let Some(bundle) = self.sealed_store()
            && bundle.path().exists()
        {
            let master_key = self.master_key_bytes()?;
            let _ = bundle.remove(&master_key, storage_key)?;
        }
        if let Ok(mut servers) = self.read_index()
            && servers.remove(storage_key)
            && let Err(error) = self.write_index(servers)
        {
            tracing::warn!(
                kind = error.kind(),
                "MCP OAuth index not updated after a removal"
            );
        }
        Ok(removed)
    }

    /// Deletes one account record (`None` = default account).
    pub fn remove_account(
        &self,
        server: &str,
        account_id: Option<&str>,
    ) -> Result<bool, StoreError> {
        let key = goat2_contracts::oauth_storage_key(server, account_id);
        self.remove(&key)
    }

    /// The servers the index names; an error while it cannot be read.
    pub fn indexed_servers(&self) -> Result<Vec<String>, StoreError> {
        let _index = self.lock_index();
        Ok(self.read_index()?.into_iter().collect())
    }

    /// Names `server` in the index when it has a record the index lacks (saved before the index existed).
    pub fn ensure_indexed(&self, server: &str) -> Result<(), StoreError> {
        let _index = self.lock_index();
        self.ensure_unlocked()?;
        if self.secrets.get(&record_name(server))?.is_none() {
            return Ok(());
        }
        let mut servers = self.read_index()?;
        if servers.insert(server.to_owned()) {
            self.write_index(servers)?;
        }
        Ok(())
    }

    /// Drops `server` from the index when it has no record (a crash between the two writes of a save, or a removal
    /// whose index update failed).
    pub fn unindex_if_absent(&self, server: &str) -> Result<(), StoreError> {
        let _index = self.lock_index();
        self.ensure_unlocked()?;
        if self.secrets.get(&record_name(server))?.is_some() {
            return Ok(());
        }
        let mut servers = self.read_index()?;
        if servers.remove(server) {
            self.write_index(servers)?;
        }
        Ok(())
    }

    /// Deletes the records that neither the index nor `keep` (every configured server) names: records saved before
    /// the index existed, of servers removed since. A record's name is a hash and its seal needs the server's name, so
    /// such a record can be neither opened nor revoked; deleting it is what is left. Refuses (deleting nothing) while
    /// the index cannot be read or store is locked, and touches only names of exactly a record's shape. Returns how many it deleted.
    pub fn remove_unindexed_records(&self, keep: &BTreeSet<String>) -> Result<usize, StoreError> {
        let _index = self.lock_index();
        self.ensure_unlocked()?;
        let indexed = self.read_index()?;
        let known: HashSet<String> = indexed.iter().chain(keep).map(|s| record_name(s)).collect();
        let mut removed = 0;
        for name in self.secrets.names()? {
            if is_record_name(&name)
                && !known.contains(&name)
                && self.secrets.remove_present(&name)?
            {
                removed += 1;
            }
        }
        if let Some(bundle) = self.sealed_store()
            && bundle.path().exists()
        {
            let master_key = self.master_key_bytes()?;
            let mut map = bundle.load_all(&master_key)?;
            let before = map.len();
            map.retain(|server, _| indexed.contains(server) || keep.contains(server));
            if map.len() != before {
                bundle.save_all(&master_key, &map)?;
            }
        }
        Ok(removed)
    }

    /// Seals and persists a pending RFC 7009 revocation record (#5822).
    pub fn save_pending_revocation(
        &self,
        pending: &PendingMcpRevocation,
    ) -> Result<(), StoreError> {
        self.ensure_unlocked()?;
        let body = serde_json::to_vec(pending).map_err(|_| corrupt())?;
        let sealed = self.seal_with(revoke_aad_for(&pending.id), body)?;
        self.secrets.set(&revoke_name(&pending.id), &sealed)
    }

    /// Removes a completed or expired pending revocation record.
    pub fn remove_pending_revocation(&self, id: &str) -> Result<bool, StoreError> {
        self.ensure_unlocked()?;
        self.secrets.remove_present(&revoke_name(id))
    }

    /// Lists all sealed pending revocation records, ordered oldest first.
    pub fn list_pending_revocations(&self) -> Result<Vec<PendingMcpRevocation>, StoreError> {
        let mut out = Vec::new();
        for name in self.secrets.names()? {
            let Some(id) = name.strip_prefix(MCP_OAUTH_REVOKE_PREFIX) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            let sealed = match self.secrets.get(&name) {
                Ok(Some(sealed)) => sealed,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(
                        kind = error.kind(),
                        "unreadable pending MCP OAuth revocation entry skipped"
                    );
                    continue;
                }
            };
            match self
                .open_with(revoke_aad_for(id), &sealed)
                .and_then(|plain| {
                    serde_json::from_slice::<PendingMcpRevocation>(&plain).map_err(|_| corrupt())
                }) {
                Ok(entry) if entry.id == id => out.push(entry),
                Ok(_) | Err(_) => {
                    tracing::warn!("unreadable pending MCP OAuth revocation entry skipped");
                }
            }
        }
        out.sort_by_key(|e| (e.next_retry_at_ms, e.created_at_ms));
        Ok(out)
    }
}

/// Reads an optional 64-hex-char (32-byte) OS keychain master key from
/// `GOAT2_KEYCHAIN_MASTER_KEY_HEX` once at host startup and scrubs the variable immediately.
/// Returns `Ok(None)` when unset, `Ok(Some(key))` when valid, or `Err(())` when present but
/// malformed so callers can lock fail-closed instead of silently falling back to a file key.
fn take_keychain_master_key_from_env() -> Result<Option<[u8; 32]>, ()> {
    let Ok(raw) = std::env::var("GOAT2_KEYCHAIN_MASTER_KEY_HEX") else {
        return Ok(None);
    };
    // SAFETY: called during host bootstrap before spawning child processes; env_scrub also strips it.
    unsafe {
        std::env::remove_var("GOAT2_KEYCHAIN_MASTER_KEY_HEX");
    }
    let hex = raw.trim();
    if hex.len() != 64 {
        return Err(());
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| ())?;
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(server: &str) -> McpOAuthRecord {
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
            client_secret: Some("CANARY-client-secret-77".into()),
            token_endpoint_auth: TokenEndpointAuth::ClientSecretPost,
            client_kind: McpOAuthClientKind::Dynamic,
            redirect_uri: "http://127.0.0.1:4000/api/mcp/oauth/callback".into(),
            scopes: vec!["read".into()],
            access_token: "CANARY-access-token-11".into(),
            refresh_token: Some("CANARY-refresh-token-22".into()),
            expires_at_ms: Some(1),
            updated_at_ms: 1,
            needs_sign_in: false,
            spent_refresh: false,
            last_error: None,
            allow_private_endpoints: false,
            allow_loopback_endpoints: false,
        }
    }

    #[test]
    fn locked_sealed_bundle_refuses_writes_without_overwriting_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let secrets_dir = dir.path().join("secrets");
        let fs_store = Arc::new(FileSecretStore::open(&secrets_dir).unwrap());
        let store_a = McpOAuthTokenStore::with_secret_store_and_keychain(
            fs_store.clone(),
            Some([0x11u8; 32]),
        );
        let rec = record("linear");
        store_a.save(&rec).unwrap();

        let sealed_path = secrets_dir.join(crate::mcp_oauth_sealed::MCP_OAUTH_SEALED_FILENAME);
        let original_bytes = std::fs::read(&sealed_path).unwrap();

        // Opening with a mismatched keychain master key locks fail-closed and NEVER overwrites!
        let store_wrong =
            McpOAuthTokenStore::with_secret_store_and_keychain(fs_store, Some([0x22u8; 32]));
        let err = store_wrong.save(&record("notion")).unwrap_err();
        assert_eq!(err.kind(), "locked");
        assert!(store_wrong.is_locked());
        assert_eq!(std::fs::read(&sealed_path).unwrap(), original_bytes);

        let rm_err = store_wrong.remove("linear").unwrap_err();
        assert_eq!(rm_err.kind(), "locked");
        assert_eq!(std::fs::read(&sealed_path).unwrap(), original_bytes);
    }

    #[test]
    fn multi_account_storage_keys_stay_isolated_while_preserving_server_identity() {
        let dir = tempfile::tempdir().unwrap();
        let store = McpOAuthTokenStore::open(dir.path()).unwrap();
        let default_rec = record("gmail");
        let mut work_rec = record("gmail");
        work_rec.account_id = Some("work".into());
        work_rec.account_label = Some("Work Gmail".into());
        work_rec.access_token = "CANARY-work-token".into();

        store.save(&default_rec).unwrap();
        store.save(&work_rec).unwrap();

        let loaded_default = store.load_account("gmail", None).unwrap().unwrap();
        let loaded_work = store.load_account("gmail", Some("work")).unwrap().unwrap();
        assert_eq!(loaded_default.server, "gmail");
        assert_eq!(loaded_default.account_id, None);
        assert_eq!(loaded_work.server, "gmail");
        assert_eq!(loaded_work.account_id.as_deref(), Some("work"));
        assert_eq!(loaded_work.access_token, "CANARY-work-token");

        // Removing work account leaves default account intact.
        assert!(store.remove_account("gmail", Some("work")).unwrap());
        assert!(store.load_account("gmail", Some("work")).unwrap().is_none());
        assert!(store.load_account("gmail", None).unwrap().is_some());
    }

    #[test]
    fn records_are_sealed_on_disk_and_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = McpOAuthTokenStore::open(dir.path()).unwrap();
        let rec = record("linear");
        store.save(&rec).unwrap();
        assert_eq!(store.load("linear").unwrap(), Some(rec.clone()));

        // Nothing on disk holds a token, the client secret or the server name in the clear.
        for entry in std::fs::read_dir(dir.path().join("secrets")).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            for canary in ["CANARY-access", "CANARY-refresh", "CANARY-client", "linear"] {
                assert!(!text.contains(canary), "{canary} written in the clear");
            }
        }

        // A fresh store instance (host restart) opens it with the persisted key.
        let reopened = McpOAuthTokenStore::open(dir.path()).unwrap();
        assert_eq!(reopened.load("linear").unwrap(), Some(rec));
        assert!(reopened.remove("linear").unwrap());
        assert_eq!(reopened.load("linear").unwrap(), None);
        assert!(!reopened.remove("linear").unwrap());
    }

    #[test]
    fn a_record_moved_to_another_server_name_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let store = McpOAuthTokenStore::open(dir.path()).unwrap();
        store.save(&record("linear")).unwrap();
        let secrets = dir.path().join("secrets");
        std::fs::copy(
            secrets.join(format!("{}.bin", record_name("linear"))),
            secrets.join(format!("{}.bin", record_name("github"))),
        )
        .unwrap();
        let err = store.load("github").unwrap_err();
        assert_eq!(err.to_string(), corrupt().to_string());
    }

    #[test]
    fn debug_and_connection_never_show_secrets() {
        let rec = record("linear");
        let dbg = format!("{rec:?}");
        let wire = serde_json::to_string(&rec.connection()).unwrap();
        for out in [&dbg, &wire] {
            assert!(!out.contains("CANARY"), "secret leaked: {out}");
        }
        assert_eq!(rec.secret_values().count(), 3);
    }

    fn file_store(dir: &std::path::Path) -> (Arc<FileSecretStore>, McpOAuthTokenStore) {
        let secrets = Arc::new(FileSecretStore::open(dir.join("secrets")).unwrap());
        let store = McpOAuthTokenStore::with_secret_store(secrets.clone());
        (secrets, store)
    }

    #[test]
    fn the_index_names_every_saved_server_until_it_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (_, store) = file_store(dir.path());
        store.save(&record("linear")).unwrap();
        store.save(&record("github")).unwrap();
        store.save(&record("linear")).unwrap();
        assert_eq!(store.indexed_servers().unwrap(), ["github", "linear"]);
        assert!(store.remove("linear").unwrap());
        assert_eq!(store.indexed_servers().unwrap(), ["github"]);
        // An entry left without its record (a crash between the two writes) is dropped on request.
        store.ensure_indexed("ghost").unwrap();
        assert_eq!(
            store.indexed_servers().unwrap(),
            ["github"],
            "no record, no entry"
        );
        store.unindex_if_absent("github").unwrap();
        assert_eq!(
            store.indexed_servers().unwrap(),
            ["github"],
            "a server with a record stays"
        );
    }

    #[test]
    fn only_records_no_index_or_configured_server_names_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let (secrets, store) = file_store(dir.path());
        // Saved before the index existed: written past it.
        for server in ["removed-before-upgrade", "configured"] {
            secrets
                .set(&record_name(server), &store.seal(&record(server)).unwrap())
                .unwrap();
        }
        store.save(&record("indexed")).unwrap();
        secrets.set("other-secret", b"not ours").unwrap();
        secrets
            .set("mcp-oauth-record-not-a-digest", b"not a record name")
            .unwrap();

        let keep = BTreeSet::from(["configured".to_owned()]);
        assert_eq!(store.remove_unindexed_records(&keep).unwrap(), 1);
        assert!(
            secrets
                .get(&record_name("removed-before-upgrade"))
                .unwrap()
                .is_none()
        );
        assert!(store.load("configured").unwrap().is_some());
        assert!(store.load("indexed").unwrap().is_some());
        assert!(secrets.get("other-secret").unwrap().is_some());
        assert!(
            secrets
                .get("mcp-oauth-record-not-a-digest")
                .unwrap()
                .is_some()
        );
        assert!(secrets.get(MCP_OAUTH_KEY_NAME).unwrap().is_some());

        // The configured server's older record joins the index, so its later removal can revoke it.
        store.ensure_indexed("configured").unwrap();
        assert_eq!(store.indexed_servers().unwrap(), ["configured", "indexed"]);
    }

    #[test]
    fn an_unreadable_index_deletes_nothing_and_sign_in_still_saves() {
        let dir = tempfile::tempdir().unwrap();
        let (secrets, store) = file_store(dir.path());
        store.save(&record("indexed")).unwrap();
        secrets
            .set(
                &record_name("unindexed"),
                &store.seal(&record("unindexed")).unwrap(),
            )
            .unwrap();
        secrets
            .set(MCP_OAUTH_INDEX_NAME, &[SEAL_VERSION; 64])
            .unwrap();

        assert!(store.indexed_servers().is_err());
        assert!(store.remove_unindexed_records(&BTreeSet::new()).is_err());
        assert!(store.load("indexed").unwrap().is_some());
        assert!(store.load("unindexed").unwrap().is_some());
        store.save(&record("new")).unwrap();
        assert!(store.load("new").unwrap().is_some());
        assert!(store.remove("new").unwrap());
    }

    #[test]
    fn sealed_bundle_tracks_saves_and_removals_while_corrupt_bin_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let (secrets, store) = file_store(dir.path());
        let rec = record("linear");
        store.save(&rec).unwrap();

        let sealed_path = dir
            .path()
            .join("secrets")
            .join(crate::mcp_oauth_sealed::MCP_OAUTH_SEALED_FILENAME);
        assert!(sealed_path.is_file(), "mcp-oauth.sealed must be created");

        let raw_sealed = std::fs::read(&sealed_path).unwrap();
        let text = String::from_utf8_lossy(&raw_sealed);
        for canary in ["CANARY-access", "CANARY-refresh", "CANARY-client", "linear"] {
            assert!(
                !text.contains(canary),
                "{canary} leaked into mcp-oauth.sealed"
            );
        }

        // Corrupting the per-server .bin record must still fail closed (never fall back to .sealed).
        secrets
            .set(&record_name("linear"), &[SEAL_VERSION; 64])
            .unwrap();
        assert!(
            store.load("linear").is_err(),
            "corrupt .bin record must fail closed rather than falling back to mcp-oauth.sealed"
        );

        // Removing the record clears it from mcp-oauth.sealed as well.
        assert!(store.remove("linear").unwrap());
        let bundle = store.sealed_store().expect("file store has sealed bundle");
        let master_key = store.master_key_bytes().unwrap();
        let all = bundle.load_all(&master_key).unwrap();
        assert!(
            !all.contains_key("linear"),
            "removed server must be pruned from mcp-oauth.sealed"
        );
    }
}
