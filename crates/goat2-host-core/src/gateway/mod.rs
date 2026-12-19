//! External gateway primitives: read-only guest share links and authenticated inbound webhooks.

// Moved to goat2-host-gateway (PART_HOT Wave 1b): share_links, store, webhooks and the private
// outbox live there, and `crate::gateway::...` and `goat2_host::gateway::...` keep resolving.
// This file stays in the facade because `production` and its routes take a whole `Host`.
pub use goat2_host_gateway::gateway::*;

use crate::core::Host;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use goat2_contracts::{GuestShareCreateInput, LogEvent, TurnItemBody, WebhookIngressConfig};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Clone)]
struct GatewayHttp {
    host: Host,
    token: String,
    webhooks: Arc<webhooks::WebhookIngressGateway>,
    shares: Arc<share_links::GuestShareService>,
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|v| crate::util::token_eq(v, token))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegisterWebhook {
    config: WebhookIngressConfig,
    secret: String,
    #[serde(default)]
    scheme: webhooks::RegistrationScheme,
}

/// Construct the production gateway and its public ingress and authenticated administration.
pub fn production(
    host: &Host,
    token: String,
) -> Result<(Router, Arc<store::GatewayStore>), String> {
    let data = &host.options().data_dir;
    let secrets = crate::secrets::FileSecretStore::open(data.join("secrets"))
        .map_err(|e| e.kind().to_owned())?;
    let key =
        share_links::GuestShareSigningKey::from_secret_store(&secrets, "gateway-share-signing")
            .map_err(|_| "gateway signing key unavailable".to_owned())?;
    let db = Arc::new(
        store::GatewayStore::open_with_secrets(data.join("gateway.sqlite"), secrets)
            .map_err(|e| e.kind().to_owned())?,
    );
    let clock: share_links::ClockFn = Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    });
    let webhooks = Arc::new(
        webhooks::WebhookIngressGateway::with_store(clock.clone(), db.clone())
            .map_err(|e| e.to_string())?
            .with_approval_values(host.inner.secrets.approval_values().clone()),
    );
    crate::scheduled_tasks::gateway_sync::install(host.scheduled_tasks(), &webhooks, &db, &clock);
    let shares = Arc::new(
        share_links::GuestShareService::with_store(key, clock, db.clone())
            .map_err(|e| e.to_string())?
            .with_approval_values(host.inner.secrets.approval_values().clone()),
    );
    let state = GatewayHttp {
        host: host.clone(),
        token,
        webhooks,
        shares,
    };
    let router = Router::new()
        .route("/api/gateway/webhooks", post(register))
        .route("/api/gateway/shares", post(issue_share))
        .route("/api/gateway/shares/{share_id}/revoke", post(revoke_share))
        .route("/v1/hooks/{webhook_id}", post(ingress))
        .route("/v1/hooks/{webhook_id}/{secret}", post(ingress))
        .route("/s/{token}", get(read_share))
        .layer(axum::extract::DefaultBodyLimit::max(
            webhooks::MAX_PAYLOAD_BYTES_CAP as usize,
        ))
        .with_state(state);
    Ok((router, db))
}

async fn register(State(s): State<GatewayHttp>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(input) = serde_json::from_slice::<RegisterWebhook>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match webhooks::WebhookSecret::new(input.secret.into_bytes()).and_then(|secret| {
        s.webhooks
            .register_endpoint(webhooks::WebhookEndpoint::registered(
                input.config,
                secret,
                input.scheme,
            ))
    }) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn ingress(
    State(s): State<GatewayHttp>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    Path(params): Path<std::collections::HashMap<String, String>>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let id = params.get("webhook_id").cloned().unwrap_or_default();
    let secret = params.get("secret").cloned();
    if secret.as_deref().is_some_and(|t| {
        s.webhooks.get_scheme(&id).is_none()
            && !crate::util::token_eq(t, webhooks::UNKNOWN_HOOK_TOKEN)
    }) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let pairs = headers.iter().map(|(n, v)| (n.as_str(), v.to_str().ok()));
    let Some(mut request) =
        webhooks::inbound_request(id, secret, pairs, uri.query(), body.to_vec())
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    request.source_ip =
        peer.map(|axum::Extension(axum::extract::ConnectInfo(addr))| addr.ip().to_string());
    let service = s.webhooks.clone();
    match tokio::task::spawn_blocking(move || service.verify_delivery(&request)).await {
        Ok(Ok(decision)) => (
            StatusCode::from_u16(webhooks::WebhookIngressGateway::http_status_for_verdict(
                decision.verdict,
            ))
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(decision),
        )
            .into_response(),
        Ok(Err(webhooks::WebhookGatewayError::UnknownEndpoint)) => {
            StatusCode::NOT_FOUND.into_response()
        }
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn issue_share(State(s): State<GatewayHttp>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(input) = serde_json::from_slice::<GuestShareCreateInput>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if s.host.inner.store.card(&input.thread_id).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    match s.shares.issue(input) {
        Ok((token, record)) => {
            Json(json!({"token": token.as_str(), "share": record})).into_response()
        }
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

async fn revoke_share(
    State(s): State<GatewayHttp>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match s.shares.revoke(&id) {
        Ok(record) => Json(record).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn attach_share_security_headers(mut response: Response) -> Response {
    use axum::http::{HeaderValue, header};
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn read_share(State(s): State<GatewayHttp>, Path(token): Path<String>) -> Response {
    attach_share_security_headers(read_share_inner(s, token))
}

fn read_share_inner(s: GatewayHttp, token: String) -> Response {
    let Ok(verified) = s.shares.verify_token(&token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let id = verified.thread_id.clone();
    let Some(card) = s.host.inner.store.card(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(lines) = s.host.inner.store.read_after(&id, 0) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut items = Vec::new();
    for line in lines {
        if let LogEvent::ItemCompleted(completed) = line.event {
            let (role, text) = match completed.item.body {
                TurnItemBody::UserMessage { text, .. } => ("user", text),
                TurnItemBody::AssistantMessage { text, .. } => ("assistant", text),
                _ => continue,
            };
            let created_at_ms = chrono::DateTime::parse_from_rfc3339(&line.at)
                .map_or(0, |at| at.timestamp_millis().max(0) as u64);
            items.push(share_links::RawShareMessage {
                id: completed.item.id.to_string(),
                role: role.into(),
                text,
                seq: line.seq,
                created_at_ms,
            });
        }
    }
    Json(
        s.shares
            .render_redacted_view(&verified, &card.title, &items),
    )
    .into_response()
}
