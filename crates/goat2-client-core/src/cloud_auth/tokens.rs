//! Single-key atomic SecretStore cloud token persistence with zeroized buffers and redacted Debug (`M1-B`).

use crate::cloud_auth::types::{
    CLOUD_META_SECRET_KEY, CLOUD_TOKENS_SECRET_KEY, CloudAuthError, CloudSessionMeta,
    CloudSessionState, DEFAULT_VAULT_NAMESPACE, validate_vault_namespace,
};
use crate::cloud_auth::validator::{validate_account_id, validate_token_material};
use crate::contracts::{CoreContractError, SecretStore};
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::Zeroizing;

const TOKEN_BUNDLE_VERSION: u32 = 1;

/// Cloud access/refresh token bundle with automatic memory zeroization and redacted `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredCloudTokens {
    pub account_id: String,
    pub access_token: Zeroizing<String>,
    pub refresh_token: Option<Zeroizing<String>>,
    pub expires_at_ms: u64,
    pub dpop_thumbprint: Option<String>,
}

impl StoredCloudTokens {
    /// Validate token invariants without echoing any secret values.
    pub fn validate(&self) -> Result<(), CloudAuthError> {
        validate_account_id(&self.account_id)?;
        validate_token_material("access_token", self.access_token.as_str())?;
        if let Some(refresh) = self.refresh_token.as_deref() {
            validate_token_material("refresh_token", refresh)?;
        }
        if self.expires_at_ms == 0 {
            return Err(CloudAuthError::Contract(CoreContractError::InvalidInput {
                field: "expires_at_ms".into(),
                reason: "must be positive".into(),
            }));
        }
        if let Some(jkt) = self.dpop_thumbprint.as_deref()
            && (jkt.is_empty() || jkt.len() > 128 || !jkt.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err(CloudAuthError::Contract(CoreContractError::InvalidInput {
                field: "dpop_thumbprint".into(),
                reason: "invalid JWK thumbprint format".into(),
            }));
        }
        Ok(())
    }

    /// Derive non-secret session metadata for a given timestamp and refresh skew window.
    pub fn to_meta(&self, now_ms: u64, refresh_skew_ms: u64) -> CloudSessionMeta {
        let state = if now_ms.saturating_add(refresh_skew_ms) >= self.expires_at_ms {
            CloudSessionState::RefreshRequired
        } else {
            CloudSessionState::Authenticated
        };
        CloudSessionMeta {
            account_id: self.account_id.clone(),
            state,
            expires_at_ms: Some(self.expires_at_ms),
        }
    }
}

impl fmt::Debug for StoredCloudTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredCloudTokens")
            .field("account_id", &self.account_id)
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at_ms", &self.expires_at_ms)
            .field("dpop_thumbprint", &self.dpop_thumbprint)
            .finish()
    }
}

/// Fenced token representing ownership of the single in-flight token refresh slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshTicket {
    pub session_generation: u64,
    pub refresh_epoch: u64,
}

/// Result of requesting entry into the single-flight token refresh fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RefreshStartOutcome {
    /// Existing access token is still fresh outside the skew window (and `force` was `false`).
    FreshTokenAvailable { expires_at_ms: u64 },
    /// Caller won the single-flight slot and must call commit or abort with this ticket.
    Proceed {
        session_generation: u64,
        refresh_epoch: u64,
    },
    /// Another caller already owns the active refresh slot; await its completion.
    InFlight { refresh_epoch: u64 },
}

/// Borrowed serialization view so no unzeroized intermediate `String` copies of secrets are created.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTokenBundleRef<'a> {
    v: u32,
    account_id: &'a str,
    access_token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<&'a str>,
    expires_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    dpop_thumbprint: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    commit_id: Option<&'a str>,
}

/// Deserialization wrapper that holds secrets inside [`Zeroizing<String>`] from the moment serde
/// constructs each field, so even partial deserialization failures scrub parsed token bytes on drop.
struct ZeroizingStringField(Zeroizing<String>);

impl<'de> Deserialize<'de> for ZeroizingStringField {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|s| Self(Zeroizing::new(s)))
    }
}

/// Owned deserialization target using zeroizing secret fields.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTokenBundleOwned {
    v: u32,
    account_id: String,
    access_token: ZeroizingStringField,
    #[serde(default)]
    refresh_token: Option<ZeroizingStringField>,
    expires_at_ms: u64,
    #[serde(default)]
    dpop_thumbprint: Option<String>,
    #[serde(default)]
    commit_id: Option<String>,
}

/// Stateless persistence adapter storing one atomic versioned bundle per `vault_namespace`.
///
/// The default namespace (`goat.cloud.default`) uses [`CLOUD_TOKENS_SECRET_KEY`] (and cleans legacy
/// [`CLOUD_META_SECRET_KEY`] on wipe). Non-default namespaces derive disjoint storage keys so
/// separate namespaces sharing one [`SecretStore`] can never read, overwrite, or wipe each other.
pub struct TokenVault;

impl TokenVault {
    /// Derive the disjoint `SecretStore` key for `vault_namespace`.
    pub fn tokens_key(vault_namespace: &str) -> String {
        if vault_namespace == DEFAULT_VAULT_NAMESPACE {
            CLOUD_TOKENS_SECRET_KEY.to_owned()
        } else {
            format!("{CLOUD_TOKENS_SECRET_KEY}.{vault_namespace}")
        }
    }

    /// Atomically persist validated tokens under the default namespace key.
    pub fn save_session(
        store: &dyn SecretStore,
        tokens: &StoredCloudTokens,
    ) -> Result<(), CloudAuthError> {
        Self::save_session_for(store, DEFAULT_VAULT_NAMESPACE, tokens)
    }

    /// Atomically persist validated tokens under the disjoint key for `vault_namespace`.
    ///
    /// Refuses to overwrite an existing commit-tagged managed vault with an untagged bundle.
    /// A failed write never destroys any previously stored valid session.
    pub fn save_session_for(
        store: &dyn SecretStore,
        vault_namespace: &str,
        tokens: &StoredCloudTokens,
    ) -> Result<(), CloudAuthError> {
        if let Some((_, Some(_))) = Self::load_session_with_commit(store, vault_namespace)? {
            return Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "cannot overwrite commit-tagged vault with untagged bundle".into(),
            }));
        }
        Self::save_session_with_commit(store, vault_namespace, tokens, None)
    }

    /// Atomically persist validated tokens tagged with an optional non-secret `commit_id` for
    /// positive two-phase commit verification on restore.
    pub fn save_session_with_commit(
        store: &dyn SecretStore,
        vault_namespace: &str,
        tokens: &StoredCloudTokens,
        commit_id: Option<&str>,
    ) -> Result<(), CloudAuthError> {
        validate_vault_namespace(vault_namespace)?;
        tokens.validate()?;
        if let Some(id) = commit_id
            && (id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(CloudAuthError::Contract(CoreContractError::InvalidInput {
                field: "commit_id".into(),
                reason: "must be 1..=128 ASCII hex characters".into(),
            }));
        }

        let bundle = PersistedTokenBundleRef {
            v: TOKEN_BUNDLE_VERSION,
            account_id: &tokens.account_id,
            access_token: tokens.access_token.as_str(),
            refresh_token: tokens.refresh_token.as_deref().map(String::as_str),
            expires_at_ms: tokens.expires_at_ms,
            dpop_thumbprint: tokens.dpop_thumbprint.as_deref(),
            commit_id,
        };
        let encoded_tokens = Zeroizing::new(serde_json::to_string(&bundle).map_err(|_| {
            CloudAuthError::Contract(CoreContractError::InvalidJson {
                context: "cloud_tokens".into(),
                reason: "failed to encode cloud token bundle".into(),
            })
        })?);

        let key = Self::tokens_key(vault_namespace);
        store.set_secret(&key, encoded_tokens.as_str())?;
        Ok(())
    }

    /// Load and validate the atomic cloud token bundle for the default namespace.
    pub fn load_session(
        store: &dyn SecretStore,
    ) -> Result<Option<StoredCloudTokens>, CloudAuthError> {
        Self::load_session_for(store, DEFAULT_VAULT_NAMESPACE)
    }

    /// Load and validate an untagged standalone cloud token bundle for `vault_namespace`.
    ///
    /// Rejects commit-tagged bundles with [`CoreContractError::Conflict`] so managed FFI vaults
    /// cannot bypass positive commit-evidence verification via this convenience helper.
    pub fn load_session_for(
        store: &dyn SecretStore,
        vault_namespace: &str,
    ) -> Result<Option<StoredCloudTokens>, CloudAuthError> {
        match Self::load_session_with_commit(store, vault_namespace)? {
            None => Ok(None),
            Some((tokens, None)) => Ok(Some(tokens)),
            Some((_, Some(_))) => Err(CloudAuthError::Contract(CoreContractError::Conflict {
                reason: "commit-tagged cloud token bundle requires verified commit evidence".into(),
            })),
        }
    }

    /// Load and validate the atomic cloud token bundle together with its optional `commit_id`.
    pub fn load_session_with_commit(
        store: &dyn SecretStore,
        vault_namespace: &str,
    ) -> Result<Option<(StoredCloudTokens, Option<String>)>, CloudAuthError> {
        validate_vault_namespace(vault_namespace)?;
        let key = Self::tokens_key(vault_namespace);
        let Some(raw_tokens) = store.get_secret(&key)? else {
            return Ok(None);
        };
        let bundle: PersistedTokenBundleOwned =
            serde_json::from_str(raw_tokens.as_str()).map_err(|_| {
                CloudAuthError::Contract(CoreContractError::InvalidJson {
                    context: "cloud_tokens".into(),
                    reason: "stored cloud token bundle is malformed".into(),
                })
            })?;
        if bundle.v != TOKEN_BUNDLE_VERSION {
            return Err(CloudAuthError::Contract(CoreContractError::InvalidJson {
                context: "cloud_tokens".into(),
                reason: "unsupported cloud token bundle version".into(),
            }));
        }
        if let Some(id) = bundle.commit_id.as_deref()
            && (id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(CloudAuthError::Contract(CoreContractError::InvalidJson {
                context: "cloud_tokens".into(),
                reason: "stored cloud token bundle commit_id is malformed".into(),
            }));
        }
        let tokens = StoredCloudTokens {
            account_id: bundle.account_id,
            access_token: bundle.access_token.0,
            refresh_token: bundle.refresh_token.map(|f| f.0),
            expires_at_ms: bundle.expires_at_ms,
            dpop_thumbprint: bundle.dpop_thumbprint,
        };
        tokens.validate()?;
        Ok(Some((tokens, bundle.commit_id)))
    }

    /// Delete the primary atomic token bundle (and legacy metadata key) for the default namespace.
    pub fn wipe_session(store: &dyn SecretStore) -> Result<(), CloudAuthError> {
        Self::wipe_session_for(store, DEFAULT_VAULT_NAMESPACE)
    }

    /// Delete the disjoint token bundle for `vault_namespace`. Legacy [`CLOUD_META_SECRET_KEY`] is
    /// deleted only for [`DEFAULT_VAULT_NAMESPACE`] so other namespaces never touch shared keys.
    pub fn wipe_session_for(
        store: &dyn SecretStore,
        vault_namespace: &str,
    ) -> Result<(), CloudAuthError> {
        validate_vault_namespace(vault_namespace)?;
        let key = Self::tokens_key(vault_namespace);
        let primary = store.delete_secret(&key);
        if vault_namespace == DEFAULT_VAULT_NAMESPACE {
            let legacy = store.delete_secret(CLOUD_META_SECRET_KEY);
            primary?;
            legacy?;
            Ok(())
        } else {
            primary?;
            Ok(())
        }
    }
}
