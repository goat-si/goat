//! Settings > Agent approvals over HTTP, for the person's own window on this machine:
//! - `GET /api/control/approvals`: the task leases in force and what recent control runs did
//! - `POST /api/control/approvals/revoke`: ends one lease
//! - `POST /api/control/approvals/undo`: takes one run back
//!
//! Only for this machine: a linked machine proves which machine it is, and no click of a person there.
//!
//! Each needs the UI token and passes [HttpGuard]. Agents have no such token, and the phone and peer routers do not
//! mount these routes. Every answer is `no-store`.

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use goat2_contracts::{ControlLeaseRevokeRequest, ControlUndoRequest};
use goat2_host_ports::agent_approvals::AgentApprovals;
use serde_json::{Value, json};

use crate::account_http::json_response;
use crate::api::{ErrorCode, SurfaceError};
use crate::http_common::{
    ErrorEnvelope, HttpAnswer, HttpSurfaceGuard, check_bearer_auth, error_json, finish_no_store,
    preflight,
};
use crate::http_guard::HttpGuard;

const APPROVALS_PATH: &str = "/api/control/approvals";
const REVOKE_PATH: &str = "/api/control/approvals/revoke";
const UNDO_PATH: &str = "/api/control/approvals/undo";
const MAX_BODY_BYTES: usize = 4 * 1024;

#[derive(Clone)]
struct Routes {
    host: Arc<dyn AgentApprovals>,
    ui_token: String,
    http_guard: HttpGuard,
}

impl HttpSurfaceGuard for Routes {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::Flat;
    const UNAUTHORIZED: &'static str = "unauthorized";
    fn http_guard(&self) -> Option<&HttpGuard> {
        Some(&self.http_guard)
    }
    fn ui_token(&self) -> Option<&str> {
        Some(&self.ui_token)
    }
}

pub fn router(host: Arc<dyn AgentApprovals>, ui_token: String, http_guard: HttpGuard) -> Router {
    Router::new()
        .route(APPROVALS_PATH, get(list).options(allow))
        .route(REVOKE_PATH, post(revoke).options(allow))
        .route(UNDO_PATH, post(undo).options(allow))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(Routes {
            host,
            ui_token,
            http_guard,
        })
}

impl Routes {
    fn done(&self, headers: &HeaderMap, done: Result<Value, SurfaceError>) -> Response {
        let error = match done {
            Ok(body) => {
                return finish_no_store(self, headers, json_response(StatusCode::OK, body));
            }
            Err(error) => error,
        };
        let status = match error.code {
            ErrorCode::InvalidRequest => StatusCode::BAD_REQUEST,
            ErrorCode::NotFound => StatusCode::NOT_FOUND,
            ErrorCode::PermissionDenied => StatusCode::FORBIDDEN,
            ErrorCode::Conflict | ErrorCode::FailedPrecondition => StatusCode::CONFLICT,
            ErrorCode::Unavailable | ErrorCode::Timeout => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        error_json(self, headers, status, &error.reason, &error.message)
    }

    fn bad_body(&self, headers: &HeaderMap) -> Response {
        let message = "The request body is not valid.";
        error_json(
            self,
            headers,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            message,
        )
    }
}

async fn allow(State(routes): State<Routes>, headers: HeaderMap) -> Response {
    let methods = "GET, POST, OPTIONS";
    preflight(&routes, &headers, methods, "authorization, content-type")
}

async fn list(State(routes): State<Routes>, headers: HeaderMap) -> HttpAnswer {
    check_bearer_auth(&routes, &headers)?;
    let snapshot = routes.host.control_approvals().await;
    Ok(routes.done(&headers, snapshot.map(|snapshot| json!(snapshot))))
}

async fn revoke(
    State(routes): State<Routes>,
    headers: HeaderMap,
    body: Result<Json<ControlLeaseRevokeRequest>, JsonRejection>,
) -> HttpAnswer {
    check_bearer_auth(&routes, &headers)?;
    let Ok(Json(body)) = body else {
        return Ok(routes.bad_body(&headers));
    };
    let revoked = routes.host.revoke_control_lease(body.lease_id).await;
    Ok(routes.done(&headers, revoked.map(|()| json!({ "ok": true }))))
}

async fn undo(
    State(routes): State<Routes>,
    headers: HeaderMap,
    body: Result<Json<ControlUndoRequest>, JsonRejection>,
) -> HttpAnswer {
    check_bearer_auth(&routes, &headers)?;
    let Ok(Json(body)) = body else {
        return Ok(routes.bad_body(&headers));
    };
    // In a task of its own: a window that closes does not stop an undo between two steps.
    let host = routes.host.clone();
    let undone = tokio::spawn(async move { host.undo_control_run(body.receipt_id).await }).await;
    let undone = match undone {
        Ok(undone) => undone,
        Err(_) => Err(SurfaceError::new(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "GOAT cannot say whether the change was taken back. Check the settings.",
            false,
        )),
    };
    Ok(routes.done(&headers, undone.map(|()| json!({ "ok": true }))))
}

#[cfg(test)]
#[path = "agent_approvals_http_tests.rs"]
mod tests;
