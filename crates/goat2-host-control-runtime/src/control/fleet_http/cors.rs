//! Shared CORS and SurfaceResult-to-HTTP helpers for `/api/fleet/*` routes.

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use serde_json::json;

pub fn attach_origin_cors(
    guard: &crate::http_guard::HttpGuard,
    headers: &HeaderMap,
    response: &mut axum::response::Response,
) {
    // Validate `Origin` against the exact local/desktop allowlist before echoing CORS headers.
    if let Some(origin) = guard.allowed_origin_header(headers) {
        response
            .headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Origin"));
    }
}

pub fn cors_preflight_response(
    guard: &crate::http_guard::HttpGuard,
    headers: &HeaderMap,
    allow_methods: &'static str,
    allow_headers: &'static str,
) -> axum::response::Response {
    if headers.contains_key(header::ORIGIN) && guard.allowed_origin_header(headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    attach_origin_cors(guard, headers, &mut response);
    let h = response.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(allow_methods),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(allow_headers),
    );
    h.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    response
}

pub(super) fn json_err(
    status: StatusCode,
    reason: &'static str,
    message: &'static str,
) -> axum::response::Response {
    (
        status,
        axum::Json(json!({
            "status": "error",
            "error": { "code": "invalid_request", "reason": reason, "message": message, "retryable": false }
        })),
    )
        .into_response()
}

pub(super) fn surface_to_http(res: crate::api::SurfaceResult) -> axum::response::Response {
    match res {
        crate::api::SurfaceResult::Ok { value, .. } => (
            StatusCode::OK,
            axum::Json(json!({ "status": "ok", "value": value })),
        )
            .into_response(),
        crate::api::SurfaceResult::Error { error } => {
            let status = match error.code {
                crate::api::ErrorCode::InvalidRequest => StatusCode::BAD_REQUEST,
                crate::api::ErrorCode::NotFound => StatusCode::NOT_FOUND,
                crate::api::ErrorCode::PermissionDenied => StatusCode::FORBIDDEN,
                crate::api::ErrorCode::Conflict | crate::api::ErrorCode::FailedPrecondition => {
                    StatusCode::CONFLICT
                }
                crate::api::ErrorCode::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (
                status,
                axum::Json(json!({ "status": "error", "error": error })),
            )
                .into_response()
        }
        crate::api::SurfaceResult::NeedsHuman { handoff, next, .. } => (
            StatusCode::CONFLICT,
            axum::Json(json!({ "status": "needs_human", "handoff": handoff, "next": next })),
        )
            .into_response(),
    }
}
