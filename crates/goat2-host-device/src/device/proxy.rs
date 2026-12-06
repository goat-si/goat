//! Authenticated `/api/device/*` control-plane routes, SSE state stream, and `MediaTicketStore`.
//!
//! Mounts `/api/device-hub/{*path}` reverse proxy from `hub_proxy.rs`.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_MAX_AGE, AUTHORIZATION, CACHE_CONTROL, ORIGIN, PRAGMA, VARY,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::stream;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;
use tokio::sync::{mpsc, watch};

use crate::http_guard::{HttpGuard, constant_time_eq, constant_time_token_eq};

use super::hub_proxy::proxy_device_hub;
use super::mjpeg::WebRtcPeerRegistry;
use super::toolchain::DeviceToolKind;
use super::{
    DeviceActionInput, DeviceCloseInput, DeviceConfigureInput, DeviceError, DeviceOpenInput,
    DevicePlatform, DeviceService,
};

type HmacSha256 = Hmac<Sha256>;

const MEDIA_TICKET_TTL: Duration = Duration::from_secs(10 * 60);
const MEDIA_TICKET_ENTROPY_BYTES: usize = 32;
const MEDIA_TICKET_ENCODED_LEN: usize = 43;
const MEDIA_TICKET_DOMAIN: &[u8] = b"goat2-device-media-ticket-v1:";
pub(crate) const MAX_MEDIA_TICKETS: usize = 1024;
const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(25);

/// Response returned by `POST /api/device-hub/ticket`.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MintedMediaTicket {
    pub ticket: String,
    pub expires_in_secs: u64,
    pub expires_at_ms: u64,
}

/// What a ticket is presented for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketUse {
    /// Open or drive media: the ticket must be unexpired.
    Admit,
    /// Close a WebRTC peer the ticket opened. An expired ticket whose streams still run is accepted too (same owner),
    /// so a client can end a stream that outlived its ticket; it never admits anything new.
    CloseOwn,
}

#[derive(Clone)]
pub struct VerifiedMediaAuth {
    pub owner: String,
    pub stop_rx: watch::Receiver<bool>,
    /// Admitted by an expired ticket (`TicketUse::CloseOwn`): it may only close a WebRTC peer this ticket still holds.
    pub close_only: bool,
}

struct MediaTicketRecord {
    digest: [u8; 32],
    session_id: String,
    origin: Option<String>,
    expires_at: Instant,
    stop_tx: Arc<watch::Sender<bool>>,
    expiry_task: Option<tokio::task::AbortHandle>,
}

impl Drop for MediaTicketRecord {
    /// Whatever removes a record (revoke, revoke_all, eviction, pruning, its own expiry task) also cancels its timer,
    /// so mint/revoke cycles never pile up sleeping tasks.
    fn drop(&mut self) {
        if let Some(task) = self.expiry_task.take() {
            task.abort();
        }
    }
}

impl MediaTicketRecord {
    /// Expiry refuses new requests only. The record stays while a stream it admitted still holds its stop channel,
    /// so `revoke` / `revoke_all` can still end that stream (GOAT 1 ends live media on session invalidation, never on
    /// ticket expiry: `SessionSocketLifetime.ts` `watch`).
    fn retained_at(&self, now: Instant) -> bool {
        now <= self.expires_at || self.stop_tx.receiver_count() > 0
    }
}

struct MediaTicketStoreInner {
    hmac_key: [u8; 32],
    ttl: Duration,
    tickets: StdMutex<HashMap<[u8; 32], MediaTicketRecord>>,
}

/// In-memory HMAC-SHA256 keyed media ticket store (10m TTL, origin-bound, revocable). An expired ticket admits no
/// new request; streams it already admitted run until revocation (`revoke`, `revoke_all`) or their own end.
#[derive(Clone)]
pub struct MediaTicketStore {
    inner: Arc<MediaTicketStoreInner>,
}

impl Default for MediaTicketStore {
    fn default() -> Self {
        Self::new(MEDIA_TICKET_TTL)
    }
}

impl MediaTicketStore {
    pub fn new(ttl: Duration) -> Self {
        let mut hmac_key = [0u8; 32];
        rand::rng().fill_bytes(&mut hmac_key);
        Self {
            inner: Arc::new(MediaTicketStoreInner {
                hmac_key,
                ttl,
                tickets: StdMutex::new(HashMap::new()),
            }),
        }
    }

    pub fn mint(&self, origin: Option<String>) -> Result<MintedMediaTicket, StatusCode> {
        self.mint_at(origin, Instant::now())
    }

    pub fn mint_at(
        &self,
        origin: Option<String>,
        now: Instant,
    ) -> Result<MintedMediaTicket, StatusCode> {
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
        tickets.retain(|_, rec| rec.retained_at(now));
        if tickets.len() >= MAX_MEDIA_TICKETS {
            let excess = tickets.len() + 1 - MAX_MEDIA_TICKETS;
            evict_expired_streams(&mut tickets, now, excess);
        }
        if tickets.len() >= MAX_MEDIA_TICKETS {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }

        let mut entropy = [0u8; MEDIA_TICKET_ENTROPY_BYTES];
        rand::rng().fill_bytes(&mut entropy);
        let raw_ticket = URL_SAFE_NO_PAD.encode(entropy);
        let digest = self.digest(raw_ticket.as_bytes());
        let stop_tx = Arc::new(watch::channel(false).0);
        let session_id = uuid::Uuid::new_v4().simple().to_string();
        let expires_at = now + self.inner.ttl;
        let expiry_task = tokio::runtime::Handle::try_current().ok().map(|handle| {
            let inner = Arc::downgrade(&self.inner);
            let stop_tx = stop_tx.clone();
            handle
                .spawn(async move {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(expires_at)).await;
                    // Streams admitted before expiry keep running; the record goes once the last of them has ended.
                    stop_tx.closed().await;
                    let Some(inner) = inner.upgrade() else {
                        return;
                    };
                    let mut guard = inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
                    if guard.get(&digest).is_some_and(|rec| {
                        Arc::ptr_eq(&rec.stop_tx, &stop_tx) && !rec.retained_at(Instant::now())
                    }) {
                        // Dropping the record aborts this task; take it out of the map first, then let it go.
                        let removed = guard.remove(&digest);
                        drop(guard);
                        drop(removed);
                    }
                })
                .abort_handle()
        });
        tickets.insert(
            digest,
            MediaTicketRecord {
                digest,
                session_id,
                origin,
                expires_at,
                stop_tx,
                expiry_task,
            },
        );
        drop(tickets);
        let expires_at_ms = SystemTime::now()
            .checked_add(self.inner.ttl)
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64);
        Ok(MintedMediaTicket {
            ticket: raw_ticket,
            expires_in_secs: self.inner.ttl.as_secs(),
            expires_at_ms,
        })
    }

    pub fn verify(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
        require_origin: bool,
    ) -> Option<VerifiedMediaAuth> {
        self.verify_at(raw_ticket, presented_origin, require_origin, Instant::now())
    }

    pub fn verify_at(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
        require_origin: bool,
        now: Instant,
    ) -> Option<VerifiedMediaAuth> {
        self.verify_for(
            raw_ticket,
            presented_origin,
            require_origin,
            now,
            TicketUse::Admit,
        )
    }

    pub fn verify_for(
        &self,
        raw_ticket: &str,
        presented_origin: Option<&str>,
        require_origin: bool,
        now: Instant,
        ticket_use: TicketUse,
    ) -> Option<VerifiedMediaAuth> {
        if raw_ticket.len() != MEDIA_TICKET_ENCODED_LEN
            || !raw_ticket
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return None;
        }
        let candidate = self.digest(raw_ticket.as_bytes());
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
        let close_only = match tickets
            .get(&candidate)
            .filter(|rec| now > rec.expires_at)
            .map(|rec| rec.retained_at(now))
        {
            Some(true) if ticket_use == TicketUse::CloseOwn => true,
            Some(retained) => {
                // Expired: refuse without signalling the streams this ticket already admitted.
                if !retained {
                    tickets.remove(&candidate);
                }
                return None;
            }
            None => false,
        };
        let rec = tickets.get(&candidate)?;
        if !constant_time_eq(&rec.digest, &candidate) {
            return None;
        }
        if let Some(ref expected_origin) = rec.origin {
            match presented_origin {
                Some(raw_origin) => {
                    let actual = crate::http_guard::parse_canonical_origin(raw_origin).ok()?;
                    if !constant_time_eq(expected_origin.as_bytes(), actual.as_bytes()) {
                        return None;
                    }
                }
                None if require_origin => return None,
                None => {}
            }
        }
        Some(VerifiedMediaAuth {
            owner: format!("ticket:{}", rec.session_id),
            stop_rx: rec.stop_tx.subscribe(),
            close_only,
        })
    }

    pub fn revoke(&self, raw_ticket: &str) -> bool {
        let candidate = self.digest(raw_ticket.as_bytes());
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(rec) = tickets.remove(&candidate) {
            let _ = rec.stop_tx.send(true);
            return true;
        }
        false
    }

    pub fn revoke_all(&self) {
        let mut tickets = self.inner.tickets.lock().unwrap_or_else(|p| p.into_inner());
        for (_, rec) in tickets.drain() {
            let _ = rec.stop_tx.send(true);
        }
    }

    /// Expire a ticket now (tests arm expiry only after their streams proved they run).
    #[cfg(test)]
    pub(crate) fn expire_now(&self, raw_ticket: &str) {
        let candidate = self.digest(raw_ticket.as_bytes());
        let past = Instant::now()
            .checked_sub(Duration::from_millis(1))
            .unwrap_or_else(Instant::now);
        if let Some(rec) = self
            .inner
            .tickets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(&candidate)
        {
            rec.expires_at = past;
        }
    }

    /// Stop receivers still held for a ticket's streams (`None` once the record is gone).
    #[cfg(test)]
    pub(crate) fn stream_holds(&self, raw_ticket: &str) -> Option<usize> {
        let candidate = self.digest(raw_ticket.as_bytes());
        self.inner
            .tickets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&candidate)
            .map(|rec| rec.stop_tx.receiver_count())
    }

    /// Ticket records held, live or expired-but-still-streaming.
    #[cfg(test)]
    pub(crate) fn ticket_count(&self) -> usize {
        self.inner
            .tickets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    fn digest(&self, raw: &[u8]) -> [u8; 32] {
        let mut mac =
            HmacSha256::new_from_slice(&self.inner.hmac_key).expect("HMAC accepts 32-byte key");
        mac.update(MEDIA_TICKET_DOMAIN);
        mac.update(raw);
        mac.finalize().into_bytes().into()
    }
}

/// Device support turned off or the host shutting down (`DeviceService::configure` / `shutdown_all`, from any caller)
/// revokes every media ticket, so ticket streams, including the locally generated SSE, end like bearer streams do
/// (GOAT 1 ends media sockets on access denial: `SessionSocketLifetime.ts` `watch`).
fn revoke_tickets_when_media_stops(state: &ProxyState) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        tracing::warn!(
            "device media router built outside a Tokio runtime; device disable will not revoke media tickets"
        );
        return;
    };
    let mut revocations = state.service.media_revocation_watch();
    let tickets = state.tickets.clone();
    handle.spawn(async move {
        while revocations.changed().await.is_ok() {
            tickets.revoke_all();
        }
    });
}

/// At the ticket cap, end the streams of the longest-expired tickets first, so streams a lost client left running
/// (a WebRTC peer it never closed) can never block new tickets.
fn evict_expired_streams(
    tickets: &mut HashMap<[u8; 32], MediaTicketRecord>,
    now: Instant,
    count: usize,
) {
    let mut expired: Vec<([u8; 32], Instant)> = tickets
        .iter()
        .filter(|(_, rec)| now > rec.expires_at)
        .map(|(digest, rec)| (*digest, rec.expires_at))
        .collect();
    expired.sort_by_key(|(_, expires_at)| *expires_at);
    for (digest, _) in expired.into_iter().take(count) {
        if let Some(rec) = tickets.remove(&digest) {
            let _ = rec.stop_tx.send(true);
        }
    }
}

pub(crate) const DEFAULT_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
pub(crate) const DEFAULT_WS_PONG_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub(crate) struct ProxyState {
    pub(crate) serve_emu_idle: super::serve_emu_idle::ServeEmuViewerTracker,
    pub(crate) adb_rate_limiter: super::android_routes::AdbRateLimiter,
    pub(crate) service: Arc<DeviceService>,
    pub(crate) http_guard: HttpGuard,
    pub(crate) tickets: MediaTicketStore,
    pub(crate) peers: WebRtcPeerRegistry,
    pub(crate) http: reqwest::Client,
    pub(crate) ws_ping_interval: Duration,
    pub(crate) ws_pong_timeout: Duration,
}

pub(crate) fn build_hub_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .tcp_nodelay(true)
        .connect_timeout(Duration::from_secs(5))
        .pool_max_idle_per_host(16)
        .build()
        .expect("build device hub HTTP client")
}

/// Build the Axum router serving `/api/device/*`, `/api/device-hub/ticket`, and `/api/device-hub/{*path}`.
pub fn router(service: Arc<DeviceService>, http_guard: HttpGuard) -> Router {
    let state = ProxyState {
        serve_emu_idle: Default::default(),
        adb_rate_limiter: Default::default(),
        service,
        http_guard,
        tickets: MediaTicketStore::default(),
        peers: WebRtcPeerRegistry::new(),
        http: build_hub_http_client(),
        ws_ping_interval: DEFAULT_WS_PING_INTERVAL,
        ws_pong_timeout: DEFAULT_WS_PONG_TIMEOUT,
    };
    router_with_state(state)
}

pub(crate) fn router_with_state(state: ProxyState) -> Router {
    revoke_tickets_when_media_stops(&state);
    let physical_ios_state = crate::physical_ios::PhysicalIosProxyState::from_device_service(
        state.service.clone(),
        state.http_guard.clone(),
        state.tickets.clone(),
    );
    Router::new()
        .route("/api/device/state", get(get_state).options(preflight_get))
        .route("/api/device/events", get(sse_events).options(preflight_get))
        .route("/api/device/list", post(post_list).options(preflight_post))
        .route(
            "/api/device/adb/pair",
            post(super::android_routes::post_adb_pair)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/adb/connect",
            post(super::android_routes::post_adb_connect)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/adb/disconnect",
            post(super::android_routes::post_adb_disconnect)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/android/resume",
            post(super::android_routes::post_android_resume)
                .options(preflight_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/device/configure",
            post(post_configure).options(preflight_post),
        )
        .route("/api/device/open", post(post_open).options(preflight_post))
        .route(
            "/api/device/close",
            post(post_close).options(preflight_post),
        )
        .route(
            "/api/device/shutdown",
            post(post_shutdown).options(preflight_post),
        )
        .route(
            "/api/device/erase",
            post(post_erase).options(preflight_post),
        )
        .route(
            "/api/device/detail",
            post(post_detail).options(preflight_post),
        )
        .route(
            "/api/device/action",
            post(post_action).options(preflight_post),
        )
        .route(
            "/api/device-hub/ticket",
            post(post_ticket).options(preflight_post),
        )
        .route("/api/device-hub/{*path}", any(proxy_device_hub))
        .with_state(state)
        .merge(crate::physical_ios::router(physical_ios_state))
}

pub(crate) fn attach_origin_cors(guard: &HttpGuard, headers: &HeaderMap, response: &mut Response) {
    if let Some(origin) = guard.allowed_origin_header(headers) {
        let h = response.headers_mut();
        h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        h.insert(VARY, HeaderValue::from_static("Origin"));
    }
}

pub(crate) fn attach_no_store(headers: &mut HeaderMap) {
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
}

pub(crate) fn preflight_response(
    guard: &HttpGuard,
    headers: &HeaderMap,
    allow_methods: &'static str,
) -> Response {
    if headers.contains_key(ORIGIN) && guard.allowed_origin_header(headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    attach_no_store(response.headers_mut());
    attach_origin_cors(guard, headers, &mut response);
    let h = response.headers_mut();
    h.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(allow_methods),
    );
    h.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, content-type"),
    );
    h.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
    response
}

async fn preflight_get(State(state): State<ProxyState>, headers: HeaderMap) -> Response {
    preflight_response(&state.http_guard, &headers, "GET, OPTIONS")
}

pub(crate) async fn preflight_post(
    State(state): State<ProxyState>,
    headers: HeaderMap,
) -> Response {
    preflight_response(&state.http_guard, &headers, "POST, OPTIONS")
}

pub(crate) fn is_bearer_authorized(service: &DeviceService, headers: &HeaderMap) -> bool {
    headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .is_some_and(|tok| constant_time_token_eq(tok, service.ui_token()))
}

pub(crate) fn authenticate_media_or_bearer(
    state: &ProxyState,
    headers: &HeaderMap,
    query: Option<&str>,
    require_origin: bool,
    ticket_use: TicketUse,
) -> Option<VerifiedMediaAuth> {
    if is_bearer_authorized(&state.service, headers) {
        return Some(VerifiedMediaAuth {
            owner: "bearer".to_owned(),
            stop_rx: state.service.media_stop_watch(),
            close_only: false,
        });
    }
    let ws_ticket = query.and_then(|q| {
        url::form_urlencoded::parse(q.as_bytes())
            .find(|(k, _)| k == "wsTicket")
            .map(|(_, v)| v.into_owned())
    })?;
    let presented_origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok());
    state.tickets.verify_for(
        &ws_ticket,
        presented_origin,
        require_origin,
        Instant::now(),
        ticket_use,
    )
}

pub(crate) fn json_ok<T: Serialize>(guard: &HttpGuard, headers: &HeaderMap, body: T) -> Response {
    let mut resp = (StatusCode::OK, Json(body)).into_response();
    attach_no_store(resp.headers_mut());
    attach_origin_cors(guard, headers, &mut resp);
    resp
}

pub(crate) fn text_response(
    guard: &HttpGuard,
    headers: &HeaderMap,
    status: StatusCode,
    msg: &'static str,
) -> Response {
    let mut resp = (status, msg).into_response();
    attach_no_store(resp.headers_mut());
    attach_origin_cors(guard, headers, &mut resp);
    resp
}

pub(crate) fn unauthorized_response(guard: &HttpGuard, headers: &HeaderMap) -> Response {
    let mut resp = (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "ok": false, "code": "unauthorized", "message": "Unauthorized" })),
    )
        .into_response();
    attach_no_store(resp.headers_mut());
    attach_origin_cors(guard, headers, &mut resp);
    resp
}

pub(crate) fn device_error_response(
    guard: &HttpGuard,
    headers: &HeaderMap,
    err: DeviceError,
) -> Response {
    let status = match err.code {
        "device_not_found" => StatusCode::NOT_FOUND,
        "device_host_unavailable" | "device_platform_unavailable" => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        "invalid_input" | "device_action_unavailable" => StatusCode::BAD_REQUEST,
        _ => StatusCode::BAD_GATEWAY,
    };
    let mut resp = (
        status,
        Json(json!({
            "ok": false,
            "code": err.code,
            "reason": err.reason,
            "message": err.message,
            "retryable": err.retryable,
        })),
    )
        .into_response();
    attach_no_store(resp.headers_mut());
    attach_origin_cors(guard, headers, &mut resp);
    resp
}

async fn get_state(State(state): State<ProxyState>, headers: HeaderMap) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    json_ok(&state.http_guard, &headers, state.service.state().await)
}

async fn sse_events(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    let Some(auth) =
        authenticate_media_or_bearer(&state, &headers, uri.query(), false, TicketUse::Admit)
    else {
        return unauthorized_response(&state.http_guard, &headers);
    };
    let mut rx = state.service.subscribe();
    let initial = state.service.state().await;
    let mut stop_rx = auth.stop_rx;

    let (tx, stream_rx) = mpsc::channel::<Event>(32);
    tokio::spawn(async move {
        if let Ok(data) = serde_json::to_string(&initial)
            && tx
                .send(Event::default().event("state").data(data))
                .await
                .is_err()
        {
            return;
        }
        loop {
            tokio::select! {
                // A client that disconnects while no state changes must still release its stop receiver.
                () = tx.closed() => break,
                changed = stop_rx.changed() => {
                    if changed.is_err() || *stop_rx.borrow() { break; }
                }
                msg = rx.recv() => {
                    match msg {
                        Ok(next_state) => {
                            if let Ok(data) = serde_json::to_string(&next_state)
                                && tx.send(Event::default().event("state").data(data)).await.is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let resync = state.service.state().await;
                            if let Ok(data) = serde_json::to_string(&resync)
                                && tx.send(Event::default().event("state").data(data)).await.is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    let event_stream = stream::unfold(stream_rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|evt| (Ok::<Event, Infallible>(evt), rx))
    });
    let mut resp = Sse::new(event_stream)
        .keep_alive(KeepAlive::new().interval(SSE_KEEPALIVE_INTERVAL))
        .into_response();
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    resp.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-transform"),
    );
    resp
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListRequestBody {
    #[serde(default)]
    inspect_only: bool,
    #[serde(default)]
    retry_host_id: Option<String>,
    #[serde(default)]
    update_tool: Option<DeviceToolKind>,
}

async fn post_list(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: Option<Json<ListRequestBody>>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let res = if let Some(tool) = req.update_tool {
        state.service.update_tool(tool).await
    } else {
        state
            .service
            .list(req.inspect_only, req.retry_host_id.as_deref())
            .await
    };
    match res {
        Ok(s) => json_ok(&state.http_guard, &headers, s),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigureRequestBody {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    enable_device_support: Option<bool>,
    #[serde(default)]
    agent_access_enabled: Option<bool>,
    #[serde(default)]
    enable_agent_device_access: Option<bool>,
    #[serde(default)]
    onboarding_completed: Option<bool>,
    #[serde(default)]
    device_onboarding_completed: Option<bool>,
    #[serde(default)]
    block_sensitive_apps: Option<bool>,
    #[serde(default)]
    project_agent_access: Option<std::collections::BTreeMap<String, Option<bool>>>,
}

async fn post_configure(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(body): Json<ConfigureRequestBody>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    let input = DeviceConfigureInput {
        enabled: body.enable_device_support.or(body.enabled),
        agent_access_enabled: body
            .enable_agent_device_access
            .or(body.agent_access_enabled),
        onboarding_completed: body
            .onboarding_completed
            .or(body.device_onboarding_completed),
        block_sensitive_apps: body.block_sensitive_apps,
        project_agent_access: body.project_agent_access,
    };
    if input.enabled == Some(false) {
        state.tickets.revoke_all();
    }
    match state.service.configure(input).await {
        Ok(s) => json_ok(&state.http_guard, &headers, s),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_open(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceOpenInput>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state.service.open(input).await {
        Ok(session) => json_ok(&state.http_guard, &headers, session),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_close(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceCloseInput>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state.service.close(input).await {
        Ok(()) => json_ok(&state.http_guard, &headers, json!({ "ok": true })),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceTargetBody {
    #[serde(default)]
    host_id: Option<String>,
    device_id: String,
    #[serde(default)]
    #[allow(dead_code)]
    platform: Option<DevicePlatform>,
}

async fn post_shutdown(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceTargetBody>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state
        .service
        .shutdown_device_explicit(input.host_id.as_deref(), &input.device_id)
        .await
    {
        Ok(()) => json_ok(&state.http_guard, &headers, json!({ "ok": true })),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_erase(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceTargetBody>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state
        .service
        .erase_device(input.host_id.as_deref(), &input.device_id)
        .await
    {
        Ok(()) => json_ok(&state.http_guard, &headers, json!({ "ok": true })),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_detail(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceTargetBody>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state
        .service
        .detail(input.host_id.as_deref(), &input.device_id)
        .await
    {
        Ok(detail) => json_ok(&state.http_guard, &headers, detail),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_action(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Json(input): Json<DeviceActionInput>,
) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    match state.service.run_action(input).await {
        Ok(detail) => json_ok(&state.http_guard, &headers, detail),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

async fn post_ticket(State(state): State<ProxyState>, headers: HeaderMap) -> Response {
    if !is_bearer_authorized(&state.service, &headers) {
        return unauthorized_response(&state.http_guard, &headers);
    }
    let origin = if headers.contains_key(ORIGIN) {
        let Some(allowed) = state.http_guard.allowed_origin_header(&headers) else {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "code": "invalid_origin" })),
            )
                .into_response();
        };
        allowed
            .to_str()
            .ok()
            .and_then(|o| crate::http_guard::parse_canonical_origin(o).ok())
    } else {
        None
    };

    match state.tickets.mint(origin) {
        Ok(minted) => json_ok(&state.http_guard, &headers, minted),
        Err(status) => {
            let mut resp = (
                status,
                Json(json!({ "ok": false, "code": "ticket_failed" })),
            )
                .into_response();
            attach_no_store(resp.headers_mut());
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            resp
        }
    }
}
