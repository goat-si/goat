//! Encrypted OAuth token records for external HTTP MCP servers (W4-5 centralized MCP OAuth
//! gateway).
//!
//! One record per server lives in the host secret directory (`<dataDir>/secrets`, owner-only
//! files) under an opaque name (`mcp-oauth-record-<sha256(server)>`). Each record is sealed with
//! AES-256-GCM; the additional data binds it to its server name, so a record copied onto another
//! server's name fails to open. The 32-byte sealing key is itself a sealed record of the secret
//! vault (`mcp-oauth-seal-key.vault`), under a master key from the system keyring or a configured
//! backend ([crate::keyring]). A key an older version left as a plaintext file keeps its value and
//! is sealed on the first open. Without a usable backend the store is locked: nothing is saved.
//! With the ephemeral backend, sign-ins last as long as the process.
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

use goat2_contracts::{
    McpOAuthClientKind, McpOAuthConnection, McpOAuthErrorCode, McpOAuthState, VaultBackendKind,
};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::keyring::{VaultKeys, default_keys};
use crate::mcp_oauth_sealed::{SealedMcpOAuthStore, sealing_json};
use crate::migration::oauth_key_record;
use crate::store::{FileSecretStore, SecretStore, StoreError};
use crate::vault::VaultError;
use crate::vault::records::{RECORD_SUFFIX, VaultCore};

mod injected_key;
mod older_version;
use injected_key::take_keychain_master_key_from_env;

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
/// Prefix of every sealed connector secret.
const CONNECTOR_PREFIX: &str = "sealed-";
const CONNECTOR_AAD_DOMAIN: &[u8] = b"goat2-connector-vault-v1:";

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

/// Everything GOAT keeps for one server's OAuth session. Its tokens are wiped on drop. It has no
/// `Clone` and no public `Serialize` (checked below); only this crate writes it, sealed
/// ([RecordBody]).
#[derive(PartialEq, Eq, Deserialize)]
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

impl Drop for McpOAuthRecord {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
        self.client_secret.zeroize();
    }
}

impl ZeroizeOnDrop for McpOAuthRecord {}

goat2_contracts::assert_not_implemented!(
    McpOAuthRecord: Clone, Copy, serde::Serialize, std::fmt::Display
);

/// [McpOAuthRecord] as it is written, borrowed: the only way its tokens are serialized.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecordBody<'a> {
    server: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_label: Option<&'a str>,
    server_url: &'a str,
    resource: &'a str,
    issuer: &'a str,
    authorization_endpoint: &'a str,
    token_endpoint: &'a str,
    revocation_endpoint: Option<&'a str>,
    client_id: &'a str,
    client_secret: Option<&'a str>,
    token_endpoint_auth: TokenEndpointAuth,
    client_kind: McpOAuthClientKind,
    redirect_uri: &'a str,
    scopes: &'a [String],
    access_token: &'a str,
    refresh_token: Option<&'a str>,
    expires_at_ms: Option<i64>,
    updated_at_ms: i64,
    needs_sign_in: bool,
    spent_refresh: bool,
    last_error: Option<McpOAuthErrorCode>,
    allow_private_endpoints: bool,
    allow_loopback_endpoints: bool,
}

impl<'a> From<&'a McpOAuthRecord> for RecordBody<'a> {
    fn from(record: &'a McpOAuthRecord) -> Self {
        Self {
            server: &record.server,
            account_id: record.account_id.as_deref(),
            account_label: record.account_label.as_deref(),
            server_url: &record.server_url,
            resource: &record.resource,
            issuer: &record.issuer,
            authorization_endpoint: &record.authorization_endpoint,
            token_endpoint: &record.token_endpoint,
            revocation_endpoint: record.revocation_endpoint.as_deref(),
            client_id: &record.client_id,
            client_secret: record.client_secret.as_deref(),
            token_endpoint_auth: record.token_endpoint_auth,
            client_kind: record.client_kind,
            redirect_uri: &record.redirect_uri,
            scopes: &record.scopes,
            access_token: &record.access_token,
            refresh_token: record.refresh_token.as_deref(),
            expires_at_ms: record.expires_at_ms,
            updated_at_ms: record.updated_at_ms,
            needs_sign_in: record.needs_sign_in,
            spent_refresh: record.spent_refresh,
            last_error: record.last_error,
            allow_private_endpoints: record.allow_private_endpoints,
            allow_loopback_endpoints: record.allow_loopback_endpoints,
        }
    }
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

impl Drop for PendingMcpRevocation {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
        self.client_secret.zeroize();
    }
}

impl ZeroizeOnDrop for PendingMcpRevocation {}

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
    /// or desktop keychain provider). When absent the sealing key comes from the vault.
    keychain_master_key: Option<Zeroizing<[u8; 32]>>,
    sealing_key: SealingKey,
    /// Fail-closed lock flag set if an existing `mcp-oauth.sealed` fails decryption/AAD verification.
    locked: std::sync::atomic::AtomicBool,
    rng: SystemRandom,
    /// Held across each record write or removal together with its index update, and across the sweep of unindexed
    /// records, so the sweep never sees a record whose index entry is still to come.
    index_lock: Mutex<()>,
}

/// Where the sealing key is kept.
#[derive(Clone)]
enum SealingKey {
    Vault(Arc<VaultCore>),
    /// No usable vault backend on this host.
    Unavailable,
    /// A store without a folder (tests) keeps it beside its records, in memory.
    InStore,
}

impl SealingKey {
    fn of(secrets: &dyn SecretStore, keys: Option<Arc<VaultKeys>>) -> Self {
        match (secrets.directory(), keys) {
            (None, _) => Self::InStore,
            (Some(dir), Some(keys)) => Self::Vault(Arc::new(VaultCore::new(dir, keys))),
            (Some(_), None) => Self::Unavailable,
        }
    }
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

fn connector_aad_for(slot_key: &str) -> Vec<u8> {
    let mut aad = CONNECTOR_AAD_DOMAIN.to_vec();
    aad.extend_from_slice(slot_key.as_bytes());
    aad
}

fn seal_item(
    key: &LessSafeKey,
    rng: &SystemRandom,
    aad: Vec<u8>,
    mut body: Zeroizing<Vec<u8>>,
) -> Result<Vec<u8>, StoreError> {
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(&mut nonce).map_err(|_| corrupt())?;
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

/// Opens what [seal_item] sealed under `aad`.
fn open_sealed(
    key: &LessSafeKey,
    aad: Vec<u8>,
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, StoreError> {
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
    /// opens fail-closed locked rather than silently using another key. Otherwise the sealing key
    /// is a record of the secret vault, and a plaintext key file is sealed in the background.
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
            Ok(None) => {
                let s = Self::with_secret_store_and_keychain(Arc::new(store), None);
                s.prepare_in_background();
                Ok(s)
            }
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
        Self::with_keys(secrets, keychain_master_key, default_keys())
    }

    fn with_keys(
        secrets: Arc<dyn SecretStore>,
        keychain_master_key: Option<[u8; 32]>,
        keys: Option<Arc<VaultKeys>>,
    ) -> Self {
        Self {
            sealing_key: SealingKey::of(secrets.as_ref(), keys),
            secrets,
            key: OnceLock::new(),
            keychain_master_key: keychain_master_key.map(Zeroizing::new),
            locked: std::sync::atomic::AtomicBool::new(false),
            rng: SystemRandom::new(),
            index_lock: Mutex::new(()),
        }
    }

    /// Loads the vault's key, and seals plaintext an older version left, before the first request
    /// needs it. The host opens this store while it starts, and a keyring may be slow.
    fn prepare_in_background(&self) {
        let SealingKey::Vault(vault) = &self.sealing_key else {
            return;
        };
        let has_key = self.secrets.directory().is_some_and(|dir| {
            vault.has_unfinished_work().unwrap_or(false)
                || dir
                    .join(format!("{MCP_OAUTH_KEY_NAME}{RECORD_SUFFIX}"))
                    .exists()
        });
        if !has_key {
            return;
        }
        let vault = vault.clone();
        let spawned = std::thread::Builder::new()
            .name("goat2-vault-open".into())
            .spawn(move || {
                if let Err(error) = vault.finish_work() {
                    tracing::warn!(kind = error.kind(), "the secret vault could not be opened");
                }
            });
        if spawned.is_err() {
            tracing::warn!("the secret vault will open on first use");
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
        let bytes = match &self.sealing_key {
            SealingKey::Vault(vault) => {
                let key = vault
                    .random_record(&oauth_key_record(), |key| {
                        older_version::set_aside_what_does_not_open(self.secrets.as_ref(), key)
                            .map_err(|_| VaultError::Storage)
                    })
                    .map_err(|error| {
                        StoreError::Locked(format!("the MCP OAuth key is {}", error.kind()))
                    })?;
                Zeroizing::new(key.expose().clone())
            }
            SealingKey::Unavailable => {
                return Err(StoreError::Locked(
                    "no usable secret vault backend on this host".to_owned(),
                ));
            }
            SealingKey::InStore => {
                Zeroizing::new(self.secrets.get_or_create_random(MCP_OAUTH_KEY_NAME, 32)?)
            }
        };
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
        let sealed = self.seal_with(connector_aad_for(slot_key), plaintext.to_vec())?;
        self.secrets
            .set(&format!("{CONNECTOR_PREFIX}{slot_key}"), &sealed)
    }

    /// Opens a sealed connector vault secret (`sealed-<slot_key>`).
    pub fn load_sealed_connector_secret(
        &self,
        slot_key: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, StoreError> {
        self.ensure_unlocked()?;
        let Some(sealed) = self.sealed_item(&format!("{CONNECTOR_PREFIX}{slot_key}"))? else {
            return Ok(None);
        };
        self.open_with(connector_aad_for(slot_key), &sealed)
            .map(Some)
    }

    /// Whether a connector vault slot is filled. The secret stays sealed.
    pub fn has_sealed_connector_secret(&self, slot_key: &str) -> Result<bool, StoreError> {
        self.ensure_unlocked()?;
        Ok(self
            .sealed_item(&format!("{CONNECTOR_PREFIX}{slot_key}"))?
            .is_some())
    }

    fn key(&self) -> Result<&LessSafeKey, StoreError> {
        if let Some(key) = self.key.get() {
            return Ok(key);
        }
        let bytes = self.master_key_bytes()?;
        let unbound = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| corrupt())?;
        Ok(self.key.get_or_init(|| LessSafeKey::new(unbound)))
    }

    /// The bundle of every record. None under the ephemeral backend: a bundle that outlives its
    /// key would lock the store after a restart.
    fn sealed_store(&self) -> Option<SealedMcpOAuthStore> {
        if self.keychain_master_key.is_none()
            && let SealingKey::Vault(vault) = &self.sealing_key
            && vault.kind() == VaultBackendKind::EphemeralMemoryOnly
        {
            return None;
        }
        self.secrets
            .directory()
            .map(SealedMcpOAuthStore::in_secrets_dir)
    }

    /// Seals `body` under the additional data `aad`.
    fn seal_with(&self, aad: Vec<u8>, body: Vec<u8>) -> Result<Vec<u8>, StoreError> {
        let body = Zeroizing::new(body);
        seal_item(self.key()?, &self.rng, aad, body)
    }

    /// Opens what [Self::seal_with] sealed under `aad`.
    fn open_with(&self, aad: Vec<u8>, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, StoreError> {
        open_sealed(self.key()?, aad, sealed)
    }

    /// A stored item, read once the key is there: getting the key can move the item aside
    /// ([older_version]). An absent item needs no key.
    fn sealed_item(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        if self.secrets.get(name)?.is_none() {
            return Ok(None);
        }
        self.key()?;
        self.secrets.get(name)
    }

    /// Seals `record` under its canonical storage key (`server` or `server#account-<id>`).
    fn seal(&self, record: &McpOAuthRecord) -> Result<Vec<u8>, StoreError> {
        let body = sealing_json(&RecordBody::from(record))?;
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
        match self.sealed_item(MCP_OAUTH_INDEX_NAME)? {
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
        let Some(sealed) = self.sealed_item(&record_name(server))? else {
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
        let body = sealing_json(pending)?;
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

#[cfg(test)]
mod tests;
