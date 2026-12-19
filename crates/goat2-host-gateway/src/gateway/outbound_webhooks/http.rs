//! The authenticated outbound webhook subscription API (B-07), mounted by the host next to the
//! other gateway administration routes (bearer UI token):
//!
//! - `GET /api/gateway/outbound-webhooks`: list subscriptions (URL origin only, never secrets);
//! - `POST /api/gateway/outbound-webhooks`: create (`{name?, url, events, secret?, enabled?}`); a
//!   generated signing secret is returned once in this response;
//! - `PATCH /api/gateway/outbound-webhooks/{id}`: `{enabled}`;
//! - `DELETE /api/gateway/outbound-webhooks/{id}`;
//! - `GET /api/gateway/outbound-webhooks/{id}/deliveries?limit=`: the delivery log, newest first.
//!
//! Every response is `Cache-Control: no-store` (a create response carries a secret; listings are
//! per-request state). Errors are `{"error": <code>}`.

use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::json;

use super::{CreateSubscription, OutboundWebhookDispatcher, OutboundWebhookError};

/// Largest accepted administration request body.
const MAX_ADMIN_BODY_BYTES: usize = 16 * 1024;
/// Deliveries a listing returns when the caller names no limit.
const DEFAULT_DELIVERY_LIMIT: usize = 50;

#[derive(Clone)]
struct OutboundHttp {
    dispatcher: Arc<OutboundWebhookDispatcher>,
    token: String,
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|v| goat2_host_kit::util::token_eq(v, token))
}

fn error_response(error: &OutboundWebhookError) -> Response {
    let status = match error {
        OutboundWebhookError::NotFound => StatusCode::NOT_FOUND,
        e if e.is_client_error() => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "error": error.code() }))).into_response()
}

fn bad_request(code: &'static str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": code }))).into_response()
}

async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The subscription API over `dispatcher`, guarded by the bearer `token`.
pub fn router(dispatcher: Arc<OutboundWebhookDispatcher>, token: String) -> Router {
    Router::new()
        .route(
            "/api/gateway/outbound-webhooks",
            get(list_subscriptions).post(create_subscription),
        )
        .route(
            "/api/gateway/outbound-webhooks/{id}",
            axum::routing::patch(update_subscription).delete(delete_subscription),
        )
        .route(
            "/api/gateway/outbound-webhooks/{id}/deliveries",
            get(list_deliveries),
        )
        .layer(axum::middleware::map_response(no_store))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_ADMIN_BODY_BYTES))
        .with_state(OutboundHttp { dispatcher, token })
}

async fn list_subscriptions(State(s): State<OutboundHttp>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match s.dispatcher.list_subscriptions() {
        Ok(list) => Json(json!({ "subscriptions": list })).into_response(),
        Err(error) => error_response(&error),
    }
}

async fn create_subscription(
    State(s): State<OutboundHttp>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(input) = serde_json::from_slice::<CreateSubscription>(&body) else {
        return bad_request("invalid_body");
    };
    match s.dispatcher.create_subscription(input) {
        Ok(created) => (StatusCode::CREATED, Json(created)).into_response(),
        Err(error) => error_response(&error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateSubscription {
    enabled: bool,
}

async fn update_subscription(
    State(s): State<OutboundHttp>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(input) = serde_json::from_slice::<UpdateSubscription>(&body) else {
        return bad_request("invalid_body");
    };
    match s.dispatcher.set_enabled(&id, input.enabled) {
        Ok(view) => Json(view).into_response(),
        Err(error) => error_response(&error),
    }
}

async fn delete_subscription(
    State(s): State<OutboundHttp>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match s.dispatcher.delete_subscription(&id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error_response(&error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliveryQuery {
    limit: Option<usize>,
}

async fn list_deliveries(
    State(s): State<OutboundHttp>,
    headers: HeaderMap,
    Path(id): Path<String>,
    query: Result<Query<DeliveryQuery>, QueryRejection>,
) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(Query(query)) = query else {
        return bad_request("invalid_query");
    };
    let limit = query.limit.unwrap_or(DEFAULT_DELIVERY_LIMIT);
    match s.dispatcher.deliveries(&id, limit) {
        Ok(list) => Json(json!({ "deliveries": list })).into_response(),
        Err(error) => error_response(&error),
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
