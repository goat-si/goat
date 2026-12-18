//! Outbound webhooks (B-07) on the live host: installs the dispatcher from
//! [goat2_host_gateway::gateway::outbound_webhooks], feeds it from the host's event sources and
//! serves the authenticated subscription API.
//!
//! Event sources:
//! - `run.completed`, `run.failed` and `approval.requested`: [Host::outbound_noted], called from
//!   the live publish path for every appended batch (never for replays);
//! - `routine.fired`: [Host::publish_routine_fired], called by the scheduler once a firing reached
//!   its thread;
//! - `board.alert`: a [BoardEffects] listener on the host's board effect hub.
//!
//! Free text (titles, summaries, failure reasons, board text) goes through the host's approval
//! value redactor and the generic secret patterns and is clamped before it leaves the host.
//!
//! Routes (bearer UI token, like the other gateway administration routes):
//! - `GET /api/gateway/outbound-webhooks`: list subscriptions (URL origin only, never secrets);
//! - `POST /api/gateway/outbound-webhooks`: create (`{name?, url, events, secret?, enabled?}`); a
//!   generated signing secret is returned once in this response;
//! - `PATCH /api/gateway/outbound-webhooks/{id}`: `{enabled}`;
//! - `DELETE /api/gateway/outbound-webhooks/{id}`;
//! - `GET /api/gateway/outbound-webhooks/{id}/deliveries?limit=`: the delivery log, newest first.

use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use goat2_contracts::{BoardId, LogLine, ThreadCard, ThreadId};
use goat2_host_ports::board::{BoardEffects, PostOutcome, TombstoneOutcome};
use serde::Deserialize;
use serde_json::json;

use super::outbound_webhooks::{
    CreateSubscription, DispatcherConfig, NetGuard, OutboundEventBus, OutboundWebhookDispatcher,
    OutboundWebhookError, OutboundWebhookStore, RoutineFiring, board_alert_event,
    dispatcher::{Clock, system_clock},
    events_for_log_lines, routine_fired_event,
};
use crate::core::Host;
use crate::secrets::approval_values::ApprovalValues;

/// The delivery log's file under the data dir.
pub const OUTBOUND_WEBHOOKS_DB: &str = "outbound_webhooks.sqlite";
/// Largest accepted administration request body.
const MAX_ADMIN_BODY_BYTES: usize = 16 * 1024;
/// Deliveries a listing returns when the caller names no limit.
const DEFAULT_DELIVERY_LIMIT: usize = 50;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl Host {
    /// The outbound event bus, once [install] ran.
    pub fn outbound_webhooks(&self) -> Option<&OutboundEventBus> {
        self.inner.outbound_webhooks.get().map(|d| d.bus())
    }

    /// Publishes the outbound events in a live batch of one thread's log lines.
    pub(crate) fn outbound_noted(&self, id: &ThreadId, card: &ThreadCard, lines: &[LogLine]) {
        let Some(bus) = self.outbound_webhooks().filter(|bus| bus.is_active()) else {
            return;
        };
        let values = self.inner.secrets.approval_values();
        for event in events_for_log_lines(id, card, lines, now_ms(), &|text| values.redact(text)) {
            bus.publish(event);
        }
    }

    /// Publishes `routine.fired` for a firing that reached its thread.
    pub fn publish_routine_fired(&self, firing: RoutineFiring<'_>) {
        let Some(bus) = self.outbound_webhooks().filter(|bus| bus.is_active()) else {
            return;
        };
        let values = self.inner.secrets.approval_values();
        bus.publish(routine_fired_event(firing, now_ms(), &|text| {
            values.redact(text)
        }));
    }
}

/// Publishes `board.alert` for every new escalating board post.
struct BoardAlertTap {
    bus: OutboundEventBus,
    values: Arc<ApprovalValues>,
}

impl BoardEffects for BoardAlertTap {
    fn post_committed(&self, _board_id: &BoardId, outcome: &PostOutcome) {
        if outcome.result.replayed || !self.bus.is_active() {
            return;
        }
        if let Some(event) = board_alert_event(&outcome.result.event, now_ms(), &|text| {
            self.values.redact(text)
        }) {
            self.bus.publish(event);
        }
    }

    fn tombstoned(&self, _board_id: &BoardId, _outcome: &TombstoneOutcome) {}
}

/// Opens the delivery log under the data dir and installs the production dispatcher (strict
/// [NetGuard], system clock).
pub fn install(host: &Host) -> Result<Arc<OutboundWebhookDispatcher>, String> {
    let data = &host.options().data_dir;
    let secrets = crate::secrets::FileSecretStore::open(data.join("secrets"))
        .map_err(|e| e.kind().to_owned())?;
    let store = OutboundWebhookStore::open(data.join(OUTBOUND_WEBHOOKS_DB), Arc::new(secrets))
        .map_err(|e| e.kind().to_owned())?;
    install_with(
        host,
        Arc::new(store),
        NetGuard::strict(),
        system_clock(),
        DispatcherConfig::default(),
    )
}

/// [install] with an explicit store, guard, clock and limits (isolated test harnesses).
pub fn install_with(
    host: &Host,
    store: Arc<OutboundWebhookStore>,
    guard: NetGuard,
    clock: Clock,
    config: DispatcherConfig,
) -> Result<Arc<OutboundWebhookDispatcher>, String> {
    let (dispatcher, rx) = OutboundWebhookDispatcher::new(store, guard, clock, config)
        .map_err(|e| e.code().to_owned())?;
    host.inner
        .outbound_webhooks
        .set(Arc::clone(&dispatcher))
        .map_err(|_| "outbound webhooks already installed".to_owned())?;
    host.board().effects().register(Arc::new(BoardAlertTap {
        bus: dispatcher.bus().clone(),
        values: Arc::clone(host.inner.secrets.approval_values()),
    }));
    dispatcher.spawn(rx);
    Ok(dispatcher)
}

/// Host shutdown: stops the worker and waits for it, so no attempt outlives the host and a
/// restart's recovery never races a send (accepted events are persisted first).
pub(crate) async fn shutdown(host: &Host) {
    if let Some(dispatcher) = host.inner.outbound_webhooks.get() {
        dispatcher.shutdown().await;
    }
}

#[derive(Clone)]
struct OutboundHttp {
    dispatcher: Arc<OutboundWebhookDispatcher>,
    token: String,
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|v| crate::util::token_eq(v, token))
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

/// The authenticated subscription API.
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
    query: Result<Query<DeliveryQuery>, axum::extract::rejection::QueryRejection>,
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
#[path = "outbound_tests.rs"]
mod tests;
