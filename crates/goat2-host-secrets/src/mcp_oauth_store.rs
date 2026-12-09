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

use std::sync::{Arc, OnceLock};

use goat2_contracts::{McpOAuthClientKind, McpOAuthConnection, McpOAuthErrorCode, McpOAuthState};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::store::{FileSecretStore, SecretStore, StoreError};

/// Store name of the sealing key.
pub const MCP_OAUTH_KEY_NAME: &str = "mcp-oauth-seal-key";
/// Prefix of every sealed record name.
pub const MCP_OAUTH_RECORD_PREFIX: &str = "mcp-oauth-record-";
/// Every name this module owns starts with this; other secret writers must leave it alone.
pub const MCP_OAUTH_RESERVED_PREFIX: &str = "mcp-oauth-";
const SEAL_VERSION: u8 = 1;
const AAD_DOMAIN: &[u8] = b"goat2-mcp-oauth-record-v1\0";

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
    /// The metadata-only view sent to the UI and agents.
    pub fn connection(&self) -> McpOAuthConnection {
        McpOAuthConnection {
            server: self.server.clone(),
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

/// Sealed per-server OAuth records in the host secret store.
pub struct McpOAuthTokenStore {
    secrets: Arc<dyn SecretStore>,
    key: OnceLock<LessSafeKey>,
    rng: SystemRandom,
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

impl McpOAuthTokenStore {
    /// Opens `<data_dir>/secrets`.
    pub fn open(data_dir: &std::path::Path) -> Result<Self, StoreError> {
        let store = FileSecretStore::open(data_dir.join("secrets"))?;
        Ok(Self::with_secret_store(Arc::new(store)))
    }

    pub fn with_secret_store(secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            secrets,
            key: OnceLock::new(),
            rng: SystemRandom::new(),
        }
    }

    fn key(&self) -> Result<&LessSafeKey, StoreError> {
        if let Some(key) = self.key.get() {
            return Ok(key);
        }
        let bytes = self.secrets.get_or_create_random(MCP_OAUTH_KEY_NAME, 32)?;
        if bytes.len() != 32 {
            return Err(corrupt());
        }
        let unbound = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| corrupt())?;
        Ok(self.key.get_or_init(|| LessSafeKey::new(unbound)))
    }

    /// Seals `record` for its server name.
    fn seal(&self, record: &McpOAuthRecord) -> Result<Vec<u8>, StoreError> {
        let key = self.key()?;
        let mut nonce = [0u8; NONCE_LEN];
        self.rng.fill(&mut nonce).map_err(|_| corrupt())?;
        let mut body = serde_json::to_vec(record).map_err(|_| corrupt())?;
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad_for(&record.server)),
            &mut body,
        )
        .map_err(|_| corrupt())?;
        let mut out = Vec::with_capacity(1 + NONCE_LEN + body.len());
        out.push(SEAL_VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&body);
        Ok(out)
    }

    fn unseal(&self, server: &str, sealed: &[u8]) -> Result<McpOAuthRecord, StoreError> {
        let key = self.key()?;
        if sealed.len() < 1 + NONCE_LEN || sealed[0] != SEAL_VERSION {
            return Err(corrupt());
        }
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&sealed[1..1 + NONCE_LEN]);
        let mut body = sealed[1 + NONCE_LEN..].to_vec();
        let plain = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad_for(server)),
                &mut body,
            )
            .map_err(|_| corrupt())?;
        let record: McpOAuthRecord = serde_json::from_slice(plain).map_err(|_| corrupt())?;
        if record.server != server {
            return Err(corrupt());
        }
        Ok(record)
    }

    /// The server's record, or None when it has never signed in (or signed out).
    pub fn load(&self, server: &str) -> Result<Option<McpOAuthRecord>, StoreError> {
        match self.secrets.get(&record_name(server))? {
            None => Ok(None),
            Some(sealed) => self.unseal(server, &sealed).map(Some),
        }
    }

    /// Replaces the server's record (atomically: on an error the old record stays).
    pub fn save(&self, record: &McpOAuthRecord) -> Result<(), StoreError> {
        let sealed = self.seal(record)?;
        self.secrets.set(&record_name(&record.server), &sealed)
    }

    /// Deletes the server's record; true when one was there.
    pub fn remove(&self, server: &str) -> Result<bool, StoreError> {
        self.secrets.remove_present(&record_name(server))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(server: &str) -> McpOAuthRecord {
        McpOAuthRecord {
            server: server.into(),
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
            last_error: None,
            allow_private_endpoints: false,
            allow_loopback_endpoints: false,
        }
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
}
