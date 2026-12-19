//! Fleet control HTTP for the local UI (`/api/fleet/drain-state`, `cordon`, `uncordon`, `drain`,
//! `complete-drain`, `hide`, `unhide`, `home`, `home/step-down`, `voters`, `decommission`,
//! `decommissions`) and the CORS helpers the host's HTTP routes share.

use axum::Router;
use axum::routing::get;
use serde::Deserialize;
use serde_json::json;

use crate::core::Host;

mod cors;
pub use cors::{attach_origin_cors, cors_preflight_response};
use cors::{json_err, surface_to_http};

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

/// `POST /api/fleet/home`: promotes an eligible voting machine to Hub (Home).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FleetSetHomeBody {
    node_id: String,
    #[serde(default)]
    confirm_switch: bool,
    #[serde(default)]
    confirm_takeover: bool,
}

/// `POST /api/fleet/home/step-down`: hands Hub (Home) leadership to another online voter.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FleetStepDownBody {
    #[serde(default)]
    target_node_id: Option<String>,
}

/// `POST /api/fleet/voters`: sets the exact Raft voter set (`1`, `3`, or `5` machines; #6394).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FleetSetVotersBody {
    voter_node_ids: Vec<String>,
    #[serde(default)]
    confirm_shrink: bool,
}

/// `POST /api/fleet/decommission` (#4437): the person's Fleet dialog.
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

fn hub_result_to_surface<T: serde::Serialize>(
    host: &Host,
    res: Result<T, crate::control_plane::HubOpError>,
) -> crate::api::SurfaceResult {
    use crate::api::{ErrorCode, SurfaceError, SurfaceResult};
    use crate::control_plane::HubOpErrorKind;
    match res {
        Ok(outcome) => {
            host.notify_host_status();
            SurfaceResult::ok(serde_json::to_value(outcome).unwrap_or_else(|_| json!({})))
        }
        Err(err) => {
            let code = match err.kind {
                HubOpErrorKind::InvalidRequest => ErrorCode::InvalidRequest,
                HubOpErrorKind::NotFound => ErrorCode::NotFound,
                HubOpErrorKind::FailedPrecondition => ErrorCode::FailedPrecondition,
                HubOpErrorKind::Unavailable => ErrorCode::Unavailable,
            };
            SurfaceError {
                code,
                reason: err.reason.to_owned(),
                message: err.message,
                retryable: err.kind == HubOpErrorKind::Unavailable,
                details: None,
            }
            .into()
        }
    }
}

fn fleet_snapshot_or_err(
    host: &Host,
) -> Result<goat2_contracts::FleetSnapshot, Box<crate::api::SurfaceResult>> {
    match crate::api::WsHost::fleet(host) {
        Some(Ok(snapshot)) => Ok(snapshot),
        _ => Err(Box::new(
            crate::api::SurfaceError {
                code: crate::api::ErrorCode::Unavailable,
                reason: "fleet_unavailable".to_owned(),
                message: "Fleet snapshot is currently unavailable.".to_owned(),
                retryable: true,
                details: None,
            }
            .into(),
        )),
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

    async fn handle_json_post<T, F>(
        state: &FleetControlState,
        headers: &HeaderMap,
        body: Body,
        invalid_msg: &'static str,
        mutate: impl FnOnce(Host, T) -> F,
    ) -> axum::response::Response
    where
        T: serde::de::DeserializeOwned,
        F: std::future::Future<Output = crate::api::SurfaceResult>,
    {
        // Authenticate BEFORE reading or parsing the body so unauthenticated callers never trigger
        // 400/415/422 parser errors or body buffering.
        let mut resp = if !fleet_auth_ok(headers, &state.ui_token) {
            StatusCode::UNAUTHORIZED.into_response()
        } else if headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<usize>().ok())
            .is_some_and(|len| len > FLEET_MUTATION_MAX_BODY_BYTES)
        {
            json_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "request body exceeds size limit",
            )
        } else {
            match axum::body::to_bytes(body, FLEET_MUTATION_MAX_BODY_BYTES).await {
                Err(_) => json_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "payload_too_large",
                    "request body exceeds size limit",
                ),
                Ok(bytes) => match serde_json::from_slice::<T>(&bytes) {
                    Ok(parsed) => surface_to_http(mutate(state.host.clone(), parsed).await),
                    Err(_) => json_err(StatusCode::BAD_REQUEST, "invalid_json", invalid_msg),
                },
            }
        };
        attach_origin_cors(&state.http_guard, headers, &mut resp);
        resp
    }

    async fn post_cordon(
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetDrainMutationBody, _>(
            &s,
            &h,
            b,
            "request body must be valid JSON",
            |host, p| async move {
                crate::control::machine::set_machine_drain(
                    &host,
                    &p.node_id,
                    MachineDrainAction::Cordon,
                )
                .await
            },
        )
        .await
    }

    async fn post_uncordon(
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetDrainMutationBody, _>(
            &s,
            &h,
            b,
            "request body must be valid JSON",
            |host, p| async move {
                crate::control::machine::set_machine_drain(
                    &host,
                    &p.node_id,
                    MachineDrainAction::Uncordon,
                )
                .await
            },
        )
        .await
    }

    async fn post_drain(
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetDrainMutationBody, _>(
            &s,
            &h,
            b,
            "request body must be valid JSON",
            |host, p| async move {
                crate::control::machine::set_machine_drain(
                    &host,
                    &p.node_id,
                    MachineDrainAction::Drain,
                )
                .await
            },
        )
        .await
    }

    async fn post_complete_drain(
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetDrainMutationBody, _>(
            &s,
            &h,
            b,
            "request body must be valid JSON",
            |host, p| async move {
                crate::control::machine::set_machine_drain(
                    &host,
                    &p.node_id,
                    MachineDrainAction::CompleteDrain,
                )
                .await
            },
        )
        .await
    }

    async fn post_hide(
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetDrainMutationBody, _>(
            &s,
            &h,
            b,
            "request body must be valid JSON",
            |host, p| async move {
                crate::control::machine::set_machine_hidden(&host, &p.node_id, true)
            },
        )
        .await
    }

    async fn post_unhide(
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetDrainMutationBody, _>(
            &s,
            &h,
            b,
            "request body must be valid JSON",
            |host, p| async move {
                crate::control::machine::set_machine_hidden(&host, &p.node_id, false)
            },
        )
        .await
    }

    async fn post_set_home(
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetSetHomeBody, _>(
            &s,
            &h,
            b,
            "request body must be a Hub change request",
            |host, p| async move {
                let snapshot = match fleet_snapshot_or_err(&host) {
                    Ok(snap) => snap,
                    Err(err) => return *err,
                };
                let request = crate::control_plane::SetHubRequest {
                    node_id: p.node_id,
                    confirm_switch: p.confirm_switch,
                    confirm_takeover: p.confirm_takeover,
                };
                let cp = host.control_plane();
                let res = if cp.is_auto() {
                    host.bot_runtime()
                        .switch_hub(&host, request)
                        .await
                        .map_err(|message| crate::control_plane::HubOpError {
                            kind: crate::control_plane::HubOpErrorKind::FailedPrecondition,
                            reason: "hub_migration_blocked",
                            message,
                        })
                } else {
                    cp.set_hub_home(&snapshot, request).await
                };
                hub_result_to_surface(&host, res)
            },
        )
        .await
    }

    async fn post_step_down_home(
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetStepDownBody, _>(
            &s,
            &h,
            b,
            "request body must be a Hub step-down request",
            |host, p| async move {
                let snapshot = match fleet_snapshot_or_err(&host) {
                    Ok(snap) => snap,
                    Err(err) => return *err,
                };
                if host.control_plane().is_auto() {
                    return hub_result_to_surface::<()>(
                        &host,
                        Err(crate::control_plane::HubOpError {
                            kind: crate::control_plane::HubOpErrorKind::FailedPrecondition,
                            reason: "hub_migration_required",
                            message:
                                "Select a ready computer to move the Hub and its conversations."
                                    .into(),
                        }),
                    );
                }
                let res = host
                    .control_plane()
                    .step_down_hub_home(
                        &snapshot,
                        crate::control_plane::StepDownHubRequest {
                            target_node_id: p.target_node_id,
                        },
                    )
                    .await;
                hub_result_to_surface(&host, res)
            },
        )
        .await
    }

    async fn post_set_voters(
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetSetVotersBody, _>(
            &s,
            &h,
            b,
            "request body must be a voter membership request",
            |host, p| async move {
                let snapshot = match fleet_snapshot_or_err(&host) {
                    Ok(snap) => snap,
                    Err(err) => return *err,
                };
                let request = crate::control_plane::SetVotersRequest {
                    voter_node_ids: p.voter_node_ids,
                    confirm_shrink: p.confirm_shrink,
                };
                let cp = host.control_plane();
                let res = if cp.is_auto() {
                    host.bot_runtime().set_hub_voters(&host, request).await
                } else {
                    cp.set_hub_voters(&snapshot, request).await
                };
                hub_result_to_surface(&host, res)
            },
        )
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
        State(s): State<FleetControlState>,
        h: HeaderMap,
        b: Body,
    ) -> axum::response::Response {
        handle_json_post::<FleetDecommissionBody, _>(
            &s,
            &h,
            b,
            "request body must be a decommission request",
            |host, p| async move {
                let mut res = crate::control::decommission::run_decommission(
                    &host,
                    crate::control::decommission::DecommissionRequest {
                        node_id: p.node_id,
                        options: p.options,
                        dry_run: p.dry_run,
                        confirm: p.confirm,
                        abort: p.abort,
                    },
                )
                .await;
                if let crate::api::SurfaceResult::Ok { ref mut value, .. } = res {
                    crate::control::redact_host_value(&host, value);
                }
                res
            },
        )
        .await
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
        .route(
            "/api/fleet/home",
            post(post_set_home).options(preflight_post),
        )
        .route(
            "/api/fleet/home/step-down",
            post(post_step_down_home).options(preflight_post),
        )
        .route(
            "/api/fleet/voters",
            post(post_set_voters).options(preflight_post),
        )
        .with_state(FleetControlState {
            host,
            ui_token,
            http_guard,
        })
}
