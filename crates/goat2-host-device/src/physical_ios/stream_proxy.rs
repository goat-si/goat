//! Authenticated physical iOS control and viewer proxy.

mod framing;
mod handlers;
mod input_ws;
mod stream_ws;
#[cfg(test)]
mod tests;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{
        HeaderMap, Request, StatusCode,
        header::{AUTHORIZATION, CONNECTION, ORIGIN, UPGRADE},
    },
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::{PhysicalIosError, PhysicalIosService};
use crate::{
    device::DeviceService,
    device::proxy::{MediaTicketStore, TicketUse, attach_no_store, attach_origin_cors},
    http_guard::{self, HttpGuard, constant_time_token_eq},
};

/// Single-use, UDID-scoped TTL for `/api/device/physical-ios/input-ticket`.
pub const INPUT_TICKET_TTL: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhysicalIosPrincipal {
    Operator,
    Agent { owner: String },
    MediaTicket { owner: String },
}

#[derive(Clone)]
pub struct PhysicalIosProxyState {
    mode: ProxyMode,
    http_guard: HttpGuard,
    tickets: MediaTicketStore,
    input_tickets: MediaTicketStore,
}

#[derive(Clone)]
enum ProxyMode {
    Standalone {
        service: Arc<PhysicalIosService>,
        operator_token: String,
        agent_token: Option<String>,
    },
    DeviceService(Arc<DeviceService>),
}

impl PhysicalIosProxyState {
    pub fn new(
        service: Arc<PhysicalIosService>,
        http_guard: HttpGuard,
        tickets: MediaTicketStore,
        operator_token: String,
        agent_token: Option<String>,
    ) -> Result<Self, &'static str> {
        if operator_token.is_empty()
            || agent_token.as_ref().is_some_and(|token| {
                token.is_empty() || constant_time_token_eq(token, &operator_token)
            })
        {
            return Err("invalid proxy credentials");
        }
        Ok(Self {
            mode: ProxyMode::Standalone {
                service,
                operator_token,
                agent_token,
            },
            http_guard,
            tickets,
            input_tickets: MediaTicketStore::new(INPUT_TICKET_TTL),
        })
    }

    pub fn from_device_service(
        device_service: Arc<DeviceService>,
        http_guard: HttpGuard,
        tickets: MediaTicketStore,
    ) -> Self {
        Self::from_device_service_with_input_tickets(
            device_service,
            http_guard,
            tickets,
            MediaTicketStore::new(INPUT_TICKET_TTL),
        )
    }

    pub fn from_device_service_with_input_tickets(
        device_service: Arc<DeviceService>,
        http_guard: HttpGuard,
        tickets: MediaTicketStore,
        input_tickets: MediaTicketStore,
    ) -> Self {
        Self {
            mode: ProxyMode::DeviceService(device_service),
            http_guard,
            tickets,
            input_tickets,
        }
    }

    /// Returns the dedicated operator-only input WebSocket ticket store.
    pub fn input_tickets(&self) -> &MediaTicketStore {
        &self.input_tickets
    }

    fn ensure_enabled(&self) -> Result<(), PhysicalIosError> {
        if matches!(&self.mode, ProxyMode::DeviceService(svc) if !svc.is_enabled_and_active()) {
            return Err(PhysicalIosError::SidecarUnavailable(
                "device support unavailable".into(),
            ));
        }
        Ok(())
    }

    fn recheck_principal_and_enabled(
        &self,
        headers: &HeaderMap,
        query: Option<&str>,
        principal: &PhysicalIosPrincipal,
    ) -> Result<(), PhysicalIosError> {
        if !matches!(
            authenticate(self, headers, query, false, false, None),
            Ok((ref current, _)) if current == principal
        ) {
            return Err(PhysicalIosError::Unauthorized);
        }
        self.ensure_enabled()
    }
}

fn query_param(query: Option<&str>, key: &str) -> Option<String> {
    query.and_then(|q| {
        url::form_urlencoded::parse(q.as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    })
}

fn authenticate(
    state: &PhysicalIosProxyState,
    headers: &HeaderMap,
    query: Option<&str>,
    require_origin_for_ticket: bool,
    allow_input_ticket: bool,
    expected_scope: Option<&str>,
) -> Result<(PhysicalIosPrincipal, Option<watch::Receiver<bool>>), StatusCode> {
    if headers.contains_key(AUTHORIZATION) {
        let token = headers
            .get(AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        match &state.mode {
            ProxyMode::Standalone {
                operator_token,
                agent_token,
                ..
            } => {
                if !operator_token.is_empty() && constant_time_token_eq(token, operator_token) {
                    return Ok((PhysicalIosPrincipal::Operator, None));
                }
                if agent_token
                    .as_ref()
                    .is_some_and(|t| constant_time_token_eq(token, t))
                {
                    return Ok((
                        PhysicalIosPrincipal::Agent {
                            owner: "agent".into(),
                        },
                        None,
                    ));
                }
            }
            ProxyMode::DeviceService(service) => {
                if !service.ui_token().is_empty()
                    && constant_time_token_eq(token, service.ui_token())
                {
                    return Ok((PhysicalIosPrincipal::Operator, None));
                }
                if let Some(owner) = service.verify_physical_ios_agent_token(token) {
                    return Ok((PhysicalIosPrincipal::Agent { owner }, None));
                }
            }
        }
        return Err(StatusCode::UNAUTHORIZED);
    }
    if allow_input_ticket && let Some(input_ticket) = query_param(query, "inputTicket") {
        let origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok());
        if origin.is_none() || state.http_guard.allowed_origin_header(headers).is_none() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let auth = state
            .input_tickets
            .verify_for_scoped(
                &input_ticket,
                origin,
                true,
                Instant::now(),
                TicketUse::Admit,
                expected_scope,
            )
            .ok_or(StatusCode::UNAUTHORIZED)?;
        return Ok((PhysicalIosPrincipal::Operator, Some(auth.stop_rx)));
    }
    let ticket = query_param(query, "wsTicket").ok_or(StatusCode::UNAUTHORIZED)?;
    let origin = headers.get(ORIGIN).and_then(|v| v.to_str().ok());
    // The ticket store permits unbound tickets, so enforce origin presence separately.
    if require_origin_for_ticket && origin.is_none() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let auth = state
        .tickets
        .verify_for(
            &ticket,
            origin,
            require_origin_for_ticket,
            Instant::now(),
            TicketUse::Admit,
        )
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok((
        PhysicalIosPrincipal::MediaTicket { owner: auth.owner },
        Some(auth.stop_rx),
    ))
}

fn error_body(err: &PhysicalIosError) -> Value {
    let mut body = json!({"ok": false, "code": err.code(), "message": err.public_message()});
    // Additive: the sanitized device-side reason of an `upstream_error`.
    if let Some(detail) = err.public_detail() {
        body["detail"] = Value::String(detail);
    }
    if let Some(hint) = crate::device::physical_ios_recovery_hint(err.code()) {
        body["hint"] = Value::String(hint.to_owned());
    }
    // A fixed, allowlisted step for the person (Linux usbmuxd); additive, the code stays
    // `sidecar_unavailable` so older clients keep their generic answer.
    if let Some(recovery) = err.recovery() {
        body["recovery"] = Value::String(recovery.id().to_owned());
        body["hint"] = Value::String(recovery.hint().to_owned());
    }
    if err.retryable() {
        body["retryable"] = Value::Bool(true);
    }
    body
}

fn error_response(guard: &HttpGuard, headers: &HeaderMap, err: PhysicalIosError) -> Response {
    let body = error_body(&err);
    let mut response = (err.http_status(), Json(body)).into_response();
    if err.retryable() {
        response.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("1"),
        );
    }
    attach_no_store(response.headers_mut());
    attach_origin_cors(guard, headers, &mut response);
    response
}

fn json_result<T: serde::Serialize>(
    result: Result<T, PhysicalIosError>,
    guard: &HttpGuard,
    headers: &HeaderMap,
) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(e) => error_response(guard, headers, e),
    }
}

fn invalid() -> PhysicalIosError {
    PhysicalIosError::InvalidInput(String::new())
}

fn ws_valid(headers: &HeaderMap) -> bool {
    headers
        .get(UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.eq_ignore_ascii_case("websocket"))
        && headers
            .get_all(CONNECTION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|s| s.split(','))
            .any(|s| s.trim().eq_ignore_ascii_case("upgrade"))
        && headers
            .get("sec-websocket-key")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| !s.trim().is_empty())
}

async fn decorate(State(guard): State<HttpGuard>, req: Request<Body>, next: Next) -> Response {
    let headers = req.headers().clone();
    let mut response = next.run(req).await;
    attach_no_store(response.headers_mut());
    attach_origin_cors(&guard, &headers, &mut response);
    response
}

pub fn router(state: PhysicalIosProxyState) -> Router {
    let guard = state.http_guard.clone();
    Router::new()
        .route("/api/device/physical-ios/devices", any(handlers::dispatch))
        .route(
            "/api/device/physical-ios/agent-token",
            any(handlers::dispatch),
        )
        .route(
            "/api/device/physical-ios/input-ticket",
            any(handlers::dispatch),
        )
        .route(
            "/api/device/physical-ios/{udid}/{action}",
            any(handlers::dispatch),
        )
        .with_state(state)
        .layer(middleware::from_fn_with_state(
            guard.clone(),
            http_guard::middleware,
        ))
        .layer(middleware::from_fn_with_state(guard, decorate))
}
