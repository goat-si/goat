//! The isolated public webhook router: `POST /v1/hooks/{opaque_token}` (optionally `/{url_secret}`) and
//! `GET /healthz`, nothing else. No relay socket, account room, admin, share or gateway route is reachable here.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine as _;
use bytes::Bytes;
use futures_util::future::BoxFuture;
use http_body_util::{BodyExt as _, Full, LengthLimitError, Limited};
use hyper::header::{CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderValue, RETRY_AFTER};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::link::HubReply;
use super::offline::NotKept;
use super::registry::{Route as Binding, RouteState, RouteTable, token_hash};
use super::wire::{
    Delivery, EdgeAck, RETRY_AFTER_SECS, is_allowed_rejection, is_valid_token, is_valid_url_secret,
    normalize_host,
};
use crate::clock::Clock;
use crate::policy::PolicyConfig;
use crate::policy::proxy::{addr_source_key, client_addr};
use crate::service::{Body, Peer};

/// Default time the edge waits for the Hub's durable commit.
pub const DEFAULT_STORE_DEADLINE: Duration = Duration::from_millis(5_000);
/// Lower bound of the store deadline.
pub const MIN_STORE_DEADLINE: Duration = Duration::from_millis(2_000);
/// Upper bound of the store deadline.
pub const MAX_STORE_DEADLINE: Duration = Duration::from_millis(10_000);
/// How long reading one request body may take.
pub const DEFAULT_BODY_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Retry-After for a route that has as much waiting as it may: only its Hub can make room.
const FULL_RETRY_AFTER_SECS: u32 = 60;

/// Body of `GET /healthz`.
pub const HEALTHZ_BODY: &str = r#"{"service":"goat2-webhook-ingress","ready":true}"#;

/// Edge settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IngressSettings {
    pub store_deadline: Duration,
    pub body_read_timeout: Duration,
}

impl Default for IngressSettings {
    fn default() -> Self {
        Self {
            store_deadline: DEFAULT_STORE_DEADLINE,
            body_read_timeout: DEFAULT_BODY_READ_TIMEOUT,
        }
    }
}

impl IngressSettings {
    /// Settings with a store deadline in `2_000..=10_000` ms; anything else is refused, never clamped.
    pub fn with_store_deadline_ms(ms: u64) -> Result<Self, &'static str> {
        let deadline = Duration::from_millis(ms);
        if !(MIN_STORE_DEADLINE..=MAX_STORE_DEADLINE).contains(&deadline) {
            return Err("store deadline must be 2000..=10000 ms");
        }
        Ok(Self {
            store_deadline: deadline,
            ..Self::default()
        })
    }
}

/// Whether the Hub node behind a binding has a live uplink to this relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UplinkState {
    Online,
    Offline,
    /// It is connected and may not host this webhook, for example because its plan ended.
    Refused,
}

/// The uplink went away before the Hub answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UplinkClosed;

/// The relay's path to a Hub node. store resolves when the Hub has durably committed the delivery (or refused it),
/// never earlier.
pub trait HubUplink: Send + Sync {
    fn state(&self, route: &Binding) -> UplinkState;
    /// Whether the Hub understands kept deliveries, that is, knows a repeated one by its id.
    fn takes_kept(&self, route: &Binding) -> bool;
    /// kept is the id of a delivery that was kept while the Hub was offline.
    fn store(
        &self,
        route: Arc<Binding>,
        delivery: Delivery,
        kept: Option<String>,
    ) -> BoxFuture<'static, Result<HubReply, UplinkClosed>>;
}

/// What requests in progress may hold. Past a limit a sender gets a retryable 503.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IngressLimits {
    pub in_flight: usize,
    pub in_flight_per_source: usize,
    /// Memory for bodies and the frames built from them.
    pub body_memory: usize,
}

impl Default for IngressLimits {
    fn default() -> Self {
        Self {
            in_flight: 256,
            in_flight_per_source: 64,
            body_memory: 64 << 20,
        }
    }
}

/// A body is held as received, as base64 in the delivery and once more in the encoded frame.
const BODY_COPIES: usize = 4;

struct Load {
    limits: IngressLimits,
    per_source: Mutex<HashMap<String, usize>>,
    requests: Arc<Semaphore>,
    memory_kib: Arc<Semaphore>,
}

struct Slot<'a> {
    load: &'a Load,
    source: String,
    _request: OwnedSemaphorePermit,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut held = self
            .load
            .per_source
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(n) = held.get_mut(&self.source) {
            *n -= 1;
            if *n == 0 {
                held.remove(&self.source);
            }
        }
    }
}

impl Load {
    fn new(limits: IngressLimits) -> Self {
        Load {
            limits,
            per_source: Mutex::default(),
            requests: Arc::new(Semaphore::new(limits.in_flight)),
            memory_kib: Arc::new(Semaphore::new(limits.body_memory >> 10)),
        }
    }

    fn enter(&self, source: String) -> Option<Slot<'_>> {
        let request = Arc::clone(&self.requests).try_acquire_owned().ok()?;
        let mut held = self.per_source.lock().unwrap_or_else(|p| p.into_inner());
        let n = held.entry(source.clone()).or_default();
        if *n >= self.limits.in_flight_per_source {
            return None;
        }
        *n += 1;
        Some(Slot {
            load: self,
            source,
            _request: request,
        })
    }

    fn body(&self, bytes: usize) -> Option<OwnedSemaphorePermit> {
        let kib = u32::try_from((bytes * BODY_COPIES).div_ceil(1024)).ok()?;
        Arc::clone(&self.memory_kib)
            .try_acquire_many_owned(kib)
            .ok()
    }
}

fn busy() -> Response<Body> {
    ack_response(EdgeAck::Rejected(503), Some("relay_busy"))
}

/// Headers never forwarded to the Hub: hop-by-hop, framing, and caller-supplied client addresses (the edge
/// sends the verified TCP peer instead).
const DROPPED_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "upgrade",
    "proxy-authorization",
    "proxy-connection",
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
];

/// The public webhook edge.
pub struct WebhookIngress {
    table: RouteTable,
    uplink: Arc<dyn HubUplink>,
    clock: Arc<dyn Clock>,
    settings: IngressSettings,
    /// Which proxies may name a sender's address.
    proxies: PolicyConfig,
    load: Load,
}

fn json_response(status: StatusCode, body: Value, retry_after: Option<u32>) -> Response<Body> {
    let mut response = Response::new(Full::new(Bytes::from(body.to_string())).boxed());
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if let Some(secs) = retry_after {
        response
            .headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from(secs));
    }
    response
}

fn status(code: u16) -> StatusCode {
    StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY)
}

fn plain(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Full::new(Bytes::new()).boxed());
    *response.status_mut() = code;
    response
}

/// The answer for one acknowledgement; same names and bodies as the Hub's own `gateway::edge::edge_response`.
pub fn ack_response(ack: EdgeAck, error_code: Option<&'static str>) -> Response<Body> {
    let retry = Some(RETRY_AFTER_SECS);
    match ack {
        EdgeAck::Stored => json_response(StatusCode::OK, json!({"stored": true}), None),
        EdgeAck::Duplicate => json_response(
            StatusCode::CONFLICT,
            json!({"error": "duplicate_delivery", "retryable": false}),
            None,
        ),
        EdgeAck::HubStoreTimeout => json_response(
            StatusCode::GATEWAY_TIMEOUT,
            json!({"error": "hub_store_timeout", "retryable": true}),
            None,
        ),
        EdgeAck::HubOffline => json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": error_code.unwrap_or("hub_offline"), "retryable": true}),
            retry,
        ),
        EdgeAck::Rejected(503) => json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": error_code.unwrap_or("hub_unavailable"), "retryable": true}),
            retry,
        ),
        EdgeAck::Rejected(429) => json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error": "rate_limited", "retryable": true}),
            None,
        ),
        EdgeAck::Rejected(code) => {
            let name = match code {
                400 => "bad_request",
                401 => "unauthorized",
                404 => "not_found",
                409 => "duplicate_delivery",
                413 => "payload_too_large",
                _ => "rejected",
            };
            json_response(
                status(code),
                json!({"error": name, "retryable": false}),
                None,
            )
        }
    }
}

/// The answer for a delivery that is kept until its Hub is back.
fn kept_response(code: u16) -> Response<Body> {
    json_response(
        status(code),
        json!({"stored": true, "buffered": true}),
        None,
    )
}

fn not_kept_response(why: NotKept) -> Response<Body> {
    match why {
        NotKept::RouteFull => json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error": "offline_buffer_full", "retryable": true}),
            Some(FULL_RETRY_AFTER_SECS),
        ),
        NotKept::RelayFull => {
            ack_response(EdgeAck::Rejected(503), Some("relay_offline_buffer_full"))
        }
        NotKept::TooLarge => ack_response(EdgeAck::Rejected(413), None),
        NotKept::Gone => plain(StatusCode::NOT_FOUND),
        NotKept::Storage => ack_response(EdgeAck::Rejected(503), Some("relay_storage")),
    }
}

enum Way {
    /// To the Hub, while the sender waits.
    Live,
    Keep,
    Offline,
    /// Earlier ones are on their way to the Hub. The sender tries again.
    Backlog,
}

enum Route<'a> {
    Health,
    Hook {
        token: &'a str,
        url_secret: Option<&'a str>,
    },
    HookWrongMethod,
    NotFound,
}

/// Returns `true` iff every `%` in `input` is followed by two ASCII hex digits (RFC 3986).
pub(crate) fn has_valid_percent_encoding(input: &str) -> bool {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

fn route<'a>(method: &Method, path: &'a str) -> Route<'a> {
    if path == "/healthz" {
        return if method == Method::GET {
            Route::Health
        } else {
            Route::NotFound
        };
    }
    let Some(rest) = path.strip_prefix("/v1/hooks/") else {
        return Route::NotFound;
    };
    let mut parts = rest.split('/');
    let token = parts.next().unwrap_or_default();
    let url_secret = parts.next();
    if parts.next().is_some()
        || !is_valid_token(token)
        || url_secret.is_some_and(|s| !is_valid_url_secret(s))
    {
        return Route::NotFound;
    }
    if method != Method::POST {
        return Route::HookWrongMethod;
    }
    Route::Hook { token, url_secret }
}

impl WebhookIngress {
    pub fn new(
        table: RouteTable,
        uplink: Arc<dyn HubUplink>,
        clock: Arc<dyn Clock>,
        settings: IngressSettings,
    ) -> Self {
        Self {
            table,
            uplink,
            clock,
            settings,
            proxies: PolicyConfig::default(),
            load: Load::new(IngressLimits::default()),
        }
    }

    /// Takes a sender's address from the relay's trusted proxies (--trust-proxy-cidrs).
    pub fn with_proxies(mut self, proxies: PolicyConfig) -> Self {
        self.proxies = proxies;
        self
    }

    pub fn with_limits(mut self, limits: IngressLimits) -> Self {
        self.load = Load::new(limits);
        self
    }

    /// The routes this edge serves.
    pub fn table(&self) -> &RouteTable {
        &self.table
    }

    pub(super) fn uplink(&self) -> &Arc<dyn HubUplink> {
        &self.uplink
    }

    pub(super) fn store_deadline(&self) -> Duration {
        self.settings.store_deadline
    }

    pub(super) fn now_ms(&self) -> u64 {
        let now = self.clock.now().duration_since(UNIX_EPOCH);
        now.map_or(0, |d| d.as_millis() as u64)
    }

    /// Where a delivery goes now, with or without earlier ones that still wait. Those go first, also when nothing new is
    /// kept any more. Only a Hub too old to take them gets new ones ahead of them.
    fn way(&self, route: &Binding, earlier: bool) -> Way {
        let keeps = self.table.offline().ttl(route) > 0;
        match self.uplink.state(route) {
            UplinkState::Offline if keeps => Way::Keep,
            UplinkState::Offline | UplinkState::Refused => Way::Offline,
            UplinkState::Online => {
                if !earlier || !self.uplink.takes_kept(route) {
                    Way::Live
                } else if keeps {
                    Way::Keep
                } else {
                    Way::Backlog
                }
            }
        }
    }

    /// Serve one request. `peer` is the accepted TCP connection. The Hub sees its address, or the one a trusted proxy
    /// named.
    pub async fn handle<B>(&self, req: Request<B>, peer: Peer) -> Response<Body>
    where
        B: hyper::body::Body<Data = Bytes> + Send,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        if !has_valid_percent_encoding(req.uri().path())
            || req
                .uri()
                .query()
                .is_some_and(|q| !has_valid_percent_encoding(q))
        {
            return plain(StatusCode::BAD_REQUEST);
        }
        let (token, url_secret) = match route(req.method(), req.uri().path()) {
            Route::Health => {
                let mut response =
                    Response::new(Full::new(Bytes::from_static(HEALTHZ_BODY.as_bytes())).boxed());
                response
                    .headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                return response;
            }
            Route::NotFound => return plain(StatusCode::NOT_FOUND),
            Route::HookWrongMethod => {
                let mut r = plain(StatusCode::METHOD_NOT_ALLOWED);
                r.headers_mut()
                    .insert(hyper::header::ALLOW, HeaderValue::from_static("POST"));
                return r;
            }
            Route::Hook { token, url_secret } => (token.to_owned(), url_secret.map(str::to_owned)),
        };
        let sender = client_addr(&self.proxies, peer.remote, req.headers());
        let Some(_slot) = self.load.enter(addr_source_key(sender)) else {
            return busy();
        };
        // Before anything else: a token without a route reaches neither a Hub nor a quota.
        let token_hash = token_hash(&token);
        let Some(route) = self.table.lookup_hash(&token_hash, self.now_ms()) else {
            return plain(StatusCode::NOT_FOUND);
        };

        // Custom-domain tenancy: the request's Host must be the one this token was registered for. A token
        // presented on another tenant's domain is indistinguishable from an unknown token.
        let host = match req.headers().get_all(HOST).iter().count() {
            0 => req.uri().authority().map(|a| a.as_str().to_owned()),
            1 => req
                .headers()
                .get(HOST)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
            _ => return plain(StatusCode::BAD_REQUEST),
        };
        if host.as_deref().and_then(normalize_host).as_deref() != Some(route.host.as_str()) {
            return plain(StatusCode::NOT_FOUND);
        }

        // Header hygiene, as the host's own ingress: no internal header, ASCII values only, no repeated names.
        let mut seen = HashSet::new();
        let mut headers = BTreeMap::new();
        for (name, value) in req.headers() {
            let lower = name.as_str();
            if lower.starts_with("x-goat-internal-") {
                return plain(StatusCode::BAD_REQUEST);
            }
            let Ok(value) = value.to_str() else {
                return plain(StatusCode::BAD_REQUEST);
            };
            if !seen.insert(lower.to_owned()) {
                return plain(StatusCode::BAD_REQUEST);
            }
            if DROPPED_HEADERS.contains(&lower) {
                continue;
            }
            // Bearer credentials are forwarded through the hosted relay only on explicit opt-in, and never logged.
            if lower == "authorization" && !route.bearer_opt_in {
                continue;
            }
            headers.insert(lower.to_owned(), value.to_owned());
        }

        let cap = route.max_body_bytes as usize;
        let mut expected = cap;
        if let Some(len) = req.headers().get(CONTENT_LENGTH) {
            match len.to_str().ok().and_then(|v| v.parse::<u64>().ok()) {
                Some(len) if len > cap as u64 => return ack_response(EdgeAck::Rejected(413), None),
                Some(len) => expected = len as usize,
                None => return plain(StatusCode::BAD_REQUEST),
            }
        }

        if route.state != RouteState::Active {
            return ack_response(EdgeAck::HubOffline, Some("migrating"));
        }
        let refusal = |way: &Way| {
            let code = match way {
                Way::Live | Way::Keep => return None,
                Way::Backlog => "offline_backlog",
                Way::Offline if route.portable => "hub_offline",
                Way::Offline => "hub_webhook_pinned_offline",
            };
            Some(ack_response(EdgeAck::HubOffline, Some(code)))
        };
        // Refused before the body is read when there is no way or no room.
        let way = self.way(&route, self.table.offline().has_earlier(&token_hash));
        if let Some(refused) = refusal(&way) {
            return refused;
        }
        if matches!(way, Way::Keep)
            && let Err(why) = self.table.offline().room(&token_hash, &route.account_id, 1)
        {
            return not_kept_response(why);
        }
        let Some(memory) = self.load.body(expected) else {
            return busy();
        };

        let query = req.uri().query().unwrap_or_default().to_owned();
        let body = Limited::new(req.into_body(), cap);
        let body = match tokio::time::timeout(self.settings.body_read_timeout, body.collect()).await
        {
            Err(_) => return plain(StatusCode::REQUEST_TIMEOUT),
            Ok(Err(err)) if err.is::<LengthLimitError>() => {
                return ack_response(EdgeAck::Rejected(413), None);
            }
            Ok(Err(_)) => return plain(StatusCode::BAD_REQUEST),
            Ok(Ok(collected)) => collected.to_bytes(),
        };

        // The registration may have changed while the body streamed in (an ingress hold, a token rotation or a
        // re-bind). Re-read it and frame the delivery only for the binding that holds now; anything else is a
        // retryable 503. The Hub stays the authority: a fenced or re-bound Hub refuses the store by itself.
        let now = self.table.lookup_hash(&token_hash, self.now_ms());
        if now.as_ref() != Some(&route) {
            return ack_response(EdgeAck::HubOffline, Some("migrating"));
        }
        // So may the Hub's connection and what waits for it. Looking at both, the time of arrival and the place behind
        // the others are one step, or a request could pass one that was decided before it.
        let ((way, received_at_ms), place) = self.table.offline().decide(&token_hash, |earlier| {
            let way = self.way(&route, earlier);
            let keep = matches!(way, Way::Keep);
            ((way, self.now_ms()), keep)
        });
        if let Some(refused) = refusal(&way) {
            return refused;
        }
        let delivery = Delivery {
            webhook_id: route.webhook_id.clone(),
            hub_epoch: route.hub_epoch,
            url_secret,
            headers,
            // The Hub records the delivery under its own route: neither the token nor a URL secret is persisted.
            path: format!("/v1/hooks/{}", route.webhook_id),
            query,
            body_b64: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&body),
            peer_ip: sender.ip.to_string(),
            received_at_ms,
        };
        if let Some(mut place) = place {
            let table = self.table.clone();
            // In a task of its own: a sender that hangs up while it waits must not let the next one pass those before it.
            let kept = tokio::spawn(async move {
                place.turn().await;
                let written = tokio::task::spawn_blocking(move || {
                    let _held = (place, memory);
                    table
                        .offline()
                        .keep(&token_hash, &route, &delivery, received_at_ms, || {
                            table.lookup_hash(&token_hash, received_at_ms).is_some()
                        })
                });
                written.await.unwrap_or(Err(NotKept::Storage))
            });
            return match kept.await.unwrap_or(Err(NotKept::Storage)) {
                Ok(()) => kept_response(self.table.offline().accepted_status()),
                Err(why) => not_kept_response(why),
            };
        }
        let stored = self.uplink.store(Arc::clone(&route), delivery, None);
        match tokio::time::timeout(self.settings.store_deadline, stored).await {
            Ok(Ok(HubReply { ack, reason })) => {
                let ack = match ack {
                    EdgeAck::Rejected(code) if !is_allowed_rejection(code) => {
                        EdgeAck::Rejected(503)
                    }
                    ack => ack,
                };
                ack_response(ack, reason.map(|r| r.as_str()))
            }
            Ok(Err(UplinkClosed)) => ack_response(EdgeAck::HubOffline, None),
            Err(_) => ack_response(EdgeAck::HubStoreTimeout, None),
        }
    }
}

// Keep the Body alias's error type pinned: a change there must revisit how responses are built.
const _: fn(Body) -> http_body_util::combinators::BoxBody<Bytes, Infallible> = |b| b;
