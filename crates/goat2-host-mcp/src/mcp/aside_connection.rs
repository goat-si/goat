//! What Aside's own connection ([crate::auth::ClientTokenMode::AsideConnection]) may ask at the MCP endpoint.
//!
//! Its token alone can only list tools. A tool call also has to name a running turn ([super::aside_turn::call_as]).
//! Protection between programs of the same user on the same computer is limited, and a raw tunnel to the port looks local.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use rmcp::transport::streamable_http_server::StreamableHttpServerConfig;
use serde_json::{Value, json};

use super::http::is_from_this_computer;

/// Everything else is refused, also what a later version of the protocol adds.
const METHODS: &[&str] = &[
    "initialize",
    "notifications/initialized",
    "server/discover",
    "ping",
    "tools/list",
    "tools/call",
];

/// The request when it may go on, else its answer.
pub(super) async fn admit(req: Request<Body>) -> Result<Request<Body>, Response> {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>();
    let is_local = peer.is_some_and(|ConnectInfo(peer)| peer.ip().to_canonical().is_loopback())
        && is_from_this_computer(req.headers())
        // A web page always sends one.
        && !req.headers().contains_key(header::ORIGIN);
    if !is_local {
        let why = "Aside's connection to GOAT works only from this computer.";
        return Err((StatusCode::FORBIDDEN, why).into_response());
    }
    if req.method() != Method::POST {
        return Err(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    let (mut parts, body) = req.into_parts();
    let limit = StreamableHttpServerConfig::default().max_request_body_bytes;
    let body = axum::body::to_bytes(body, limit).await;
    let body = body.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE.into_response())?;
    let message: Value =
        serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST.into_response())?;
    if !message.is_object() {
        return Err(StatusCode::BAD_REQUEST.into_response());
    }
    let method = message.get("method").and_then(Value::as_str);
    if !method.is_some_and(|method| METHODS.contains(&method)) {
        return Err(match message.get("id") {
            Some(id) => axum::Json(json!({ "jsonrpc": "2.0", "id": id, "error": {
                "code": -32601, "message": "Aside's connection to GOAT can only list and call tools." } }))
            .into_response(),
            None => StatusCode::ACCEPTED.into_response(),
        });
    }
    // What was checked is what goes on, also when a key came twice.
    parts.headers.remove(header::CONTENT_LENGTH);
    Ok(Request::from_parts(parts, Body::from(message.to_string())))
}
