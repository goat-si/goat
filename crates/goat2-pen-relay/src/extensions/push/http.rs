//! The HTTP surface of the push service (`pen/internal/relayserver/push_http.go`):
//!
//! ```text
//! PUT    /v1/push/devices/{deviceId}  a phone registers or refreshes a token (body signed, pen-push/1 register)
//! DELETE /v1/push/devices/{deviceId}  the phone removes it (headers signed, pen-push/1 unregister)
//! POST   /v1/push/notify              a host rings the doorbell (body signed, pen-push/1, /2 or /3 notify)
//! ```
//!
//! Every request carries a relay entitlement (`Authorization: Bearer` or `X-Pen-Entitlement`) whose account id is the
//! request's account, as account rooms do. Notify needs a host-scoped entitlement whose node id is the signing key's
//! node id. The entitlement is read through the [`EntitlementGate`] port, which P3-A's wiring implements over P3-C's
//! verifier.
//!
//! The entry point is [`serve_push`], which P3-A's public router calls for every path under `/v1/push/`
//! ([`crate::route::Route::Push`]). Every answer carries `cache-control: no-store`; refusals are Go's `http.Error`
//! (plain text, the message and a newline).

use std::sync::Arc;

use bytes::{Buf, Bytes};
use http_body_util::{BodyExt, Full};
use hyper::header::{
    ALLOW, CACHE_CONTROL, CONTENT_TYPE, HeaderName, HeaderValue, RETRY_AFTER,
    X_CONTENT_TYPE_OPTIONS,
};
use hyper::{Method, Request, Response, StatusCode};

use crate::extensions::EntitlementGate;
use crate::extensions::push::service::PushService;
use crate::extensions::push::service::valid::valid_push_device_id;
use crate::service::{Body, Peer};

mod handlers;
mod messages;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_notify;
#[cfg(test)]
mod tests_routing;
#[cfg(test)]
mod tests_sealed;
#[cfg(test)]
mod tests_store;

pub use messages::{
    PushNotifyRequest, push_notify_message, push_notify_message_v2, push_register_message,
    push_unregister_message,
};

/// `pushDevicesPrefix`.
pub const PUSH_DEVICES_PREFIX: &str = "/v1/push/devices/";
/// `pushNotifyPath`.
pub const PUSH_NOTIFY_PATH: &str = "/v1/push/notify";
/// `maxPushRegisterBody`: a longer register body is refused 413.
pub const MAX_PUSH_REGISTER_BODY: usize = 4 << 10;
/// `maxPushNotifyBody`: sixteen sealed envelopes of the largest size fit.
pub const MAX_PUSH_NOTIFY_BODY: usize = 64 << 10;

/// `servePush` (`push_http.go:131-164`): routes one request under `/v1/push/`.
///
/// `push` is the relay's push service (Go's `Server.Push`); without one every push path is 404. `gate` is the
/// relay's entitlement verifier and the `Server` helpers around it; `peer` is the connection (for the per-source
/// limits and the request origin). The path is percent-decoded here as Go's `URL.Path` is, so an escaped device id
/// is the plain one. Bodies are read up to the route's limit and no further. The blocking store work runs on tokio's
/// blocking pool, so the returned future is `Send` and never blocks a runtime thread on a disk.
pub async fn serve_push<B>(
    push: Option<&Arc<PushService>>,
    gate: &dyn EntitlementGate,
    req: Request<B>,
    peer: Peer,
) -> Response<Body>
where
    B: hyper::body::Body + Send,
    B::Data: Send,
{
    let Some(push) = push else {
        return text(StatusCode::NOT_FOUND, "not found");
    };
    // Go's server answers a path with a bad escape 400 before any handler runs.
    let Some(path) = decode_path(req.uri().path()) else {
        return text(StatusCode::BAD_REQUEST, "bad request");
    };
    if path == PUSH_NOTIFY_PATH.as_bytes() {
        if req.method() != Method::POST {
            return with_header(
                text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
                ALLOW,
                "POST",
            );
        }
        return handlers::notify(push, gate, req, peer).await;
    }
    let Some(device) = path.strip_prefix(PUSH_DEVICES_PREFIX.as_bytes()) else {
        return text(StatusCode::NOT_FOUND, "not found");
    };
    let device_id = match std::str::from_utf8(device) {
        Ok(d) if valid_push_device_id(d) => d.to_string(),
        _ => return text(StatusCode::BAD_REQUEST, "bad device id"),
    };
    match *req.method() {
        Method::PUT => handlers::register(push, gate, req, peer, device_id).await,
        Method::DELETE => handlers::unregister(push, gate, req, peer, device_id).await,
        _ => with_header(
            text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
            ALLOW,
            "PUT, DELETE",
        ),
    }
}

/// Go's path unescape (`url.PathUnescape` semantics for `URL.Path`): `%XX` decoded, `+` kept; a bad escape is None.
fn decode_path(raw: &str) -> Option<Vec<u8>> {
    fn hex(c: u8) -> Option<u8> {
        char::from(c)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    }
    let b = raw.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hi = hex(*b.get(i + 1)?)?;
            let lo = hex(*b.get(i + 2)?)?;
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

fn full(b: impl Into<Bytes>) -> Body {
    Full::new(b.into()).boxed()
}

/// A response with `cache-control: no-store`, which `servePush` sets before anything else.
fn respond(status: StatusCode, body: Body) -> Response<Body> {
    let mut r = Response::new(body);
    *r.status_mut() = status;
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Go's `http.Error(w, msg, status)`.
fn text(status: StatusCode, msg: &str) -> Response<Body> {
    let mut r = respond(status, full(format!("{msg}\n")));
    let h = r.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    r
}

/// Go's `json.NewEncoder(w).Encode(v)` after `content-type: application/json`: the JSON and a newline.
fn json(status: StatusCode, mut body: Vec<u8>) -> Response<Body> {
    body.push(b'\n');
    let mut r = respond(status, full(body));
    r.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r
}

fn with_header(mut r: Response<Body>, name: HeaderName, value: &'static str) -> Response<Body> {
    r.headers_mut()
        .insert(name, HeaderValue::from_static(value));
    r
}

/// 429 with `Retry-After: 1`.
fn too_many_requests() -> Response<Body> {
    with_header(
        text(StatusCode::TOO_MANY_REQUESTS, "too many requests"),
        RETRY_AFTER,
        "1",
    )
}

/// `readPushBody`: at most `max` bytes; a longer body is 413 "body too large", a broken one 400 "bad body".
async fn read_body<B>(body: B, max: usize) -> Result<Vec<u8>, Response<Body>>
where
    B: hyper::body::Body,
{
    let mut body = Box::pin(body);
    let mut buf = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(frame) = frame else {
            return Err(text(StatusCode::BAD_REQUEST, "bad body"));
        };
        let Ok(mut data) = frame.into_data() else {
            continue;
        };
        if buf.len() + data.remaining() > max {
            return Err(text(StatusCode::PAYLOAD_TOO_LARGE, "body too large"));
        }
        while data.has_remaining() {
            let chunk = data.chunk();
            let n = chunk.len();
            buf.extend_from_slice(chunk);
            data.advance(n);
        }
    }
    Ok(buf)
}

#[cfg(test)]
mod path_tests {
    use super::decode_path;

    #[test]
    fn p3d_paths_decode_as_gos_url_path() {
        assert_eq!(
            decode_path("/v1/push/devices/dev%2D1").as_deref(),
            Some(&b"/v1/push/devices/dev-1"[..])
        );
        assert_eq!(decode_path("/a+b%2fc").as_deref(), Some(&b"/a+b/c"[..]));
        assert_eq!(decode_path("/%e2%82%ac").as_deref(), Some("/€".as_bytes()));
        for bad in ["/%", "/%2", "/%zz", "/%2g"] {
            assert_eq!(decode_path(bad), None, "{bad}");
        }
    }
}
