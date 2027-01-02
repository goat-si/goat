//! Host-level consent-gated, AEAD-sealed browser state handoff types and opaque handle store.
//!
//! Security invariants:
//! - Payloads stay AEAD-sealed (`SealedBrowserStateEnvelope`) at rest in memory; zero plaintext
//!   cookie or storage values are stored in handles, receipts, errors, or logs.
//! - Every handle is bound to `(thread_key, canonical_sorted_origins)` and expires after a
//!   bounded TTL.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use goat2_host_secrets::requests::normalize_secret_origin;
use goat2_host_secrets::state_seal::{
    SealedBrowserStateEnvelope, StateSealKey, open_browser_state, seal_browser_state,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crate::direct_cdp::state_handoff::{
    STATE_HANDOFF_CONSENT_REQUIRED_CODE, StateExportReceipt, StateHandoffConsent,
    StateHandoffConsentRegistry, StateHandoffError, StateHandoffOp, StateHandoffReceipt,
};

/// Maximum consent lifetime accepted from UI consent registration (15 minutes).
pub const MAX_STATE_HANDOFF_TTL_MS: u64 = 15 * 60 * 1_000;
/// Default consent lifetime when omitted by the UI caller (5 minutes).
pub const DEFAULT_STATE_HANDOFF_TTL_MS: u64 = 5 * 60 * 1_000;
/// Maximum opaque sealed handles retained in memory at once across all threads.
const MAX_SEALED_HANDLES: usize = 64;
/// Maximum opaque sealed handles retained per thread so one thread cannot evict others.
const MAX_SEALED_HANDLES_PER_THREAD: usize = 8;
/// Maximum total ciphertext bytes retained across all handles in memory (32 MiB).
const MAX_SEALED_STORE_BYTES: usize = 32 * 1024 * 1024;
/// Lifetime of an exported opaque sealed handle (15 minutes).
const SEALED_HANDLE_TTL_MS: i64 = 15 * 60 * 1_000;

/// Non-secret opaque receipt returned by `browser.export_state` (MCP and HTTP).
/// Never includes raw cookie or storage values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueStateExportReceipt {
    pub ok: bool,
    pub state_handle: String,
    pub origins: Vec<String>,
    pub origin_count: u64,
    pub cookie_count: u64,
    pub storage_entry_count: u64,
    pub schema_version: u32,
    pub key_id: String,
}

/// Input source for `browser.import_state`: either a host-issued opaque handle or an explicit
/// AEAD-sealed envelope.
#[derive(Debug, Clone)]
pub enum BrowserStateImportSource {
    Handle(String),
    SealedEnvelope(SealedBrowserStateEnvelope),
}

/// Typed host-level error returned by browser state handoff operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BrowserStateHandoffError {
    #[error("{0}")]
    ConsentRequired(String),
    #[error("{0}")]
    BlockedHost(String),
    #[error("{0}")]
    BrowserDisabled(String),
    #[error("{0}")]
    OriginRevoked(String),
    #[error("{0}")]
    InvalidParams(String),
    #[error("{0}")]
    TabNotFound(String),
    #[error("{0}")]
    BotChallenge(String),
    #[error("{0}")]
    OutcomeUnknown(String),
    #[error("{0}")]
    Unavailable(String),
}

impl BrowserStateHandoffError {
    pub fn wire_code(&self) -> &'static str {
        match self {
            Self::ConsentRequired(_) => STATE_HANDOFF_CONSENT_REQUIRED_CODE,
            Self::BlockedHost(_) => "blocked_host",
            Self::BrowserDisabled(_) => "browser_disabled",
            Self::OriginRevoked(_) => crate::direct_cdp::origin_grants::ORIGIN_GRANT_REVOKED_CODE,
            Self::InvalidParams(_) => "params_not_allowed",
            Self::TabNotFound(_) => "tab_closed",
            Self::BotChallenge(_) => "bot_challenge",
            Self::OutcomeUnknown(_) => "outcome_unknown",
            Self::Unavailable(_) => "unavailable",
        }
    }
}

impl From<StateHandoffError> for BrowserStateHandoffError {
    fn from(err: StateHandoffError) -> Self {
        match err {
            StateHandoffError::ConsentRequired
            | StateHandoffError::ConsentExpired
            | StateHandoffError::OriginNotConsented => Self::ConsentRequired(err.to_string()),
            StateHandoffError::SealFailed => Self::InvalidParams(err.to_string()),
        }
    }
}

struct StoredSealedState {
    thread_key: String,
    consent_id: String,
    origins: Vec<String>,
    envelope: SealedBrowserStateEnvelope,
    source_seal_key: Option<Arc<StateSealKey>>,
    byte_len: usize,
    expires_at_ms: i64,
}

/// Bounded in-memory table of opaque handles pointing to AEAD-sealed browser state envelopes.
#[derive(Default)]
pub(crate) struct SealedStateHandleStore {
    entries: Mutex<HashMap<String, StoredSealedState>>,
}

impl SealedStateHandleStore {
    pub(crate) fn insert(
        &self,
        thread_key: String,
        consent_id: String,
        origins: Vec<String>,
        envelope: SealedBrowserStateEnvelope,
        source_seal_key: Option<Arc<StateSealKey>>,
        now_ms: i64,
    ) -> String {
        let handle = generate_state_handle();
        let byte_len = envelope.ciphertext_b64.len() + envelope.nonce_b64.len();
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, entry| entry.expires_at_ms > now_ms);
        // Enforce per-thread handle cap first so one thread never crowds out other threads.
        while guard
            .values()
            .filter(|e| e.thread_key == thread_key)
            .count()
            >= MAX_SEALED_HANDLES_PER_THREAD
        {
            let Some(oldest_same_thread) = guard
                .iter()
                .filter(|(_, e)| e.thread_key == thread_key)
                .min_by_key(|(_, e)| e.expires_at_ms)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            guard.remove(&oldest_same_thread);
        }
        // Enforce global handle count and total memory budget.
        while guard.len() >= MAX_SEALED_HANDLES
            || (guard.values().map(|e| e.byte_len).sum::<usize>() + byte_len
                > MAX_SEALED_STORE_BYTES
                && !guard.is_empty())
        {
            let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, e)| e.expires_at_ms)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            guard.remove(&oldest);
        }
        guard.insert(
            handle.clone(),
            StoredSealedState {
                thread_key,
                consent_id,
                origins,
                envelope,
                source_seal_key,
                byte_len,
                expires_at_ms: now_ms.saturating_add(SEALED_HANDLE_TTL_MS),
            },
        );
        handle
    }

    /// Removes all handles minted under `consent_id` immediately upon consent revocation.
    pub(crate) fn revoke_by_consent_id(&self, consent_id: &str) {
        let trimmed = consent_id.trim();
        if trimmed.is_empty() {
            return;
        }
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|_, entry| entry.consent_id != trimmed);
    }

    pub(crate) fn resolve(
        &self,
        handle: &str,
        thread_key: &str,
        expected_origins: &BTreeSet<String>,
        target_seal_key: Option<&StateSealKey>,
        now_ms: i64,
    ) -> Result<SealedBrowserStateEnvelope, BrowserStateHandoffError> {
        let id = handle.trim();
        if id.is_empty() {
            return Err(BrowserStateHandoffError::InvalidParams(
                "stateHandle must be a non-empty opaque handle.".into(),
            ));
        }
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, entry| entry.expires_at_ms > now_ms);
        let Some(entry) = guard.get(id) else {
            return Err(BrowserStateHandoffError::InvalidParams(
                "Unknown or expired browser state handle.".into(),
            ));
        };
        if entry.thread_key != thread_key {
            return Err(BrowserStateHandoffError::ConsentRequired(
                "Browser state handle belongs to a different thread.".into(),
            ));
        }
        let expected_vec: Vec<String> = expected_origins.iter().cloned().collect();
        if entry.origins != expected_vec || entry.envelope.origins != expected_vec {
            return Err(BrowserStateHandoffError::ConsentRequired(
                "Browser state handle origins do not match the consented import origins.".into(),
            ));
        }
        let envelope = entry.envelope.clone();
        let source_key = entry.source_seal_key.clone();
        drop(guard);

        // If transferring across engines with distinct sealing keys (e.g. Chrome -> Headless),
        // authenticate and re-seal strictly under the same `(thread_key, expected_vec)` AAD.
        if let (Some(src), Some(dst)) = (source_key.as_deref(), target_seal_key)
            && src.key_id() != dst.key_id()
            && envelope.key_id == src.key_id()
        {
            let payload =
                open_browser_state(src, thread_key, &expected_vec, &envelope).map_err(|_| {
                    BrowserStateHandoffError::InvalidParams(
                        "Sealed browser state failed AEAD authentication.".into(),
                    )
                })?;
            return seal_browser_state(dst, thread_key, &expected_vec, &payload).map_err(|_| {
                BrowserStateHandoffError::Unavailable(
                    "Failed to re-seal browser state for target engine.".into(),
                )
            });
        }
        Ok(envelope)
    }
}

pub(crate) fn generate_state_handle() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(4 + 32);
    out.push_str("bsh_");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub(crate) fn generate_consent_id() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 12];
    rand::rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(4 + 24);
    out.push_str("bsc_");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Validates and canonicalizes consent registration parameters into a [StateHandoffConsent].
#[allow(clippy::too_many_arguments)] // reason: mirrors StateHandoffConsent fields directly without an intermediate wrapper struct
pub(crate) fn build_state_handoff_consent(
    thread_key: &str,
    op: StateHandoffOp,
    origins: &[String],
    include_cookies: bool,
    include_storage: bool,
    ttl_ms: u64,
    consent_id: Option<&str>,
    now_ms: i64,
) -> Result<StateHandoffConsent, BrowserStateHandoffError> {
    if origins.is_empty() || (!include_cookies && !include_storage) {
        return Err(BrowserStateHandoffError::ConsentRequired(
            "At least one valid http(s) origin and cookies or storage scope are required.".into(),
        ));
    }
    if ttl_ms == 0 || ttl_ms > MAX_STATE_HANDOFF_TTL_MS {
        return Err(BrowserStateHandoffError::InvalidParams(format!(
            "ttlMs must be between 1 and {MAX_STATE_HANDOFF_TTL_MS}."
        )));
    }
    let mut canonical = BTreeSet::new();
    for raw in origins {
        let trimmed = raw.trim();
        let Ok(parsed) = url::Url::parse(trimmed) else {
            return Err(BrowserStateHandoffError::InvalidParams(
                "Every origin must be a valid https:// or loopback http:// origin.".into(),
            ));
        };
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(BrowserStateHandoffError::InvalidParams(
                "Origins must not contain embedded credentials.".into(),
            ));
        }
        let Some(norm) = normalize_secret_origin(trimmed) else {
            return Err(BrowserStateHandoffError::InvalidParams(
                "Every origin must be a valid https:// or loopback http:// origin.".into(),
            ));
        };
        canonical.insert(norm);
    }
    let id = match consent_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if raw.len() <= 128 && !raw.chars().any(char::is_control) => raw.to_owned(),
        Some(_) => {
            return Err(BrowserStateHandoffError::InvalidParams(
                "consentId must be 1..=128 characters without control characters.".into(),
            ));
        }
        None => generate_consent_id(),
    };
    let expires_at_ms = now_ms.saturating_add(i64::try_from(ttl_ms).unwrap_or(i64::MAX));
    Ok(StateHandoffConsent {
        consent_id: id,
        thread_id: thread_key.to_owned(),
        op,
        allowed_origins: canonical,
        include_cookies,
        include_storage,
        expires_at_ms,
    })
}
