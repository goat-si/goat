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

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
};
use crate::api::{ErrorCode, SurfaceError};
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

pub fn router(host: Arc<dyn AgentApprovals>, ui_token: String, http_guard: HttpGuard) -> Router {
    Router::new()
        .route(APPROVALS_PATH, get(list).options(preflight))
        .route(REVOKE_PATH, post(revoke).options(preflight))
        .route(UNDO_PATH, post(undo).options(preflight))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(Routes {
            host,
            ui_token,
            http_guard,
        })
}

impl Routes {
    fn answer(&self, headers: &HeaderMap, status: StatusCode, body: Value) -> Response {
        let mut response = json_response(status, body);
        attach_origin_cors(&self.http_guard, headers, &mut response);
        attach_no_store_headers(&mut response);
        response
    }

    fn unauthorized(&self, headers: &HeaderMap) -> Option<Response> {
        let refused = !auth_ok(headers, &self.ui_token);
        refused.then(|| {
            let body = json!({ "code": "unauthorized", "message": "unauthorized" });
            self.answer(headers, StatusCode::UNAUTHORIZED, body)
        })
    }

    fn done(&self, headers: &HeaderMap, done: Result<Value, SurfaceError>) -> Response {
        match done {
            Ok(body) => self.answer(headers, StatusCode::OK, body),
            Err(error) => {
                let status = match error.code {
                    ErrorCode::InvalidRequest => StatusCode::BAD_REQUEST,
                    ErrorCode::NotFound => StatusCode::NOT_FOUND,
                    ErrorCode::PermissionDenied => StatusCode::FORBIDDEN,
                    ErrorCode::Conflict | ErrorCode::FailedPrecondition => StatusCode::CONFLICT,
                    ErrorCode::Unavailable | ErrorCode::Timeout => StatusCode::SERVICE_UNAVAILABLE,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                };
                let body = json!({ "code": error.reason, "message": error.message });
                self.answer(headers, status, body)
            }
        }
    }

    fn bad_body(&self, headers: &HeaderMap) -> Response {
        let body =
            json!({ "code": "invalid_request", "message": "The request body is not valid." });
        self.answer(headers, StatusCode::BAD_REQUEST, body)
    }
}

async fn preflight(State(routes): State<Routes>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &routes.http_guard,
        &headers,
        "GET, POST, OPTIONS",
        "authorization, content-type",
    )
}

async fn list(State(routes): State<Routes>, headers: HeaderMap) -> Response {
    if let Some(refused) = routes.unauthorized(&headers) {
        return refused;
    }
    let snapshot = routes.host.control_approvals().await;
    routes.done(&headers, snapshot.map(|snapshot| json!(snapshot)))
}

async fn revoke(
    State(routes): State<Routes>,
    headers: HeaderMap,
    body: Result<Json<ControlLeaseRevokeRequest>, JsonRejection>,
) -> Response {
    if let Some(refused) = routes.unauthorized(&headers) {
        return refused;
    }
    let Ok(Json(body)) = body else {
        return routes.bad_body(&headers);
    };
    let revoked = routes.host.revoke_control_lease(body.lease_id).await;
    routes.done(&headers, revoked.map(|()| json!({ "ok": true })))
}

async fn undo(
    State(routes): State<Routes>,
    headers: HeaderMap,
    body: Result<Json<ControlUndoRequest>, JsonRejection>,
) -> Response {
    if let Some(refused) = routes.unauthorized(&headers) {
        return refused;
    }
    let Ok(Json(body)) = body else {
        return routes.bad_body(&headers);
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
    routes.done(&headers, undone.map(|()| json!({ "ok": true })))
}

#[cfg(test)]
#[path = "agent_approvals_http_tests.rs"]
mod tests;
