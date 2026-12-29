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
use rand::RngCore;
use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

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
    hmac_key: hmac::Key,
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
        Self::with_validated_limits(DEFAULT_WS_TICKET_TTL, DEFAULT_MAX_PENDING_TICKETS)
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
        Ok(Self::with_validated_limits(ttl, max_tickets))
    }

    fn with_validated_limits(ttl: Duration, max_tickets: usize) -> Self {
        let mut raw_key = Zeroizing::new([0u8; 32]);
        rand::rng().fill_bytes(&mut *raw_key);
        let hmac_key = hmac::Key::new(hmac::HMAC_SHA256, &*raw_key);
        Self {
            inner: Arc::new(WsTicketStoreInner {
                hmac_key,
                ttl,
                max_tickets,
                tickets: Mutex::new(HashMap::new()),
            }),
        }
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
    ///
    /// Validates an origin-bound ticket before removing it when no `Origin` header is supplied so
    /// an originless request cannot burn a legitimate client's one-time ticket. An explicitly
    /// presented mismatched or malformed `Origin` header still burns the ticket (anti-probing).
    pub fn consume_for_origin_at(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
        now: Instant,
    ) -> Result<WsTicketPrincipal, WsTicketError> {
        validate_ticket_syntax(raw_ticket)?;
        let candidate_digest = self.compute_digest(raw_ticket.as_bytes());

        let mut tickets = self
            .inner
            .tickets
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(record) = tickets.get(&candidate_digest) else {
            return Err(WsTicketError::InvalidOrConsumed);
        };
        if !crate::http_guard::constant_time_eq(&record.digest, &candidate_digest) {
            return Err(WsTicketError::InvalidOrConsumed);
        }
        if now > record.expires_at {
            tickets.remove(&candidate_digest);
            return Err(WsTicketError::Expired);
        }
        if let Some(expected_origin) = &record.principal.origin {
            let Some(raw_presented) = presented_origin else {
                return Err(WsTicketError::OriginMismatch);
            };
            let matches = normalize_origin(raw_presented)
                .as_deref()
                .is_some_and(|actual| {
                    crate::http_guard::constant_time_eq(
                        expected_origin.as_bytes(),
                        actual.as_bytes(),
                    )
                });
            if !matches {
                tickets.remove(&candidate_digest);
                return Err(WsTicketError::OriginMismatch);
            }
        }
        let record = tickets
            .remove(&candidate_digest)
            .ok_or(WsTicketError::InvalidOrConsumed)?;
        Ok(record.principal)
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
        let mut ctx = hmac::Context::with_key(&self.inner.hmac_key);
        ctx.update(WS_TICKET_HMAC_DOMAIN);
        ctx.update(raw_ticket);
        let tag = ctx.sign();
        let mut out = [0u8; 32];
        debug_assert_eq!(tag.as_ref().len(), out.len());
        for (dst, &src) in out.iter_mut().zip(tag.as_ref()) {
            *dst = src;
        }
        out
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
#[path = "ws_ticket_tests.rs"]
mod tests;
