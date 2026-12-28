//! Consent-gated, origin-scoped, AEAD-encrypted browser state handoff (`browser.export_state`
//! and `browser.import_state`).
//!
//! Security invariants:
//! - Requires an explicit, unexpired [StateHandoffConsent] scoping the exact allowed origins.
//! - Captures and restores cookies and origin storage (`localStorage`, `sessionStorage`) ONLY for
//!   consented origins that also pass live browser policy and [super::origin_grants::OriginGrantTable].
//! - Seals payloads in-transit with AES-256-GCM ([goat2_host_secrets::state_seal]) bound to
//!   `(session_id, sorted_consented_origins)`.
//! - Zero plaintext cookie or storage values appear in receipts, logs, artifacts, or events.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use goat2_host_secrets::requests::normalize_secret_origin;
use goat2_host_secrets::state_seal::{
    BrowserCookieRecord, BrowserStatePayload, OriginStorageRecords, SealedBrowserStateEnvelope,
    StateSealKey, open_browser_state, seal_browser_state,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;

use super::outcome::{dispatched_ok, lost_channel, ok_value, refused};
use super::tab::TabHandle;

/// Awaits revocation of ANY origin in `watchers`. Resolves immediately if any watcher is already
/// revoked or becomes revoked mid-operation.
async fn wait_any_origin_revoked(watchers: &mut [super::origin_grants::OriginRevocationWatcher]) {
    if watchers.is_empty() {
        std::future::pending::<()>().await;
        return;
    }
    let mut futs: Vec<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>>> =
        watchers
            .iter_mut()
            .map(|w| {
                Box::pin(w.wait_revoked())
                    as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>>
            })
            .collect();
    std::future::poll_fn(|cx| {
        for fut in &mut futs {
            if fut.as_mut().poll(cx).is_ready() {
                return std::task::Poll::Ready(());
            }
        }
        std::task::Poll::Pending
    })
    .await;
}

/// Refusal code when browser state export/import lacks valid host-issued consent.
pub const STATE_HANDOFF_CONSENT_REQUIRED_CODE: &str = "state_handoff_consent_required";

/// Operation authorized by a [StateHandoffConsent].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateHandoffOp {
    Export,
    Import,
}

/// Explicit host-issued consent record authorizing origin-scoped browser state handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateHandoffConsent {
    pub consent_id: String,
    pub thread_id: String,
    pub op: StateHandoffOp,
    pub allowed_origins: BTreeSet<String>,
    pub include_cookies: bool,
    pub include_storage: bool,
    pub expires_at_ms: i64,
}

/// Trusted host-owned registry of explicit browser state handoff approvals.
/// Callers can never forge consent in request JSON; every export/import resolves `consentId`
/// against this registry and fails closed if missing, mismatched, revoked, or expired.
#[derive(Clone, Default)]
pub struct StateHandoffConsentRegistry {
    approvals: Arc<Mutex<HashMap<String, StateHandoffConsent>>>,
}

impl std::fmt::Debug for StateHandoffConsentRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.approvals.lock().map_or(0, |m| m.len());
        f.debug_struct("StateHandoffConsentRegistry")
            .field("active_approvals", &count)
            .finish()
    }
}

const MAX_STATE_HANDOFF_APPROVALS: usize = 256;

impl StateHandoffConsentRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a validated host-issued approval. Rejects invalid or already-expired consents.
    pub fn register(
        &self,
        consent: StateHandoffConsent,
        now_ms: i64,
    ) -> Result<StateHandoffConsent, StateHandoffError> {
        let canonical = consent.validate_at(now_ms)?;
        let stored = StateHandoffConsent {
            consent_id: consent.consent_id.trim().to_owned(),
            thread_id: consent.thread_id.trim().to_owned(),
            op: consent.op,
            allowed_origins: canonical,
            include_cookies: consent.include_cookies,
            include_storage: consent.include_storage,
            expires_at_ms: consent.expires_at_ms,
        };
        let mut guard = self.approvals.lock().unwrap_or_else(|p| p.into_inner());
        guard.retain(|_, existing| existing.expires_at_ms > now_ms);
        if guard.len() >= MAX_STATE_HANDOFF_APPROVALS
            && let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, c)| c.expires_at_ms)
                .map(|(k, _)| k.clone())
        {
            guard.remove(&oldest);
        }
        guard.insert(stored.consent_id.clone(), stored.clone());
        Ok(stored)
    }

    /// Revokes a registered consent by ID immediately.
    pub fn revoke(&self, consent_id: &str) -> bool {
        self.approvals
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(consent_id.trim())
            .is_some()
    }

    /// Resolves and verifies a host-issued consent bound to `(consent_id, thread_id, op, now_ms)`.
    pub fn verify(
        &self,
        consent_id: &str,
        thread_id: &str,
        op: StateHandoffOp,
        now_ms: i64,
    ) -> Result<(StateHandoffConsent, BTreeSet<String>), StateHandoffError> {
        let id = consent_id.trim();
        if id.is_empty() {
            return Err(StateHandoffError::ConsentRequired);
        }
        let mut guard = self.approvals.lock().unwrap_or_else(|p| p.into_inner());
        let Some(consent) = guard.get(id).cloned() else {
            return Err(StateHandoffError::ConsentRequired);
        };
        if consent.thread_id != thread_id || consent.op != op {
            return Err(StateHandoffError::ConsentRequired);
        }
        let allowed = match consent.validate_at(now_ms) {
            Ok(allowed) => allowed,
            Err(StateHandoffError::ConsentExpired) => {
                guard.remove(id);
                return Err(StateHandoffError::ConsentExpired);
            }
            Err(err) => return Err(err),
        };
        Ok((consent, allowed))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum StateHandoffError {
    #[error(
        "Explicit consent with at least one valid origin is required for browser state handoff."
    )]
    ConsentRequired,
    #[error("Browser state handoff consent has expired.")]
    ConsentExpired,
    #[error("Requested origin is outside the consented origins.")]
    OriginNotConsented,
    #[error("Browser state handoff failed cryptographic sealing or authentication.")]
    SealFailed,
}

impl StateHandoffError {
    pub fn wire_code(self) -> &'static str {
        match self {
            Self::ConsentRequired | Self::ConsentExpired | Self::OriginNotConsented => {
                STATE_HANDOFF_CONSENT_REQUIRED_CODE
            }
            Self::SealFailed => "params_not_allowed",
        }
    }
}

impl StateHandoffConsent {
    /// Validates consent structure, canonical origins, and expiry at `now_ms`.
    pub fn validate_at(&self, now_ms: i64) -> Result<BTreeSet<String>, StateHandoffError> {
        if self.consent_id.trim().is_empty()
            || self.thread_id.trim().is_empty()
            || self.allowed_origins.is_empty()
            || (!self.include_cookies && !self.include_storage)
        {
            return Err(StateHandoffError::ConsentRequired);
        }
        if now_ms >= self.expires_at_ms {
            return Err(StateHandoffError::ConsentExpired);
        }
        let mut canonical = BTreeSet::new();
        for origin in &self.allowed_origins {
            let Some(norm) = normalize_secret_origin(origin) else {
                return Err(StateHandoffError::ConsentRequired);
            };
            canonical.insert(norm);
        }
        Ok(canonical)
    }
}

/// Deterministic non-secret receipt returned by `browser.import_state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateHandoffReceipt {
    pub ok: bool,
    pub applied_cookies: u64,
    pub deleted_cookies: u64,
    pub applied_storage: u64,
    pub navigated_url: Option<String>,
}

/// Non-secret export result wrapping the AEAD-sealed envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateExportReceipt {
    pub ok: bool,
    pub sealed_state: SealedBrowserStateEnvelope,
    pub origin_count: u64,
    pub cookie_count: u64,
    pub storage_entry_count: u64,
}

/// Checks whether a cookie's domain attribute belongs to any consented origin.
/// Matches exact host or a consented host within a leading-dot domain cookie scope
/// (never matches unrelated domains or wider parent domains of non-consented sites).
pub fn cookie_matches_consented_origins(
    cookie: &BrowserCookieRecord,
    consented_origins: &BTreeSet<String>,
) -> bool {
    let raw_domain = cookie.domain.trim().to_ascii_lowercase();
    if raw_domain.is_empty() {
        return false;
    }
    let is_domain_cookie = raw_domain.starts_with('.');
    let domain_host = raw_domain.trim_start_matches('.').trim_end_matches('.');
    if domain_host.is_empty() {
        return false;
    }
    consented_origins.iter().any(|origin| {
        let Ok(parsed) = url::Url::parse(origin) else {
            return false;
        };
        if cookie.secure && parsed.scheme() != "https" {
            return false;
        }
        let Some(host) = parsed.host_str().map(|h| h.to_ascii_lowercase()) else {
            return false;
        };
        let host = host.trim_end_matches('.');
        if host == domain_host {
            return true;
        }
        if is_domain_cookie && host.ends_with(&format!(".{domain_host}")) {
            return true;
        }
        false
    })
}

/// Filters cookies strictly to those matching `consented_origins`.
pub fn filter_cookies_for_consented_origins(
    cookies: &[BrowserCookieRecord],
    consented_origins: &BTreeSet<String>,
) -> Vec<BrowserCookieRecord> {
    cookies
        .iter()
        .filter(|cookie| cookie_matches_consented_origins(cookie, consented_origins))
        .cloned()
        .collect()
}

/// Filters origin storage records strictly to canonical origins present in `consented_origins`.
pub fn filter_storage_for_consented_origins(
    storage: &[OriginStorageRecords],
    consented_origins: &BTreeSet<String>,
) -> Vec<OriginStorageRecords> {
    storage
        .iter()
        .filter(|entry| {
            normalize_secret_origin(&entry.origin)
                .is_some_and(|origin| consented_origins.contains(&origin))
        })
        .cloned()
        .collect()
}

/// Isolated-world storage reader verified against `expectedOrigin`.
const READ_ORIGIN_STORAGE_FN: &str = r#"(function(expectedOrigin) {
  try {
    if (!window || window.origin === "null" || window.origin !== expectedOrigin) return null;
    var read = function(store) {
      var out = [];
      if (!store) return out;
      for (var i = 0; i < store.length; i += 1) {
        var k = store.key(i);
        if (k !== null) out.push([String(k), String(store.getItem(k) || "")]);
      }
      return out;
    };
    return {
      origin: window.origin,
      localStorage: read(window.localStorage),
      sessionStorage: read(window.sessionStorage)
    };
  } catch (_) {
    return null;
  }
})"#;

/// Isolated-world storage writer verified against `expectedOrigin`.
const APPLY_ORIGIN_STORAGE_FN: &str = r#"(function(expectedOrigin, localEntries, sessionEntries) {
  try {
    if (!window || window.origin === "null" || window.origin !== expectedOrigin) return -1;
    var count = 0;
    if (Array.isArray(localEntries) && window.localStorage) {
      for (var i = 0; i < localEntries.length; i += 1) {
        window.localStorage.setItem(String(localEntries[i][0]), String(localEntries[i][1]));
        count += 1;
      }
    }
    if (Array.isArray(sessionEntries) && window.sessionStorage) {
      for (var j = 0; j < sessionEntries.length; j += 1) {
        window.sessionStorage.setItem(String(sessionEntries[j][0]), String(sessionEntries[j][1]));
        count += 1;
      }
    }
    return count;
  } catch (_) {
    return -1;
  }
})"#;

fn parse_cdp_cookies(raw: &Value) -> Vec<BrowserCookieRecord> {
    let Some(list) = raw.get("cookies").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            Some(BrowserCookieRecord {
                name: item.get("name")?.as_str()?.to_owned(),
                value: item.get("value")?.as_str()?.to_owned(),
                domain: item.get("domain")?.as_str()?.to_owned(),
                path: item
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("/")
                    .to_owned(),
                secure: item.get("secure").and_then(Value::as_bool).unwrap_or(false),
                http_only: item
                    .get("httpOnly")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                same_site: item
                    .get("sameSite")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                expires: item.get("expires").and_then(Value::as_f64),
            })
        })
        .collect()
}

fn resolve_trusted_consent(
    handle: &TabHandle,
    request: &Map<String, Value>,
    op: StateHandoffOp,
) -> Result<
    (
        String,
        StateHandoffConsent,
        BTreeSet<String>,
        Arc<StateSealKey>,
    ),
    Value,
> {
    let Some(thread) = handle.with_tab(|t| t.thread_key.clone()) else {
        return Err(refused("tab_closed"));
    };
    let Some(seal_key) = handle.browser.state_seal_key.clone() else {
        return Err(refused("unavailable"));
    };
    let consent_id = request
        .get("consentId")
        .and_then(Value::as_str)
        .or_else(|| {
            request
                .get("consent")
                .and_then(|c| c.get("consentId"))
                .and_then(Value::as_str)
        })
        .unwrap_or_default();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let (consent, allowed) = handle
        .browser
        .state_consents
        .verify(consent_id, &thread, op, now_ms)
        .map_err(|err| refused(err.wire_code()))?;

    let grant_session = handle.browser.grant_session_for(&thread);
    let policy = (handle.browser.policy)();
    for origin in &allowed {
        if policy.refusal(origin).is_some() {
            return Err(refused("blocked_host"));
        }
        if let Err(err) = handle
            .browser
            .origin_grants
            .check_origin(grant_session, origin)
        {
            return Err(refused(err.wire_code()));
        }
    }
    Ok((thread, consent, allowed, seal_key))
}

/// Handles `browser.export_state` / `export_state` over direct CDP.
pub(crate) async fn export_state(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let (thread, consent, allowed, seal_key) =
        match resolve_trusted_consent(handle, request, StateHandoffOp::Export) {
            Ok(parts) => parts,
            Err(refusal) => return refusal,
        };
    let grant_session = handle.browser.grant_session_for(&thread);
    let Some(tab_url) = handle.with_tab(|t| t.url.clone()) else {
        return refused("tab_closed");
    };
    let tab_origin = normalize_secret_origin(&tab_url);
    if let Some(ref origin) = tab_origin
        && let Err(err) = handle
            .browser
            .origin_grants
            .check_origin(grant_session, origin)
    {
        return refused(err.wire_code());
    }

    // Watch EVERY origin in `allowed` (not only the active tab's origin) through completion
    // so revoking any consented origin mid-read immediately aborts export before sealing.
    let mut origin_watchers: Vec<super::origin_grants::OriginRevocationWatcher> = allowed
        .iter()
        .map(|origin| {
            handle
                .browser
                .origin_grants
                .watch_origin(grant_session, origin)
        })
        .collect();

    let collect_fut = async {
        let mut cookies = Vec::new();
        if consent.include_cookies {
            let urls: Vec<String> = allowed.iter().cloned().collect();
            let Ok(raw_cookies) = handle
                .cdp("Network.getCookies", json!({"urls": urls}))
                .await
            else {
                return Err(refused("unavailable"));
            };
            cookies =
                filter_cookies_for_consented_origins(&parse_cdp_cookies(&raw_cookies), &allowed);
        }

        let mut storage = Vec::new();
        if consent.include_storage {
            // Storage must be captured faithfully for every consented origin; fail closed instead of
            // silently omitting unreadable or non-active origins while reporting `ok: true`.
            let Some(ref current_origin) = tab_origin else {
                return Err(refused("unavailable"));
            };
            if allowed.len() != 1 || !allowed.contains(current_origin) {
                return Err(refused("unavailable"));
            }
            let Ok(val) = handle
                .call_world(READ_ORIGIN_STORAGE_FN, &[json!(current_origin)])
                .await
            else {
                return Err(refused("unavailable"));
            };
            let Ok(record) = serde_json::from_value::<OriginStorageRecords>(val) else {
                return Err(refused("unavailable"));
            };
            if normalize_secret_origin(&record.origin).as_deref() != Some(current_origin.as_str()) {
                return Err(refused("unavailable"));
            }
            storage.push(record);
        }
        Ok((cookies, storage))
    };

    let (cookies, storage) = tokio::select! {
        biased;
        () = wait_any_origin_revoked(&mut origin_watchers) => {
            return refused(super::origin_grants::ORIGIN_GRANT_REVOKED_CODE);
        }
        collected = collect_fut => match collected {
            Ok(pair) => pair,
            Err(refusal) => return refusal,
        },
    };

    // Final post-collection check across EVERY consented origin before sealing or returning.
    for origin in &allowed {
        if let Err(err) = handle
            .browser
            .origin_grants
            .check_origin(grant_session, origin)
        {
            return refused(err.wire_code());
        }
    }

    let storage_entry_count: u64 = storage
        .iter()
        .map(|s| (s.local_storage.len() + s.session_storage.len()) as u64)
        .sum();
    let cookie_count = cookies.len() as u64;
    let payload = BrowserStatePayload { cookies, storage };
    let origins_vec: Vec<String> = allowed.into_iter().collect();
    let origin_count = origins_vec.len() as u64;
    let Ok(sealed_state) = seal_browser_state(&seal_key, &thread, &origins_vec, &payload) else {
        return refused("unavailable");
    };

    let receipt = StateExportReceipt {
        ok: true,
        sealed_state,
        origin_count,
        cookie_count,
        storage_entry_count,
    };
    match serde_json::to_value(receipt) {
        Ok(val) => ok_value(val, false),
        Err(_) => refused("unavailable"),
    }
}

/// Handles `browser.import_state` / `import_state` over direct CDP, returning the exact
/// deterministic receipt `{ ok, appliedCookies, deletedCookies, appliedStorage, navigatedUrl }`.
pub(crate) async fn import_state(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let (thread, consent, allowed, seal_key) =
        match resolve_trusted_consent(handle, request, StateHandoffOp::Import) {
            Ok(parts) => parts,
            Err(refusal) => return refusal,
        };
    let grant_session = handle.browser.grant_session_for(&thread);
    let Some(raw_sealed) = request.get("sealedState") else {
        return refused("params_not_allowed");
    };
    let Ok(envelope) = serde_json::from_value::<SealedBrowserStateEnvelope>(raw_sealed.clone())
    else {
        return refused("params_not_allowed");
    };
    let origins_vec: Vec<String> = allowed.iter().cloned().collect();
    let Ok(payload) = open_browser_state(&seal_key, &thread, &origins_vec, &envelope) else {
        return refused("params_not_allowed");
    };

    let target_nav_url = request
        .get("navigateUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let Some(ref nav_url) = target_nav_url {
        let Some(nav_origin) = normalize_secret_origin(nav_url) else {
            return refused("params_not_allowed");
        };
        if !allowed.contains(&nav_origin) {
            return refused(STATE_HANDOFF_CONSENT_REQUIRED_CODE);
        }
        if !super::egress::is_allowed_navigation_url(nav_url, handle.browser.egress) {
            return refused("params_not_allowed");
        }
        if (handle.browser.policy)().refusal(nav_url).is_some() {
            return refused("blocked_host");
        }
        if let Err(err) = handle
            .browser
            .origin_grants
            .check_origin(grant_session, nav_url)
        {
            return refused(err.wire_code());
        }
    }

    // Preflight storage target origin BEFORE applying any cookie or navigation mutation so
    // avoidable mismatches fail closed cleanly with nothing sent.
    let filtered_storage = if consent.include_storage {
        filter_storage_for_consented_origins(&payload.storage, &allowed)
    } else {
        Vec::new()
    };
    if !filtered_storage.is_empty() {
        let expected_storage_origin = if let Some(ref nav_url) = target_nav_url {
            normalize_secret_origin(nav_url)
        } else {
            handle
                .with_tab(|t| t.url.clone())
                .and_then(|u| normalize_secret_origin(&u))
        };
        let Some(ref expected_origin) = expected_storage_origin else {
            return refused("unavailable");
        };
        if filtered_storage.iter().any(|record| {
            normalize_secret_origin(&record.origin).as_deref() != Some(expected_origin.as_str())
        }) {
            return refused("unavailable");
        }
    }

    let mut mutated = false;
    let mut applied_cookies = 0u64;
    let mut deleted_cookies = 0u64;
    if consent.include_cookies {
        let filtered_cookies = filter_cookies_for_consented_origins(&payload.cookies, &allowed);
        let now_secs = (chrono::Utc::now().timestamp_millis() as f64) / 1000.0;
        for cookie in &filtered_cookies {
            let expired = cookie
                .expires
                .is_some_and(|exp| exp > 0.0 && exp <= now_secs);
            mutated = true;
            if expired {
                if handle
                    .cdp(
                        "Network.deleteCookies",
                        json!({
                            "name": cookie.name,
                            "domain": cookie.domain,
                            "path": cookie.path,
                        }),
                    )
                    .await
                    .is_err()
                {
                    return lost_channel();
                }
                deleted_cookies += 1;
                continue;
            }
            let mut params = json!({
                "name": cookie.name,
                "value": cookie.value,
                "domain": cookie.domain,
                "path": cookie.path,
                "secure": cookie.secure,
                "httpOnly": cookie.http_only,
            });
            if let Some(ref same_site) = cookie.same_site {
                params["sameSite"] = json!(same_site);
            }
            if let Some(expires) = cookie.expires {
                params["expires"] = json!(expires);
            }
            let set_ok = handle
                .cdp("Network.setCookie", params)
                .await
                .is_ok_and(|res| res.get("success").and_then(Value::as_bool) != Some(false));
            if !set_ok {
                return lost_channel();
            }
            applied_cookies += 1;
        }
    }

    let mut navigated_url = None;
    if let Some(ref nav_url) = target_nav_url {
        let mut nav_req = Map::new();
        nav_req.insert("url".into(), json!(nav_url));
        let nav_res = super::ops_nav::navigate(handle, &nav_req).await;
        if nav_res.get("kind").and_then(Value::as_str) != Some("ok") {
            // Once cookies were already mutated, NEVER report `refused` ("nothing sent").
            return if mutated { lost_channel() } else { nav_res };
        }
        mutated = true;
        navigated_url = Some(nav_url.clone());
    }

    let mut applied_storage = 0u64;
    if !filtered_storage.is_empty() {
        let Some(current_origin) = handle
            .with_tab(|t| t.url.clone())
            .and_then(|u| normalize_secret_origin(&u))
        else {
            return if mutated {
                lost_channel()
            } else {
                refused("unavailable")
            };
        };
        for record in &filtered_storage {
            if normalize_secret_origin(&record.origin).as_deref() != Some(current_origin.as_str()) {
                return if mutated {
                    lost_channel()
                } else {
                    refused("unavailable")
                };
            }
            mutated = true;
            let Ok(Value::Number(n)) = handle
                .call_world(
                    APPLY_ORIGIN_STORAGE_FN,
                    &[
                        json!(&current_origin),
                        json!(record.local_storage),
                        json!(record.session_storage),
                    ],
                )
                .await
            else {
                return lost_channel();
            };
            let Some(count) = n.as_u64() else {
                return lost_channel();
            };
            applied_storage += count;
        }
    }

    let receipt = StateHandoffReceipt {
        ok: true,
        applied_cookies,
        deleted_cookies,
        applied_storage,
        navigated_url,
    };
    match serde_json::to_value(receipt) {
        Ok(val) => dispatched_ok(&handle.request_id, Some(val)),
        Err(_) => refused("unavailable"),
    }
}

/// Seals a pre-collected [BrowserStatePayload] after consent & origin filtering (used by Chrome bridge
/// and unit tests).
pub fn seal_consented_state(
    key: &StateSealKey,
    session_id: &str,
    consent: &StateHandoffConsent,
    now_ms: i64,
    payload: &BrowserStatePayload,
) -> Result<StateExportReceipt, StateHandoffError> {
    let allowed = consent.validate_at(now_ms)?;
    let cookies = if consent.include_cookies {
        filter_cookies_for_consented_origins(&payload.cookies, &allowed)
    } else {
        Vec::new()
    };
    let storage = if consent.include_storage {
        filter_storage_for_consented_origins(&payload.storage, &allowed)
    } else {
        Vec::new()
    };
    let cookie_count = cookies.len() as u64;
    let storage_entry_count: u64 = storage
        .iter()
        .map(|s| (s.local_storage.len() + s.session_storage.len()) as u64)
        .sum();
    let origins_vec: Vec<String> = allowed.into_iter().collect();
    let origin_count = origins_vec.len() as u64;
    let filtered = BrowserStatePayload { cookies, storage };
    let sealed_state = seal_browser_state(key, session_id, &origins_vec, &filtered)
        .map_err(|_| StateHandoffError::SealFailed)?;
    Ok(StateExportReceipt {
        ok: true,
        sealed_state,
        origin_count,
        cookie_count,
        storage_entry_count,
    })
}

/// Opens and filters a sealed envelope against consent (used by Chrome bridge and unit tests).
pub fn open_consented_state(
    key: &StateSealKey,
    session_id: &str,
    consent: &StateHandoffConsent,
    now_ms: i64,
    envelope: &SealedBrowserStateEnvelope,
) -> Result<BrowserStatePayload, StateHandoffError> {
    let allowed = consent.validate_at(now_ms)?;
    let origins_vec: Vec<String> = allowed.iter().cloned().collect();
    let opened = open_browser_state(key, session_id, &origins_vec, envelope)
        .map_err(|_| StateHandoffError::SealFailed)?;
    Ok(BrowserStatePayload {
        cookies: if consent.include_cookies {
            filter_cookies_for_consented_origins(&opened.cookies, &allowed)
        } else {
            Vec::new()
        },
        storage: if consent.include_storage {
            filter_storage_for_consented_origins(&opened.storage, &allowed)
        } else {
            Vec::new()
        },
    })
}
