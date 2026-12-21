//! The isolated public webhook router: `POST /v1/hooks/{opaque_token}` (optionally `/{url_secret}`) and
//! `GET /healthz`, nothing else. No relay socket, account room, admin, share or gateway route is reachable here.

use std::collections::{BTreeMap, HashSet};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine as _;
use bytes::Bytes;
use futures_util::future::BoxFuture;
use http_body_util::{BodyExt as _, Full, LengthLimitError, Limited};
use hyper::header::{CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderValue, RETRY_AFTER};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};

use super::registry::RegistrationTable;
use super::wire::{
    Delivery, EdgeAck, RETRY_AFTER_SECS, is_valid_token, is_valid_url_secret, normalize_host,
};
use crate::clock::Clock;
use crate::service::{Body, Peer};

/// Default time the edge waits for the Hub's durable commit.
pub const DEFAULT_STORE_DEADLINE: Duration = Duration::from_millis(5_000);
/// Lower bound of the store deadline.
pub const MIN_STORE_DEADLINE: Duration = Duration::from_millis(2_000);
/// Upper bound of the store deadline.
pub const MAX_STORE_DEADLINE: Duration = Duration::from_millis(10_000);
/// How long reading one request body may take.
pub const DEFAULT_BODY_READ_TIMEOUT: Duration = Duration::from_secs(30);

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
}

/// The uplink went away before the Hub answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UplinkClosed;

/// The relay's path to a Hub node (the Pen framing over the node's relay socket; wired by the relay core in
/// Stage 2). `store` resolves when the Hub has durably committed the delivery (or refused it), never later.
pub trait HubUplink: Send + Sync {
    fn state(&self, hub_node_id: &str) -> UplinkState;
    fn store(
        &self,
        hub_node_id: &str,
        delivery: Delivery,
    ) -> BoxFuture<'static, Result<EdgeAck, UplinkClosed>>;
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
    table: RegistrationTable,
    uplink: Arc<dyn HubUplink>,
    clock: Arc<dyn Clock>,
    settings: IngressSettings,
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

enum Route<'a> {
    Health,
    Hook {
        token: &'a str,
        url_secret: Option<&'a str>,
    },
    HookWrongMethod,
    NotFound,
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
        table: RegistrationTable,
        uplink: Arc<dyn HubUplink>,
        clock: Arc<dyn Clock>,
        settings: IngressSettings,
    ) -> Self {
        Self {
            table,
            uplink,
            clock,
            settings,
        }
    }

    /// The registration table this edge serves.
    pub fn table(&self) -> &RegistrationTable {
        &self.table
    }

    /// Serve one request. `peer` is the accepted TCP connection; its address is the only client address the Hub
    /// ever sees.
    pub async fn handle<B>(&self, req: Request<B>, peer: Peer) -> Response<Body>
    where
        B: hyper::body::Body<Data = Bytes> + Send,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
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
        let Some(entry) = self.table.lookup(&token) else {
            return plain(StatusCode::NOT_FOUND);
        };
        let reg = &entry.registration;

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
        if host.as_deref().and_then(normalize_host).as_deref() != Some(reg.normalized_host.as_str())
        {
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
            if lower == "authorization" && !reg.hosted_relay_bearer_opt_in {
                continue;
            }
            headers.insert(lower.to_owned(), value.to_owned());
        }

        let cap = reg.max_body_bytes as usize;
        if let Some(len) = req.headers().get(CONTENT_LENGTH) {
            match len.to_str().ok().and_then(|v| v.parse::<u64>().ok()) {
                Some(len) if len > cap as u64 => return ack_response(EdgeAck::Rejected(413), None),
                Some(_) => {}
                None => return plain(StatusCode::BAD_REQUEST),
            }
        }

        if entry.state == super::registry::BindingState::Migrating {
            return ack_response(EdgeAck::HubOffline, Some("migrating"));
        }
        if self.uplink.state(&reg.hub_node_id) == UplinkState::Offline {
            let code = if reg.portable {
                "hub_offline"
            } else {
                "hub_webhook_pinned_offline"
            };
            return ack_response(EdgeAck::HubOffline, Some(code));
        }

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

        let received_at_ms = self
            .clock
            .now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        // The registration may have changed while the body streamed in (an ingress hold, a token rotation or a
        // re-bind). Re-read it and frame the delivery only for the binding that holds now; anything else is a
        // retryable 503. The Hub stays the authority: a fenced or re-bound Hub refuses the store by itself.
        let current = self.table.lookup(&token);
        let unchanged = current.as_ref().is_some_and(|now| {
            now.state == super::registry::BindingState::Active
                && now.registration.hub_epoch == reg.hub_epoch
                && now.registration.hub_node_id == reg.hub_node_id
        });
        if !unchanged {
            return ack_response(EdgeAck::HubOffline, Some("migrating"));
        }
        let delivery = Delivery {
            webhook_id: reg.webhook_id.clone(),
            hub_epoch: reg.hub_epoch,
            url_secret,
            headers,
            // The Hub records the delivery under its own route: neither the token nor a URL secret is persisted.
            path: format!("/v1/hooks/{}", reg.webhook_id),
            query,
            body_b64: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&body),
            peer_ip: peer.remote.ip().to_string(),
            received_at_ms,
        };
        let stored = self.uplink.store(&reg.hub_node_id, delivery);
        match tokio::time::timeout(self.settings.store_deadline, stored).await {
            Ok(Ok(ack)) => ack_response(ack, None),
            Ok(Err(UplinkClosed)) => ack_response(EdgeAck::HubOffline, None),
            Err(_) => ack_response(EdgeAck::HubStoreTimeout, None),
        }
    }
}

// Keep the Body alias's error type pinned: a change there must revisit how responses are built.
const _: fn(Body) -> http_body_util::combinators::BoxBody<Bytes, Infallible> = |b| b;
