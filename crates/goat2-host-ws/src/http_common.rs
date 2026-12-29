//! What the HTTP surfaces of this crate share: who may call, the CORS preflight, the headers every answer carries, the
//! shape of an error, and how another machine's answer is passed on.
//!
//! - A surface that a window on this machine calls has a UI token and an [HttpGuard]. A phone or peer router has
//!   neither: its own gate ran before, and its answers carry no origin.
//! - Every answer made here is no-store, refusals and preflights too, and names the origin only when the guard allows it.
//! - The primitives (constant-time token check, bounded read, header writers) are in [crate::account_http].

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::{PeerHttpRequest, PeerHttpResponse, proxy_peer_http};

/// How a surface writes an error. Clients read these shapes, so a surface keeps the one it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorEnvelope {
    /// {"error":{"code","message"}}
    Nested,
    /// {"code","message"}
    Flat,
    /// The status alone, with an empty body.
    StatusOnly,
}

/// The state of an HTTP surface: who may call it, from which origins, and how it words a refusal.
pub(crate) trait HttpSurfaceGuard {
    const ENVELOPE: ErrorEnvelope;
    /// The message of a 401.
    const UNAUTHORIZED: &'static str = "Missing or invalid host UI bearer token.";

    /// The origin guard. None only on a phone or peer router.
    fn http_guard(&self) -> Option<&HttpGuard>;
    /// The token a caller must send. None only on a phone or peer router, whose own gate ran before.
    fn ui_token(&self) -> Option<&str>;
}

/// A finished refusal, so that a handler can leave with `?`. Only answers that went through [finish_no_store] go in.
pub(crate) struct Refused(Box<Response>);

/// What a handler answers.
pub(crate) type HttpAnswer = Result<Response, Refused>;

impl From<Response> for Refused {
    fn from(response: Response) -> Self {
        Self(Box::new(response))
    }
}

impl From<Box<Response>> for Refused {
    fn from(response: Box<Response>) -> Self {
        Self(response)
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        *self.0
    }
}

/// Whether the caller may use this surface. A surface with a guard but no token lets nobody in.
pub(crate) fn is_authorized<S: HttpSurfaceGuard>(s: &S, headers: &HeaderMap) -> bool {
    match s.ui_token() {
        Some(token) => auth_ok(headers, token),
        None => s.http_guard().is_none(),
    }
}

/// [is_authorized], or the surface's 401. Handlers ask before they read a body.
pub(crate) fn check_bearer_auth<S: HttpSurfaceGuard>(
    s: &S,
    headers: &HeaderMap,
) -> Result<(), Box<Response>> {
    if is_authorized(s, headers) {
        return Ok(());
    }
    Err(Box::new(unauthorized(s, headers)))
}

pub(crate) fn unauthorized<S: HttpSurfaceGuard>(s: &S, headers: &HeaderMap) -> Response {
    let status = StatusCode::UNAUTHORIZED;
    error_json(s, headers, status, "unauthorized", S::UNAUTHORIZED)
}

/// The answer to a CORS preflight: 403 for an origin the guard does not allow.
pub(crate) fn preflight<S: HttpSurfaceGuard>(
    s: &S,
    headers: &HeaderMap,
    methods: &'static str,
    allowed_headers: &'static str,
) -> Response {
    let mut response = match s.http_guard() {
        Some(guard) => cors_preflight_response(guard, headers, methods, allowed_headers),
        None => StatusCode::NO_CONTENT.into_response(),
    };
    attach_no_store_headers(&mut response);
    response
}

/// Makes an answer no-store and lets the caller's origin read it when the guard allows that origin.
pub(crate) fn finish_no_store<S: HttpSurfaceGuard>(
    s: &S,
    headers: &HeaderMap,
    mut response: Response,
) -> Response {
    attach_no_store_headers(&mut response);
    allow_origin(s, headers, &mut response);
    response
}

/// The origin part of [finish_no_store], for an answer that keeps its own cache rule.
pub(crate) fn allow_origin<S: HttpSurfaceGuard>(
    s: &S,
    headers: &HeaderMap,
    response: &mut Response,
) {
    if let Some(guard) = s.http_guard() {
        attach_origin_cors(guard, headers, response);
    }
}

/// A finished 200 with a JSON body.
pub(crate) fn ok_json<S: HttpSurfaceGuard>(
    s: &S,
    headers: &HeaderMap,
    body: impl Serialize,
) -> Response {
    finish_no_store(s, headers, json_response(StatusCode::OK, body))
}

/// A finished error in the surface's own shape.
pub(crate) fn error_json<S: HttpSurfaceGuard>(
    s: &S,
    headers: &HeaderMap,
    status: StatusCode,
    code: &str,
    message: &str,
) -> Response {
    let error = json!({ "code": code, "message": message });
    let response = match S::ENVELOPE {
        ErrorEnvelope::Nested => json_response(status, json!({ "error": error })),
        ErrorEnvelope::Flat => json_response(status, error),
        ErrorEnvelope::StatusOnly => status.into_response(),
    };
    finish_no_store(s, headers, response)
}

/// The body, or the finished 413 every surface shares.
pub(crate) async fn read_bounded<S: HttpSurfaceGuard>(
    s: &S,
    headers: &HeaderMap,
    body: Body,
    max_bytes: usize,
) -> Result<Bytes, Box<Response>> {
    read_bounded_body(headers, body, max_bytes)
        .await
        .map_err(|response| Box::new(finish_no_store(s, headers, *response)))
}

/// The JSON body. `refuse` words the answer to one that does not parse, because surfaces differ in it.
pub(crate) async fn read_bounded_json<S: HttpSurfaceGuard, T: DeserializeOwned>(
    s: &S,
    headers: &HeaderMap,
    body: Body,
    max_bytes: usize,
    refuse: impl FnOnce(serde_json::Error) -> Response,
) -> Result<T, Box<Response>> {
    let bytes = read_bounded(s, headers, body, max_bytes).await?;
    serde_json::from_slice(&bytes)
        .map_err(|error| Box::new(finish_no_store(s, headers, refuse(error))))
}

/// Which answers of a peer mean that its GOAT does not have the route yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outdated {
    /// A 404 that is not JSON: its router answered, not its handler.
    NotFoundWithoutJson,
    /// Any 404, 405 or 501.
    MissingRoute,
    /// [Outdated::MissingRoute], except a 404 whose body names an error code.
    MissingRouteWithoutCode,
}

/// What a surface does with a peer's body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerBody {
    /// Passes on JSON. Anything else is a 502 with this message.
    Json(&'static str),
    /// Passes on the bytes under the peer's own content type.
    AsSent,
}

/// How a surface reads a peer's answer. The surfaces differ on purpose: one passes on a peer's 403, another says itself
/// that this machine may not manage that one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PeerPolicy<'a> {
    /// The message for a peer's 403. None passes the peer's own answer on.
    pub(crate) forbidden: Option<&'static str>,
    pub(crate) outdated: Outdated,
    pub(crate) outdated_message: &'a str,
    pub(crate) body: PeerBody,
}

impl<'a> PeerPolicy<'a> {
    /// Passes on whatever JSON the peer sent, its refusals too.
    pub(crate) fn pass_json(outdated_message: &'a str) -> Self {
        Self {
            forbidden: None,
            outdated: Outdated::NotFoundWithoutJson,
            outdated_message,
            body: PeerBody::Json("The remote machine returned an invalid response."),
        }
    }
}

fn is_outdated(resp: &PeerHttpResponse, rule: Outdated) -> bool {
    let not_found = resp.status == StatusCode::NOT_FOUND;
    let missing = matches!(
        resp.status,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
    );
    match rule {
        Outdated::NotFoundWithoutJson => {
            let json = resp
                .content_type
                .as_deref()
                .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));
            not_found && !json
        }
        Outdated::MissingRoute => missing,
        Outdated::MissingRouteWithoutCode => {
            let coded = || {
                serde_json::from_slice::<Value>(&resp.body)
                    .is_ok_and(|body| body.pointer("/error/code").is_some_and(Value::is_string))
            };
            missing && !(not_found && coded())
        }
    }
}

/// A peer's answer as this surface passes it on.
pub(crate) fn finish_peer_json<S: HttpSurfaceGuard>(
    s: &S,
    headers: &HeaderMap,
    resp: PeerHttpResponse,
    policy: &PeerPolicy<'_>,
) -> Response {
    if let Some(message) = policy.forbidden
        && resp.status == StatusCode::FORBIDDEN
    {
        return error_json(s, headers, resp.status, "remote_forbidden", message);
    }
    if is_outdated(&resp, policy.outdated) {
        let status = StatusCode::NOT_IMPLEMENTED;
        return error_json(
            s,
            headers,
            status,
            "remote_outdated",
            policy.outdated_message,
        );
    }
    let bad = |message| error_json(s, headers, StatusCode::BAD_GATEWAY, "remote_error", message);
    match policy.body {
        PeerBody::Json(invalid) => match serde_json::from_slice::<Value>(&resp.body) {
            Ok(value) => finish_no_store(s, headers, json_response(resp.status, value)),
            Err(_) => bad(invalid),
        },
        PeerBody::AsSent => {
            let content_type = resp.content_type.as_deref().unwrap_or("application/json");
            Response::builder()
                .status(resp.status)
                .header(header::CONTENT_TYPE, content_type)
                .body(Body::from(resp.body))
                .map_or_else(
                    |_| bad("Invalid remote response."),
                    |response| finish_no_store(s, headers, response),
                )
        }
    }
}

/// Asks another machine and passes its answer on, or says why there was none.
pub(crate) async fn relay_peer_json<S: HttpSurfaceGuard>(
    s: &S,
    headers: &HeaderMap,
    host: &dyn WsHost,
    machine_id: &str,
    request: PeerHttpRequest<'_>,
    policy: &PeerPolicy<'_>,
) -> Response {
    match proxy_peer_http(host, machine_id, request).await {
        Ok(resp) => finish_peer_json(s, headers, resp, policy),
        Err(err) => error_json(s, headers, err.status(), err.code(), err.message()),
    }
}

#[cfg(test)]
#[path = "http_common_tests.rs"]
mod tests;
