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
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, ORIGIN, PRAGMA};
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
}

/// Build the Axum router serving `POST /auth/ws-ticket`.
///
/// Requires `Authorization: Bearer <ui_token>` verified in constant time (never accepts query-string
/// tokens for minting). Every response sets `Cache-Control: no-store`.
pub fn router(ui_token: String, store: WsTicketStore) -> Router {
    let state = TicketRouteState {
        ui_token: Arc::from(ui_token),
        store,
    };
    Router::new()
        .route(WS_TICKET_PATH, post(mint_ws_ticket))
        .with_state(state)
}

async fn mint_ws_ticket(State(state): State<TicketRouteState>, headers: HeaderMap) -> Response {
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
        return no_store_json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" }));
    }

    let mut principal = WsTicketPrincipal::ui();
    if let Some(origin_header) = headers.get(ORIGIN) {
        let Some(canonical) = origin_header.to_str().ok().and_then(normalize_origin) else {
            return no_store_json(
                StatusCode::UNAUTHORIZED,
                json!({ "error": "invalid_origin" }),
            );
        };
        principal = principal.with_origin(canonical);
    }

    match state.store.mint(principal) {
        Ok(minted) => no_store_json(StatusCode::OK, json!(minted)),
        Err(WsTicketError::CapacityExceeded) => no_store_json(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "error": "ticket_capacity_exceeded" }),
        ),
        Err(_) => no_store_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "ticket_mint_failed" }),
        ),
    }
}

fn no_store_json(status: StatusCode, body: serde_json::Value) -> Response {
    let mut response = (status, axum::Json(body)).into_response();
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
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
    async fn ws_upgrade_accepts_single_use_ticket_and_rejects_replay_or_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = crate::config::HostConfig {
            data_dir: dir.path().to_path_buf(),
            port: 0,
            ui_token: Some("ws-ticket-test-token".to_owned()),
            engine: crate::config::EngineChoice::Fake,
            codex_bin: None,
            claude_bin: None,
            grok_bin: None,
            fx_bin: None,
            antigravity_bin: None,
            exit_on_stdin_close: false,
            owner: crate::config::HostOwner::App,
            owner_id: None,
        };
        let running = crate::server::start(cfg).await.unwrap();
        let port = running.ready.port;
        let token = running.ui_token.clone();
        let client = reqwest::Client::new();

        // Mint a single-use ticket over POST /auth/ws-ticket.
        let resp = client
            .post(format!("http://127.0.0.1:{port}{WS_TICKET_PATH}"))
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let minted: MintedWsTicket = resp.json().await.unwrap();

        // First WS upgrade with ?ticket=<ticket> succeeds.
        let ws_url = format!("ws://127.0.0.1:{port}/ws?ticket={}", minted.ticket);
        let (mut socket, upgrade_resp) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        assert_eq!(upgrade_resp.status(), StatusCode::SWITCHING_PROTOCOLS);
        let _ = socket.close(None).await;

        // Replaying the same ticket MUST fail with 401 Unauthorized.
        let replay = tokio_tungstenite::connect_async(&ws_url).await;
        match replay {
            Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
                assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
            }
            other => panic!("expected 401 on replayed ticket, got {other:?}"),
        }

        // Invalid ?ticket= MUST be rejected immediately even if ?token= is also supplied.
        let invalid_with_token = format!("ws://127.0.0.1:{port}/ws?ticket=invalid&token={token}");
        match tokio_tungstenite::connect_async(&invalid_with_token).await {
            Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
                assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
            }
            other => panic!("expected 401 on invalid ticket, got {other:?}"),
        }

        // Backward compatibility: ?token=<ui_token> still connects when ?ticket= is omitted.
        let legacy_url = format!("ws://127.0.0.1:{port}/ws?token={token}");
        let (mut legacy_sock, legacy_resp) =
            tokio_tungstenite::connect_async(&legacy_url).await.unwrap();
        assert_eq!(legacy_resp.status(), StatusCode::SWITCHING_PROTOCOLS);
        let _ = legacy_sock.close(None).await;

        running.shutdown().await;
    }
}
