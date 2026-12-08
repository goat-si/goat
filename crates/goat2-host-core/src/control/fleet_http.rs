//! Fleet control HTTP for the local UI (`/api/fleet/drain-state`, `cordon`, `uncordon`, `drain`,
//! `complete-drain`, `hide`, `unhide`, `decommission`, `decommissions`) and the CORS helpers the host's HTTP routes share. Moved out of the
//! goat2-host facade (#4438); drain mutations go fleet-wide through [crate::control::machine::set_machine_drain].

use axum::Router;
use axum::routing::get;
use serde::Deserialize;
use serde_json::json;

use crate::core::Host;

pub fn attach_origin_cors(
    guard: &crate::http_guard::HttpGuard,
    headers: &axum::http::HeaderMap,
    response: &mut axum::response::Response,
) {
    use axum::http::{HeaderValue, header};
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
    headers: &axum::http::HeaderMap,
    allow_methods: &'static str,
    allow_headers: &'static str,
) -> axum::response::Response {
    use axum::http::{HeaderValue, StatusCode, header};
    use axum::response::IntoResponse;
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

const FLEET_MUTATION_MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct FleetControlState {
    host: Host,
    ui_token: String,
    http_guard: crate::http_guard::HttpGuard,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FleetDrainMutationBody {
    node_id: String,
}

/// `POST /api/fleet/decommission` (#4437): the person's Fleet dialog. The UI token is the person, so there is no
/// agent approval; a real run still needs `confirm` naming the machine.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FleetDecommissionBody {
    node_id: String,
    #[serde(default)]
    options: goat2_contracts::MachineDecommissionOptions,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    confirm: Option<String>,
    #[serde(default)]
    abort: bool,
}

fn fleet_auth_ok(headers: &axum::http::HeaderMap, ui_token: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|given| goat2_host_kit::util::token_eq(given, ui_token))
}

fn surface_to_http(res: crate::api::SurfaceResult) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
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

pub fn fleet_control_router(
    host: Host,
    ui_token: String,
    http_guard: crate::http_guard::HttpGuard,
) -> Router {
    use axum::body::Body;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode, header};
    use axum::response::IntoResponse;
    use axum::routing::post;
    use goat2_host_peer::rpc::MachineDrainAction;

    async fn preflight_get(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
    ) -> axum::response::Response {
        cors_preflight_response(
            &state.http_guard,
            &headers,
            "GET, OPTIONS",
            "authorization, content-type",
        )
    }

    async fn preflight_post(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
    ) -> axum::response::Response {
        cors_preflight_response(
            &state.http_guard,
            &headers,
            "POST, OPTIONS",
            "authorization, content-type",
        )
    }

    async fn get_drain_state(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
    ) -> axum::response::Response {
        let mut resp = if !fleet_auth_ok(&headers, &state.ui_token) {
            StatusCode::UNAUTHORIZED.into_response()
        } else {
            let registry = crate::control::machine::drain_registry_for_host(&state.host);
            let states: std::collections::BTreeMap<String, &str> = registry
                .snapshot()
                .into_iter()
                .map(|(k, v)| (k, v.as_str()))
                .collect();
            (
                StatusCode::OK,
                axum::Json(json!({
                    "drainStates": states,
                    "corrupt": registry.is_corrupt(),
                    "corruptReason": registry.corrupt_reason(),
                })),
            )
                .into_response()
        };
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        resp
    }

    async fn handle_fleet_mutation<F>(
        state: &FleetControlState,
        headers: &HeaderMap,
        body: Body,
        mutate: impl FnOnce(Host, String) -> F,
    ) -> axum::response::Response
    where
        F: std::future::Future<Output = crate::api::SurfaceResult>,
    {
        // Authenticate BEFORE reading or parsing the request body so unauthenticated
        // callers never trigger 400/415/422 parser errors or body buffering.
        let mut resp = if !fleet_auth_ok(headers, &state.ui_token) {
            StatusCode::UNAUTHORIZED.into_response()
        } else if headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<usize>().ok())
            .is_some_and(|len| len > FLEET_MUTATION_MAX_BODY_BYTES)
        {
            (
                StatusCode::PAYLOAD_TOO_LARGE,
                axum::Json(json!({
                    "status": "error",
                    "error": {
                        "code": "invalid_request",
                        "reason": "payload_too_large",
                        "message": "request body exceeds size limit",
                        "retryable": false,
                    }
                })),
            )
                .into_response()
        } else {
            match axum::body::to_bytes(body, FLEET_MUTATION_MAX_BODY_BYTES).await {
                Err(_) => (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    axum::Json(json!({
                        "status": "error",
                        "error": {
                            "code": "invalid_request",
                            "reason": "payload_too_large",
                            "message": "request body exceeds size limit",
                            "retryable": false,
                        }
                    })),
                )
                    .into_response(),
                Ok(bytes) => match serde_json::from_slice::<FleetDrainMutationBody>(&bytes) {
                    Ok(parsed) => surface_to_http(mutate(state.host.clone(), parsed.node_id).await),
                    Err(_) => (
                        StatusCode::BAD_REQUEST,
                        axum::Json(json!({
                            "status": "error",
                            "error": {
                                "code": "invalid_request",
                                "reason": "invalid_json",
                                "message": "request body must be valid JSON",
                                "retryable": false,
                            }
                        })),
                    )
                        .into_response(),
                },
            }
        };
        attach_origin_cors(&state.http_guard, headers, &mut resp);
        resp
    }

    async fn post_cordon(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        // A bound remote machine cordons itself and every hub sees it (#4438).
        handle_fleet_mutation(&state, &headers, body, |host, node_id| async move {
            crate::control::machine::set_machine_drain(&host, &node_id, MachineDrainAction::Cordon)
                .await
        })
        .await
    }

    async fn post_uncordon(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        handle_fleet_mutation(&state, &headers, body, |host, node_id| async move {
            crate::control::machine::set_machine_drain(
                &host,
                &node_id,
                MachineDrainAction::Uncordon,
            )
            .await
        })
        .await
    }

    async fn post_drain(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        handle_fleet_mutation(&state, &headers, body, |host, node_id| async move {
            crate::control::machine::set_machine_drain(&host, &node_id, MachineDrainAction::Drain)
                .await
        })
        .await
    }

    async fn post_complete_drain(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        handle_fleet_mutation(&state, &headers, body, |host, node_id| async move {
            crate::control::machine::set_machine_drain(
                &host,
                &node_id,
                MachineDrainAction::CompleteDrain,
            )
            .await
        })
        .await
    }

    /// Hide a bound machine from this hub's fleet views, or show it again (#4438).
    async fn post_hide(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        handle_fleet_mutation(&state, &headers, body, |host, node_id| async move {
            crate::control::machine::set_machine_hidden(&host, &node_id, true)
        })
        .await
    }

    async fn post_unhide(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        handle_fleet_mutation(&state, &headers, body, |host, node_id| async move {
            crate::control::machine::set_machine_hidden(&host, &node_id, false)
        })
        .await
    }

    async fn get_decommissions(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
    ) -> axum::response::Response {
        let mut resp = if !fleet_auth_ok(&headers, &state.ui_token) {
            StatusCode::UNAUTHORIZED.into_response()
        } else {
            let mut res = crate::control::decommission::decommission_status(&state.host, None);
            if let crate::api::SurfaceResult::Ok { ref mut value, .. } = res {
                crate::control::redact_host_value(&state.host, value);
            }
            surface_to_http(res)
        };
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        resp
    }

    /// Start, preview, resume or abort a machine decommission (#4437).
    async fn post_decommission(
        State(state): State<FleetControlState>,
        headers: HeaderMap,
        body: Body,
    ) -> axum::response::Response {
        let mut resp = if !fleet_auth_ok(&headers, &state.ui_token) {
            StatusCode::UNAUTHORIZED.into_response()
        } else {
            match axum::body::to_bytes(body, FLEET_MUTATION_MAX_BODY_BYTES).await {
                Err(_) => (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    axum::Json(json!({"status": "error", "error": {"code": "invalid_request", "reason": "payload_too_large", "message": "request body exceeds size limit", "retryable": false}})),
                )
                    .into_response(),
                Ok(bytes) => match serde_json::from_slice::<FleetDecommissionBody>(&bytes) {
                    Ok(b) => {
                        let mut res = crate::control::decommission::run_decommission(
                            &state.host,
                            crate::control::decommission::DecommissionRequest {
                                node_id: b.node_id,
                                options: b.options,
                                dry_run: b.dry_run,
                                confirm: b.confirm,
                                abort: b.abort,
                            },
                        )
                        .await;
                        if let crate::api::SurfaceResult::Ok { ref mut value, .. } = res {
                            crate::control::redact_host_value(&state.host, value);
                        }
                        surface_to_http(res)
                    }
                    Err(_) => (
                        StatusCode::BAD_REQUEST,
                        axum::Json(json!({"status": "error", "error": {"code": "invalid_request", "reason": "invalid_json", "message": "request body must be a decommission request", "retryable": false}})),
                    )
                        .into_response(),
                },
            }
        };
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        resp
    }

    Router::new()
        .route(
            "/api/fleet/decommissions",
            get(get_decommissions).options(preflight_get),
        )
        .route(
            "/api/fleet/decommission",
            post(post_decommission).options(preflight_post),
        )
        .route(
            "/api/fleet/drain-state",
            get(get_drain_state).options(preflight_get),
        )
        .route(
            "/api/fleet/cordon",
            post(post_cordon).options(preflight_post),
        )
        .route(
            "/api/fleet/uncordon",
            post(post_uncordon).options(preflight_post),
        )
        .route("/api/fleet/drain", post(post_drain).options(preflight_post))
        .route(
            "/api/fleet/complete-drain",
            post(post_complete_drain).options(preflight_post),
        )
        .route("/api/fleet/hide", post(post_hide).options(preflight_post))
        .route(
            "/api/fleet/unhide",
            post(post_unhide).options(preflight_post),
        )
        .with_state(FleetControlState {
            host,
            ui_token,
            http_guard,
        })
}
