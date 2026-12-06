//! Single-use, short-TTL WebSocket upgrade ticket store and `POST /auth/ws-ticket` endpoint.
//!
//! Browsers cannot send custom `Authorization` headers on WebSocket upgrade requests. Instead of
//! placing a long-lived bearer token into WebSocket query strings, callers exchange their bearer
//! token at `POST /auth/ws-ticket` for a 256-bit single-use ticket valid for a short window
//! (default 30 seconds). Tickets are stored only as keyed HMAC-SHA256 digests so raw ticket
//! material never resides in memory after issuance.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::State;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_MAX_AGE, AUTHORIZATION, CACHE_CONTROL, ORIGIN, PRAGMA, VARY,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// HTTP route path for minting single-use WebSocket upgrade tickets.
pub const WS_TICKET_PATH: &str = "/auth/ws-ticket";

/// Default monotonic lifetime for a minted WebSocket ticket.
pub const DEFAULT_WS_TICKET_TTL: Duration = Duration::from_secs(30);

/// Hard upper bound on WebSocket ticket TTL.
pub const MAX_WS_TICKET_TTL: Duration = Duration::from_secs(60);

/// Default upper bound on concurrently pending unconsumed tickets.
pub const DEFAULT_MAX_PENDING_TICKETS: usize = 1024;

/// Raw CSPRNG entropy in bytes for each ticket (256 bits).
pub const WS_TICKET_ENTROPY_BYTES: usize = 32;

/// Exact encoded length of 32 bytes in unpadded base64url (`ceil(32 * 4 / 3) == 43`).
const WS_TICKET_ENCODED_LEN: usize = 43;

/// Domain separation prefix mixed into the per-store keyed HMAC-SHA256 digest.
const WS_TICKET_HMAC_DOMAIN: &[u8] = b"goat2-ws-ticket-v1:";

/// Authenticated principal metadata bound to a single-use WebSocket ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WsTicketPrincipal {
    pub subject: String,
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

impl WsTicketPrincipal {
    /// Default principal for UI WebSocket connections.
    pub fn ui() -> Self {
        Self {
            subject: "ui".to_owned(),
            scope: "ws".to_owned(),
            origin: None,
        }
    }

    /// Create a principal with an explicit subject and scope.
    pub fn new(subject: impl Into<String>, scope: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            scope: scope.into(),
            origin: None,
        }
    }

    /// Bind this ticket to a specific canonical origin.
    pub fn with_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = Some(origin.into());
        self
    }
}

/// Response payload returned by [`WsTicketStore::mint`] and `POST /auth/ws-ticket`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MintedWsTicket {
    pub ticket: String,
    pub expires_in_secs: u64,
    pub expires_at_ms: u64,
}

impl fmt::Debug for MintedWsTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MintedWsTicket")
            .field("ticket", &"<redacted>")
            .field("expires_in_secs", &self.expires_in_secs)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// Errors returned by [`WsTicketStore`] operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WsTicketError {
    #[error("invalid ws ticket store configuration: {0}")]
    InvalidConfig(&'static str),
    #[error("pending ws ticket capacity exceeded")]
    CapacityExceeded,
    #[error("malformed ws ticket")]
    MalformedTicket,
    #[error("invalid or already consumed ws ticket")]
    InvalidOrConsumed,
    #[error("ws ticket has expired")]
    Expired,
    #[error("ws ticket origin mismatch")]
    OriginMismatch,
}

struct TicketRecord {
    digest: [u8; 32],
    principal: WsTicketPrincipal,
    #[allow(dead_code)]
    issued_at: Instant,
    expires_at: Instant,
}

struct WsTicketStoreInner {
    hmac_key: [u8; 32],
    ttl: Duration,
    max_tickets: usize,
    tickets: Mutex<HashMap<[u8; 32], TicketRecord>>,
}

/// Thread-safe, bounded, single-use WebSocket ticket store.
///
/// Raw tickets are never stored in memory: every lookup indexes and verifies a keyed HMAC-SHA256
/// digest computed with an ephemeral per-store 256-bit key.
#[derive(Clone)]
pub struct WsTicketStore {
    inner: Arc<WsTicketStoreInner>,
}

impl fmt::Debug for WsTicketStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WsTicketStore")
            .field("ttl", &self.inner.ttl)
            .field("max_tickets", &self.inner.max_tickets)
            .finish()
    }
}

impl Default for WsTicketStore {
    fn default() -> Self {
        Self::new(DEFAULT_WS_TICKET_TTL, DEFAULT_MAX_PENDING_TICKETS)
            .expect("default ws ticket store limits are valid")
    }
}

impl WsTicketStore {
    /// Construct a new store with validated `ttl` (`0 < ttl <= MAX_WS_TICKET_TTL`) and
    /// `max_tickets` (`>= 1`).
    pub fn new(ttl: Duration, max_tickets: usize) -> Result<Self, WsTicketError> {
        if ttl.is_zero() || ttl > MAX_WS_TICKET_TTL {
            return Err(WsTicketError::InvalidConfig(
                "ttl must be > 0 and <= MAX_WS_TICKET_TTL",
            ));
        }
        if max_tickets == 0 {
            return Err(WsTicketError::InvalidConfig("max_tickets must be >= 1"));
        }
        let mut hmac_key = [0u8; 32];
        rand::rng().fill_bytes(&mut hmac_key);
        Ok(Self {
            inner: Arc::new(WsTicketStoreInner {
                hmac_key,
                ttl,
                max_tickets,
                tickets: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// Configured ticket TTL.
    pub fn ttl(&self) -> Duration {
        self.inner.ttl
    }

    /// Configured maximum number of pending unconsumed tickets.
    pub fn max_tickets(&self) -> usize {
        self.inner.max_tickets
    }

    /// Mint a new single-use 256-bit ticket at `Instant::now()`.
    pub fn mint(&self, principal: WsTicketPrincipal) -> Result<MintedWsTicket, WsTicketError> {
        self.mint_at(principal, Instant::now())
    }

    /// Mint a new single-use 256-bit ticket at an explicit monotonic instant `now`.
    pub fn mint_at(
        &self,
        principal: WsTicketPrincipal,
        now: Instant,
    ) -> Result<MintedWsTicket, WsTicketError> {
        let mut tickets = self
            .inner
            .tickets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        tickets.retain(|_, record| now <= record.expires_at);

        if tickets.len() >= self.inner.max_tickets {
            return Err(WsTicketError::CapacityExceeded);
        }

        let mut entropy = [0u8; WS_TICKET_ENTROPY_BYTES];
        rand::rng().fill_bytes(&mut entropy);
        let raw_ticket = URL_SAFE_NO_PAD.encode(entropy);
        debug_assert_eq!(raw_ticket.len(), WS_TICKET_ENCODED_LEN);

        let digest = self.compute_digest(raw_ticket.as_bytes());
        let expires_at = now + self.inner.ttl;
        tickets.insert(
            digest,
            TicketRecord {
                digest,
                principal,
                issued_at: now,
                expires_at,
            },
        );

        let expires_at_ms = SystemTime::now()
            .checked_add(self.inner.ttl)
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64);

        Ok(MintedWsTicket {
            ticket: raw_ticket,
            expires_in_secs: self.inner.ttl.as_secs(),
            expires_at_ms,
        })
    }

    /// Atomically validate and consume `raw_ticket` at `Instant::now()`.
    pub fn consume(&self, raw_ticket: &str) -> Result<WsTicketPrincipal, WsTicketError> {
        self.consume_at(raw_ticket, Instant::now())
    }

    /// Atomically validate and consume `raw_ticket` at an explicit monotonic instant `now`.
    pub fn consume_at(
        &self,
        raw_ticket: &str,
        now: Instant,
    ) -> Result<WsTicketPrincipal, WsTicketError> {
        validate_ticket_syntax(raw_ticket)?;
        let candidate_digest = self.compute_digest(raw_ticket.as_bytes());

        let record = {
            let mut tickets = self
                .inner
                .tickets
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            tickets.remove(&candidate_digest)
        };

        let Some(record) = record else {
            return Err(WsTicketError::InvalidOrConsumed);
        };

        if !crate::http_guard::constant_time_eq(&record.digest, &candidate_digest) {
            return Err(WsTicketError::InvalidOrConsumed);
        }

        if now > record.expires_at {
            return Err(WsTicketError::Expired);
        }

        Ok(record.principal)
    }

    /// Consume `raw_ticket` and enforce origin binding when the ticket carries an expected origin.
    pub fn consume_for_origin(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
    ) -> Result<WsTicketPrincipal, WsTicketError> {
        self.consume_for_origin_at(raw_ticket, presented_origin, Instant::now())
    }

    /// Deterministic variant of [`Self::consume_for_origin`].
    pub fn consume_for_origin_at(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
        now: Instant,
    ) -> Result<WsTicketPrincipal, WsTicketError> {
        let principal = self.consume_at(raw_ticket, now)?;
        if let Some(expected_origin) = &principal.origin {
            let normalized_presented = presented_origin.and_then(normalize_origin);
            let matches = normalized_presented.as_deref().is_some_and(|actual| {
                crate::http_guard::constant_time_eq(expected_origin.as_bytes(), actual.as_bytes())
            });
            if !matches {
                return Err(WsTicketError::OriginMismatch);
            }
        }
        Ok(principal)
    }

    /// Number of non-expired tickets currently held at `Instant::now()`.
    pub fn pending_count(&self) -> usize {
        self.pending_count_at(Instant::now())
    }

    /// Number of non-expired tickets currently held at `now`.
    pub fn pending_count_at(&self, now: Instant) -> usize {
        let tickets = self
            .inner
            .tickets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        tickets.values().filter(|r| now <= r.expires_at).count()
    }

    fn compute_digest(&self, raw_ticket: &[u8]) -> [u8; 32] {
        let mut mac =
            HmacSha256::new_from_slice(&self.inner.hmac_key).expect("HMAC accepts 32-byte key");
        mac.update(WS_TICKET_HMAC_DOMAIN);
        mac.update(raw_ticket);
        mac.finalize().into_bytes().into()
    }
}

fn validate_ticket_syntax(raw_ticket: &str) -> Result<(), WsTicketError> {
    if raw_ticket.len() != WS_TICKET_ENCODED_LEN {
        return Err(WsTicketError::MalformedTicket);
    }
    if !raw_ticket
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(WsTicketError::MalformedTicket);
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(raw_ticket)
        .map_err(|_| WsTicketError::MalformedTicket)?;
    if decoded.len() != WS_TICKET_ENTROPY_BYTES {
        return Err(WsTicketError::MalformedTicket);
    }
    Ok(())
}

fn normalize_origin(raw: &str) -> Option<String> {
    crate::http_guard::parse_canonical_origin(raw).ok()
}

#[derive(Clone)]
struct TicketRouteState {
    ui_token: Arc<str>,
    store: WsTicketStore,
    guard: crate::http_guard::HttpGuard,
}

/// Build the Axum router serving `POST /auth/ws-ticket` and CORS preflight `OPTIONS /auth/ws-ticket`
/// using the default server [`crate::http_guard::HttpGuard`] origin allowlist (desktop renderer
/// schemes plus debug dev origins).
///
/// Requires `Authorization: Bearer <ui_token>` on `POST` verified in constant time (never accepts
/// query-string tokens for minting). `OPTIONS` preflight does not require `Authorization` and
/// returns `204 No Content` with explicit allowlisted-origin CORS headers (never `*`, never
/// reflecting non-allowlisted origins even when mounted standalone). Every response sets
/// `Cache-Control: no-store` and `Vary: Origin`.
pub fn router(ui_token: String, store: WsTicketStore) -> Router {
    router_with_guard(
        ui_token,
        store,
        crate::http_guard::HttpGuard::new(crate::http_guard::HttpGuardConfig::for_server(None)),
    )
}

/// Build the Axum router serving `POST /auth/ws-ticket` and `OPTIONS /auth/ws-ticket` backed by an
/// explicit [`crate::http_guard::HttpGuard`] origin allowlist (including bound-port loopback and
/// custom dev/test origins).
pub fn router_with_guard(
    ui_token: String,
    store: WsTicketStore,
    guard: crate::http_guard::HttpGuard,
) -> Router {
    let state = TicketRouteState {
        ui_token: Arc::from(ui_token),
        store,
        guard,
    };
    Router::new()
        .route(
            WS_TICKET_PATH,
            post(mint_ws_ticket).options(preflight_ws_ticket),
        )
        .with_state(state)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OriginRejection {
    Invalid,
    NotAllowed,
}

fn extract_allowed_origin(
    guard: &crate::http_guard::HttpGuard,
    headers: &HeaderMap,
) -> Result<Option<String>, OriginRejection> {
    let mut origins = headers.get_all(ORIGIN).iter();
    let Some(raw_origin) = origins.next() else {
        return Ok(None);
    };
    if origins.next().is_some() {
        return Err(OriginRejection::Invalid);
    }
    let canonical = raw_origin
        .to_str()
        .ok()
        .and_then(normalize_origin)
        .ok_or(OriginRejection::Invalid)?;
    if guard.allowed_origin_header(headers).is_none() {
        return Err(OriginRejection::NotAllowed);
    }
    Ok(Some(canonical))
}

fn attach_no_store_headers(headers: &mut HeaderMap) {
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
}

fn attach_cors_headers(
    headers: &mut HeaderMap,
    validated_origin: Option<&str>,
    include_max_age: bool,
) {
    headers.insert(VARY, HeaderValue::from_static("Origin"));
    if let Some(origin) = validated_origin
        && let Ok(val) = HeaderValue::from_str(origin)
    {
        headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, val);
        headers.insert(
            ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("POST, OPTIONS"),
        );
        headers.insert(
            ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Authorization, Content-Type"),
        );
        if include_max_age {
            headers.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
        }
    }
}

async fn preflight_ws_ticket(
    State(state): State<TicketRouteState>,
    headers: HeaderMap,
) -> Response {
    let origin = match extract_allowed_origin(&state.guard, &headers) {
        Ok(origin) => origin,
        Err(OriginRejection::Invalid) => {
            return no_store_json(
                StatusCode::FORBIDDEN,
                json!({ "error": "invalid_origin" }),
                None,
            );
        }
        Err(OriginRejection::NotAllowed) => {
            return no_store_json(
                StatusCode::FORBIDDEN,
                json!({ "error": "origin_not_allowed" }),
                None,
            );
        }
    };
    let mut response = StatusCode::NO_CONTENT.into_response();
    attach_no_store_headers(response.headers_mut());
    attach_cors_headers(response.headers_mut(), origin.as_deref(), true);
    response
}

async fn mint_ws_ticket(State(state): State<TicketRouteState>, headers: HeaderMap) -> Response {
    let origin_res = extract_allowed_origin(&state.guard, &headers);
    let valid_origin = origin_res.as_ref().ok().and_then(|o| o.as_deref());

    let presented = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));

    let authorized = !state.ui_token.is_empty()
        && presented.is_some_and(|token| {
            !token.is_empty()
                && crate::http_guard::constant_time_eq(token.as_bytes(), state.ui_token.as_bytes())
        });

    if !authorized {
        return no_store_json(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "unauthorized" }),
            valid_origin,
        );
    }

    let origin = match origin_res {
        Ok(origin) => origin,
        Err(OriginRejection::Invalid) => {
            return no_store_json(
                StatusCode::UNAUTHORIZED,
                json!({ "error": "invalid_origin" }),
                None,
            );
        }
        Err(OriginRejection::NotAllowed) => {
            return no_store_json(
                StatusCode::FORBIDDEN,
                json!({ "error": "origin_not_allowed" }),
                None,
            );
        }
    };

    let mut principal = WsTicketPrincipal::ui();
    if let Some(canonical) = origin.clone() {
        principal = principal.with_origin(canonical);
    }

    match state.store.mint(principal) {
        Ok(minted) => no_store_json(StatusCode::OK, json!(minted), origin.as_deref()),
        Err(WsTicketError::CapacityExceeded) => no_store_json(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "error": "ticket_capacity_exceeded" }),
            origin.as_deref(),
        ),
        Err(_) => no_store_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "ticket_mint_failed" }),
            origin.as_deref(),
        ),
    }
}

fn no_store_json(
    status: StatusCode,
    body: serde_json::Value,
    validated_origin: Option<&str>,
) -> Response {
    let mut response = (status, axum::Json(body)).into_response();
    attach_no_store_headers(response.headers_mut());
    attach_cors_headers(response.headers_mut(), validated_origin, false);
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn store_rejects_invalid_config() {
        assert_eq!(
            WsTicketStore::new(Duration::ZERO, 10).unwrap_err(),
            WsTicketError::InvalidConfig("ttl must be > 0 and <= MAX_WS_TICKET_TTL")
        );
        assert_eq!(
            WsTicketStore::new(MAX_WS_TICKET_TTL + Duration::from_secs(1), 10).unwrap_err(),
            WsTicketError::InvalidConfig("ttl must be > 0 and <= MAX_WS_TICKET_TTL")
        );
        assert_eq!(
            WsTicketStore::new(Duration::from_secs(10), 0).unwrap_err(),
            WsTicketError::InvalidConfig("max_tickets must be >= 1")
        );
    }

    #[test]
    fn mint_consume_and_immediate_replay_rejection() {
        let store = WsTicketStore::default();
        let t0 = Instant::now();
        let minted = store
            .mint_at(WsTicketPrincipal::new("ui-client", "ws"), t0)
            .unwrap();

        assert_eq!(minted.ticket.len(), WS_TICKET_ENCODED_LEN);
        assert_eq!(minted.expires_in_secs, DEFAULT_WS_TICKET_TTL.as_secs());
        assert!(minted.expires_at_ms > 0);
        // Debug redacts ticket material.
        assert!(!format!("{minted:?}").contains(&minted.ticket));

        // Raw ticket is never stored verbatim; only its keyed digest is in the map.
        {
            let map = store.inner.tickets.lock().unwrap();
            assert_eq!(map.len(), 1);
            let stored_key = *map.keys().next().unwrap();
            assert_ne!(stored_key.as_slice(), &minted.ticket.as_bytes()[..32]);
        }

        // First consume succeeds.
        let principal = store
            .consume_at(&minted.ticket, t0 + Duration::from_secs(5))
            .unwrap();
        assert_eq!(principal.subject, "ui-client");
        assert_eq!(principal.scope, "ws");

        // Second consume immediately fails (single-use).
        assert_eq!(
            store
                .consume_at(&minted.ticket, t0 + Duration::from_secs(5))
                .unwrap_err(),
            WsTicketError::InvalidOrConsumed
        );
    }

    #[test]
    fn deterministic_expiry_is_strict() {
        let store = WsTicketStore::new(Duration::from_secs(30), 16).unwrap();
        let t0 = Instant::now();

        let exact = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();
        // Exact boundary (now == expires_at) is accepted.
        assert!(
            store
                .consume_at(&exact.ticket, t0 + Duration::from_secs(30))
                .is_ok()
        );

        let expired = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();
        // 1 millisecond past expires_at is rejected as expired and consumed.
        assert_eq!(
            store
                .consume_at(
                    &expired.ticket,
                    t0 + Duration::from_secs(30) + Duration::from_millis(1)
                )
                .unwrap_err(),
            WsTicketError::Expired
        );
        // Retrying even at an earlier time sees InvalidOrConsumed because entry was removed.
        assert_eq!(
            store.consume_at(&expired.ticket, t0).unwrap_err(),
            WsTicketError::InvalidOrConsumed
        );
    }

    #[test]
    fn malformed_and_mismatched_tickets_are_rejected() {
        let store = WsTicketStore::default();
        let t0 = Instant::now();
        let minted = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();

        assert_eq!(
            store.consume_at("", t0).unwrap_err(),
            WsTicketError::MalformedTicket
        );
        assert_eq!(
            store.consume_at("short", t0).unwrap_err(),
            WsTicketError::MalformedTicket
        );
        assert_eq!(
            store.consume_at(&"a".repeat(128), t0).unwrap_err(),
            WsTicketError::MalformedTicket
        );
        assert_eq!(
            store
                .consume_at(&format!("{}!", &minted.ticket[..42]), t0)
                .unwrap_err(),
            WsTicketError::MalformedTicket
        );

        // Well-formed but different 43-char ticket returns InvalidOrConsumed.
        let mut altered = minted.ticket.clone().into_bytes();
        altered[0] = if altered[0] == b'A' { b'B' } else { b'A' };
        let altered = String::from_utf8(altered).unwrap();
        assert_eq!(
            store.consume_at(&altered, t0).unwrap_err(),
            WsTicketError::InvalidOrConsumed
        );
        // Original ticket is still valid until actually consumed.
        assert!(store.consume_at(&minted.ticket, t0).is_ok());
    }

    #[test]
    fn origin_binding_enforced_when_present() {
        let store = WsTicketStore::default();
        let t0 = Instant::now();
        let minted = store
            .mint_at(WsTicketPrincipal::ui().with_origin("goat2://app"), t0)
            .unwrap();

        // Wrong origin fails AND consumes the ticket (no probing oracle).
        assert_eq!(
            store
                .consume_for_origin_at(&minted.ticket, Some("http://evil.example"), t0)
                .unwrap_err(),
            WsTicketError::OriginMismatch
        );
        assert_eq!(
            store
                .consume_for_origin_at(&minted.ticket, Some("goat2://app"), t0)
                .unwrap_err(),
            WsTicketError::InvalidOrConsumed
        );

        // Matching origin succeeds.
        let minted2 = store
            .mint_at(WsTicketPrincipal::ui().with_origin("goat2://app"), t0)
            .unwrap();
        assert!(
            store
                .consume_for_origin_at(&minted2.ticket, Some("GOAT2://APP"), t0)
                .is_ok()
        );
    }

    #[test]
    fn concurrent_consume_admits_exactly_one_thread() {
        let store = WsTicketStore::default();
        let minted = store.mint(WsTicketPrincipal::ui()).unwrap();
        let ticket = Arc::new(minted.ticket);
        let wins = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(std::sync::Barrier::new(8));

        let mut handles = Vec::new();
        for _ in 0..8 {
            let store = store.clone();
            let ticket = ticket.clone();
            let wins = wins.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                if store.consume(&ticket).is_ok() {
                    wins.fetch_add(1, Ordering::SeqCst);
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(wins.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn capacity_limit_fails_closed_and_reclaims_after_expiry() {
        let store = WsTicketStore::new(Duration::from_secs(10), 2).unwrap();
        let t0 = Instant::now();

        let first = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();
        let _second = store.mint_at(WsTicketPrincipal::ui(), t0).unwrap();
        assert_eq!(store.pending_count_at(t0), 2);

        // At capacity with live tickets -> fail closed without evicting valid user tickets.
        assert_eq!(
            store
                .mint_at(WsTicketPrincipal::ui(), t0 + Duration::from_secs(5))
                .unwrap_err(),
            WsTicketError::CapacityExceeded
        );
        // Existing live ticket is untouched.
        assert!(
            store
                .consume_at(&first.ticket, t0 + Duration::from_secs(5))
                .is_ok()
        );
        // Freeing one slot allows minting again.
        let _third = store
            .mint_at(WsTicketPrincipal::ui(), t0 + Duration::from_secs(5))
            .unwrap();
        assert_eq!(
            store
                .mint_at(WsTicketPrincipal::ui(), t0 + Duration::from_secs(6))
                .unwrap_err(),
            WsTicketError::CapacityExceeded
        );

        // Once old tickets expire (t0 + 16 > t0 + 5 + 10), minting prunes expired entries.
        let reclaimed = store
            .mint_at(WsTicketPrincipal::ui(), t0 + Duration::from_secs(16))
            .unwrap();
        assert_eq!(store.pending_count_at(t0 + Duration::from_secs(16)), 1);
        assert!(
            store
                .consume_at(&reclaimed.ticket, t0 + Duration::from_secs(16))
                .is_ok()
        );
    }

    async fn spawn_router(app: Router) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (addr, handle)
    }

    #[tokio::test]
    async fn http_route_auth_headers_capacity_and_no_query_token_minting() {
        let token = "test-ui-token-secret-value".to_owned();
        let store = WsTicketStore::new(Duration::from_secs(30), 2).unwrap();
        let (addr, handle) = spawn_router(router(token.clone(), store.clone())).await;
        let client = reqwest::Client::new();
        let base = format!("http://{addr}{WS_TICKET_PATH}");

        // 1. Missing Authorization -> 401 with Cache-Control: no-store.
        let r = client.post(&base).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            r.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // 2. Wrong Bearer token -> 401.
        let r = client
            .post(&base)
            .header(AUTHORIZATION, "Bearer wrong-token")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            r.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // 3. Query-only ?token=<valid> MUST be rejected with 401 (never mint via query string).
        let r = client
            .post(format!("{base}?token={token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

        // 4. Valid Bearer token -> 200 OK JSON with Cache-Control: no-store and Pragma: no-cache.
        let r = client
            .post(&base)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(
            r.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        assert_eq!(
            r.headers().get(PRAGMA).and_then(|v| v.to_str().ok()),
            Some("no-cache")
        );
        let body: serde_json::Value = r.json().await.unwrap();
        let ticket1 = body["ticket"].as_str().unwrap().to_owned();
        assert_eq!(ticket1.len(), WS_TICKET_ENCODED_LEN);
        assert_eq!(body["expiresInSecs"], 30);
        assert!(body["expiresAtMs"].as_u64().unwrap() > 0);

        // Mint second ticket (fills capacity=2).
        let r2 = client
            .post(&base)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);

        // 5. Third mint hits capacity -> 429 Too Many Requests with Cache-Control: no-store.
        let r3 = client
            .post(&base)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            r3.headers()
                .get(CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // Consuming ticket1 works once and rejects replay.
        assert!(store.consume(&ticket1).is_ok());
        assert_eq!(
            store.consume(&ticket1).unwrap_err(),
            WsTicketError::InvalidOrConsumed
        );

        handle.abort();
    }

    #[tokio::test]
    async fn cors_preflight_and_post_origin_headers_standalone_and_through_http_guard() {
        let token = "cors-test-ui-token".to_owned();
        let store = WsTicketStore::default();
        let (addr, handle) = spawn_router(router(token.clone(), store.clone())).await;
        let client = reqwest::Client::new();
        let url = format!("http://{addr}{WS_TICKET_PATH}");

        // 1. Standalone OPTIONS preflight with valid Origin requires NO Authorization and returns 204 + CORS headers (never `*`).
        let preflight = client
            .request(axum::http::Method::OPTIONS, &url)
            .header(ORIGIN, "goat2://app")
            .send()
            .await
            .unwrap();
        assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            preflight
                .headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("goat2://app")
        );
        assert_eq!(
            preflight.headers().get(VARY).and_then(|v| v.to_str().ok()),
            Some("Origin")
        );
        assert_eq!(
            preflight
                .headers()
                .get(ACCESS_CONTROL_ALLOW_METHODS)
                .and_then(|v| v.to_str().ok()),
            Some("POST, OPTIONS")
        );
        assert_eq!(
            preflight
                .headers()
                .get(ACCESS_CONTROL_ALLOW_HEADERS)
                .and_then(|v| v.to_str().ok()),
            Some("Authorization, Content-Type")
        );
        assert!(preflight.headers().contains_key(ACCESS_CONTROL_MAX_AGE));
        assert_eq!(
            preflight
                .headers()
                .get(CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        // 2. Standalone OPTIONS preflight with invalid Origin ("null" or "*") is rejected with 403 and NO ACAO.
        for bad_origin in ["null", "*", "http://localhost:5733/path"] {
            let bad = client
                .request(axum::http::Method::OPTIONS, &url)
                .header(ORIGIN, bad_origin)
                .send()
                .await
                .unwrap();
            assert_eq!(bad.status(), StatusCode::FORBIDDEN, "origin={bad_origin}");
            assert!(
                bad.headers().get(ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
                "must never echo invalid origin={bad_origin}"
            );
            assert_eq!(
                bad.headers()
                    .get(CACHE_CONTROL)
                    .and_then(|v| v.to_str().ok()),
                Some("no-store")
            );
        }

        // 3. Standalone POST with valid Origin echoes canonical Origin + Vary: Origin + Cache-Control: no-store.
        let minted_resp = client
            .post(&url)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(ORIGIN, "HTTP://LOCALHOST:5733")
            .send()
            .await
            .unwrap();
        assert_eq!(minted_resp.status(), StatusCode::OK);
        assert_eq!(
            minted_resp
                .headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("http://localhost:5733")
        );
        assert_eq!(
            minted_resp
                .headers()
                .get(VARY)
                .and_then(|v| v.to_str().ok()),
            Some("Origin")
        );
        assert_eq!(
            minted_resp
                .headers()
                .get(CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let minted: MintedWsTicket = minted_resp.json().await.unwrap();
        assert!(
            store
                .consume_for_origin(&minted.ticket, Some("http://localhost:5733"))
                .is_ok()
        );

        // 4. Standalone POST with invalid Origin rejects without ACAO.
        let bad_post = client
            .post(&url)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(ORIGIN, "null")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_post.status(), StatusCode::UNAUTHORIZED);
        assert!(
            bad_post
                .headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .is_none()
        );

        handle.abort();

        // 5. End-to-end through http_guard middleware: allowlisted origins pass OPTIONS + POST,
        //    non-allowlisted origins are blocked fail-closed with 403 and no ACAO.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let guarded_addr = listener.local_addr().unwrap();
        let guard = crate::http_guard::HttpGuard::new(crate::http_guard::HttpGuardConfig::base(
            Some(guarded_addr.port()),
            true,
        ));
        let guarded_store = WsTicketStore::default();
        let guarded_app =
            router_with_guard(token.clone(), guarded_store.clone(), guard.clone()).layer(
                axum::middleware::from_fn_with_state(guard, crate::http_guard::middleware),
            );
        let guarded_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, guarded_app).await;
        });
        let guarded_url = format!("http://{guarded_addr}{WS_TICKET_PATH}");

        for allowed in ["goat2://app", "http://localhost:5733"] {
            let opt = client
                .request(axum::http::Method::OPTIONS, &guarded_url)
                .header(ORIGIN, allowed)
                .header("sec-fetch-site", "cross-site")
                .send()
                .await
                .unwrap();
            assert_eq!(opt.status(), StatusCode::NO_CONTENT, "origin={allowed}");
            assert_eq!(
                opt.headers()
                    .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                    .and_then(|v| v.to_str().ok()),
                Some(allowed)
            );
            assert_eq!(
                opt.headers().get(VARY).and_then(|v| v.to_str().ok()),
                Some("Origin")
            );

            let post_resp = client
                .post(&guarded_url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header(ORIGIN, allowed)
                .header("sec-fetch-site", "cross-site")
                .send()
                .await
                .unwrap();
            assert_eq!(post_resp.status(), StatusCode::OK, "origin={allowed}");
            assert_eq!(
                post_resp
                    .headers()
                    .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                    .and_then(|v| v.to_str().ok()),
                Some(allowed)
            );
            assert_eq!(
                post_resp.headers().get(VARY).and_then(|v| v.to_str().ok()),
                Some("Origin")
            );
            assert_eq!(
                post_resp
                    .headers()
                    .get(CACHE_CONTROL)
                    .and_then(|v| v.to_str().ok()),
                Some("no-store")
            );
        }

        // Disallowed origin is rejected by http_guard before reaching ws_ticket (403, no ACAO).
        for method in [axum::http::Method::OPTIONS, axum::http::Method::POST] {
            let blocked = client
                .request(method.clone(), &guarded_url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header(ORIGIN, "https://evil.example")
                .header("sec-fetch-site", "cross-site")
                .send()
                .await
                .unwrap();
            assert_eq!(blocked.status(), StatusCode::FORBIDDEN, "method={method}");
            assert!(blocked.headers().get(ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
        }

        guarded_handle.abort();
    }

    #[tokio::test]
    async fn standalone_ws_ticket_router_rejects_non_allowlisted_origin() {
        let token = "standalone-origin-guard-token".to_owned();
        let store = WsTicketStore::default();
        let (addr, handle) = spawn_router(router(token.clone(), store.clone())).await;
        let client = reqwest::Client::new();
        let url = format!("http://{addr}{WS_TICKET_PATH}");

        // 1. Standalone OPTIONS with non-allowlisted origin MUST return 403 and never reflect ACAO.
        let evil_opt = client
            .request(axum::http::Method::OPTIONS, &url)
            .header(ORIGIN, "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(evil_opt.status(), StatusCode::FORBIDDEN);
        assert!(
            evil_opt
                .headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .is_none(),
            "standalone OPTIONS must never reflect non-allowlisted Origin"
        );

        // 2. Standalone unauthenticated POST with non-allowlisted origin returns 401 and no ACAO.
        let evil_unauth = client
            .post(&url)
            .header(ORIGIN, "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(evil_unauth.status(), StatusCode::UNAUTHORIZED);
        assert!(
            evil_unauth
                .headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .is_none(),
            "standalone unauthenticated POST must never reflect non-allowlisted Origin"
        );

        // 3. Standalone authenticated POST with non-allowlisted origin rejects without ACAO or minting.
        let evil_auth = client
            .post(&url)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(ORIGIN, "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(evil_auth.status(), StatusCode::FORBIDDEN);
        assert!(
            evil_auth
                .headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .is_none(),
            "standalone authenticated POST must never reflect non-allowlisted Origin"
        );
        assert_eq!(store.pending_count(), 0);

        handle.abort();

        // 4. Standalone router_with_guard enforces the explicit guard's allowlist (including bound
        //    port loopback origin) while rejecting non-allowlisted origins without ACAO.
        let mut cfg = crate::http_guard::HttpGuardConfig::base(Some(4321), false);
        cfg.allow_origin("http://localhost:5999").unwrap();
        let custom_guard = crate::http_guard::HttpGuard::new(cfg);
        let custom_store = WsTicketStore::default();
        let (custom_addr, custom_handle) = spawn_router(router_with_guard(
            token.clone(),
            custom_store.clone(),
            custom_guard,
        ))
        .await;
        let custom_url = format!("http://{custom_addr}{WS_TICKET_PATH}");

        for allowed in ["http://127.0.0.1:4321", "http://localhost:5999"] {
            let opt = client
                .request(axum::http::Method::OPTIONS, &custom_url)
                .header(ORIGIN, allowed)
                .send()
                .await
                .unwrap();
            assert_eq!(opt.status(), StatusCode::NO_CONTENT, "origin={allowed}");
            assert_eq!(
                opt.headers()
                    .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                    .and_then(|v| v.to_str().ok()),
                Some(allowed)
            );
            let post_ok = client
                .post(&custom_url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header(ORIGIN, allowed)
                .send()
                .await
                .unwrap();
            assert_eq!(post_ok.status(), StatusCode::OK, "origin={allowed}");
            assert_eq!(
                post_ok
                    .headers()
                    .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                    .and_then(|v| v.to_str().ok()),
                Some(allowed)
            );
        }

        // Dev origin 5733 is NOT allowlisted when include_default_dev_origins=false.
        let blocked_dev = client
            .request(axum::http::Method::OPTIONS, &custom_url)
            .header(ORIGIN, "http://localhost:5733")
            .send()
            .await
            .unwrap();
        assert_eq!(blocked_dev.status(), StatusCode::FORBIDDEN);
        assert!(
            blocked_dev
                .headers()
                .get(ACCESS_CONTROL_ALLOW_ORIGIN)
                .is_none()
        );

        custom_handle.abort();
    }
}
