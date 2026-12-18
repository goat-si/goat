//! Single-key atomic SecretStore cloud token persistence with zeroized buffers and redacted Debug (`M1-B`).

use crate::cloud_auth::types::{
    CLOUD_META_SECRET_KEY, CLOUD_TOKENS_SECRET_KEY, CloudAuthError, CloudSessionMeta,
    CloudSessionState,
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
}

/// Stateless persistence adapter storing one atomic versioned bundle under
/// [`CLOUD_TOKENS_SECRET_KEY`] and deriving non-secret metadata from it.
pub struct TokenVault;

impl TokenVault {
    /// Atomically persist validated tokens under a single `SecretStore` key.
    ///
    /// A failed write never destroys any previously stored valid session.
    pub fn save_session(
        store: &dyn SecretStore,
        tokens: &StoredCloudTokens,
    ) -> Result<(), CloudAuthError> {
        tokens.validate()?;

        let bundle = PersistedTokenBundleRef {
            v: TOKEN_BUNDLE_VERSION,
            account_id: &tokens.account_id,
            access_token: tokens.access_token.as_str(),
            refresh_token: tokens.refresh_token.as_deref().map(String::as_str),
            expires_at_ms: tokens.expires_at_ms,
            dpop_thumbprint: tokens.dpop_thumbprint.as_deref(),
        };
        let encoded_tokens = Zeroizing::new(serde_json::to_string(&bundle).map_err(|_| {
            CloudAuthError::Contract(CoreContractError::InvalidJson {
                context: "cloud_tokens".into(),
                reason: "failed to encode cloud token bundle".into(),
            })
        })?);

        store.set_secret(CLOUD_TOKENS_SECRET_KEY, encoded_tokens.as_str())?;
        Ok(())
    }

    /// Load and validate the atomic cloud token bundle from `store`. Returns `Ok(None)` when absent.
    pub fn load_session(
        store: &dyn SecretStore,
    ) -> Result<Option<StoredCloudTokens>, CloudAuthError> {
        let Some(raw_tokens) = store.get_secret(CLOUD_TOKENS_SECRET_KEY)? else {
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
        let tokens = StoredCloudTokens {
            account_id: bundle.account_id,
            access_token: bundle.access_token.0,
            refresh_token: bundle.refresh_token.map(|f| f.0),
            expires_at_ms: bundle.expires_at_ms,
            dpop_thumbprint: bundle.dpop_thumbprint,
        };
        tokens.validate()?;
        Ok(Some(tokens))
    }

    /// Delete the primary atomic token bundle and any legacy metadata key from `store`.
    /// Attempts both keys and surfaces the first error so cleanup failures are never silently ignored.
    pub fn wipe_session(store: &dyn SecretStore) -> Result<(), CloudAuthError> {
        let primary = store.delete_secret(CLOUD_TOKENS_SECRET_KEY);
        let legacy = store.delete_secret(CLOUD_META_SECRET_KEY);
        primary?;
        legacy?;
        Ok(())
    }
}
