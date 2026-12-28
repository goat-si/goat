//! Local-UI and Pen 2 remote HTTP routes for Aside Settings diagnostics, read-only CLI discovery,
//! and Remote Control folder grant management (`/api/providers/aside/*`).
//!
//! Security & Architecture Invariants:
//! - Mounted inside `goat2_host_ws::auth_routing_router` (+0 lines in `crates/goat2-host/src/`
//!   and +0 lines in `crates/goat2-host-core/src/`) and in `ws::peer` behind
//!   `PeerCapability::ManageSettings` so remote machines run discovery/revocation locally without
//!   ever transmitting `apiToken` across Pen 2.
//! - Constant-time Bearer `ui_token` verification runs BEFORE reading any request body.
//! - Every response carries `Cache-Control: no-store`, `Pragma: no-cache`,
//!   `X-Content-Type-Options: nosniff`, and Origin-matched CORS headers.
//! - Never returns `apiToken`, raw emails, userIds, or unredacted profile paths.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use goat2_aside_acp::config::{AsideAcpConfig, DEFAULT_ASIDE_API_URL};
use goat2_aside_acp::errors::AsideError;
use goat2_aside_acp::ext::{self, RevokeFolderGrantRequest};
use goat2_host_engines::providers::aside_config::{
    AsideConfigError, ResolvedAsideInstance, resolve_aside_instance,
};
use serde::Deserialize;
use serde_json::json;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::{
    PeerHttpRequest, PeerHttpResponse, extract_remote_machine, proxy_peer_http,
};

const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const PEER_PROXY_TIMEOUT: Duration = Duration::from_secs(20);
const LOCAL_REVOKE_BUDGET: Duration = Duration::from_secs(15);

const PATH_DIAGNOSTICS: &str = "/api/providers/aside/diagnostics";
const PATH_REVOKE_GRANT: &str = "/api/providers/aside/folder-grants/revoke";

static REVOKE_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

#[derive(Clone)]
struct AsideHttpState {
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: Option<String>,
    http_guard: Option<HttpGuard>,
    is_peer: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeBody {
    #[serde(default)]
    instance_id: Option<String>,
    path: String,
    #[serde(default)]
    grant_id: Option<String>,
    #[serde(default)]
    host_id: Option<String>,
}

/// Local-UI router mounted inside `auth_routing_router`.
pub fn router(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    build_router(AsideHttpState {
        host,
        data_dir,
        ui_token: Some(ui_token),
        http_guard: Some(http_guard),
        is_peer: false,
    })
}

/// Peer router mounted in `ws::peer` behind `PeerCapability::ManageSettings`.
pub fn peer_router(host: Arc<dyn WsHost>, data_dir: PathBuf) -> Router {
    build_router(AsideHttpState {
        host,
        data_dir,
        ui_token: None,
        http_guard: None,
        is_peer: true,
    })
}

fn build_router(state: AsideHttpState) -> Router {
    Router::new()
        .route(
            PATH_DIAGNOSTICS,
            get(get_diagnostics).options(preflight_get),
        )
        .route(
            PATH_REVOKE_GRANT,
            post(post_revoke_grant).options(preflight_post),
        )
        .with_state(state)
}

async fn preflight_get(State(state): State<AsideHttpState>, headers: HeaderMap) -> Response {
    preflight(&state, &headers, "GET, OPTIONS")
}

async fn preflight_post(State(state): State<AsideHttpState>, headers: HeaderMap) -> Response {
    preflight(&state, &headers, "POST, OPTIONS")
}

fn preflight(state: &AsideHttpState, headers: &HeaderMap, methods: &'static str) -> Response {
    let mut resp = match &state.http_guard {
        Some(guard) => {
            cors_preflight_response(guard, headers, methods, "Authorization, Content-Type")
        }
        None => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .unwrap_or_else(|_| json_response(StatusCode::NO_CONTENT, json!({}))),
    };
    attach_no_store_headers(&mut resp);
    resp
}

fn finish(state: &AsideHttpState, headers: &HeaderMap, mut resp: Response) -> Response {
    attach_no_store_headers(&mut resp);
    if let Some(guard) = &state.http_guard {
        attach_origin_cors(guard, headers, &mut resp);
    }
    resp
}

fn err_resp(
    state: &AsideHttpState,
    headers: &HeaderMap,
    status: StatusCode,
    code: &str,
    message: &str,
) -> Response {
    finish(
        state,
        headers,
        json_response(
            status,
            json!({
                "error": {
                    "code": code,
                    "message": message
                }
            }),
        ),
    )
}

fn check_auth(state: &AsideHttpState, headers: &HeaderMap) -> Result<(), Box<Response>> {
    if let Some(ref token) = state.ui_token
        && !auth_ok(headers, token)
    {
        return Err(Box::new(err_resp(
            state,
            headers,
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Missing or invalid host UI bearer token.",
        )));
    }
    Ok(())
}

fn translate_peer_response(
    state: &AsideHttpState,
    headers: &HeaderMap,
    peer_resp: PeerHttpResponse,
) -> Response {
    if peer_resp.status == StatusCode::FORBIDDEN {
        return err_resp(
            state,
            headers,
            StatusCode::FORBIDDEN,
            "remote_forbidden",
            "This machine does not have permission to manage Aside settings on that host.",
        );
    }
    let peer_has_structured_not_found = peer_resp.status == StatusCode::NOT_FOUND
        && serde_json::from_slice::<serde_json::Value>(&peer_resp.body)
            .ok()
            .and_then(|v| {
                v.pointer("/error/code")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .is_some();
    if !peer_has_structured_not_found
        && matches!(
            peer_resp.status,
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
        )
    {
        return err_resp(
            state,
            headers,
            StatusCode::NOT_IMPLEMENTED,
            "remote_outdated",
            "Update GOAT 2 on that machine to inspect Aside diagnostics and folder grants.",
        );
    }
    let content_type = peer_resp
        .content_type
        .as_deref()
        .unwrap_or("application/json");
    let resp = Response::builder()
        .status(peer_resp.status)
        .header(axum::http::header::CONTENT_TYPE, content_type)
        .body(Body::from(peer_resp.body))
        .unwrap_or_else(|_| {
            json_response(
                StatusCode::BAD_GATEWAY,
                json!({ "error": { "code": "remote_error", "message": "Invalid remote response." } }),
            )
        });
    finish(state, headers, resp)
}

fn maybe_remote(
    state: &AsideHttpState,
    raw_query: Option<&str>,
) -> Result<Option<(String, String)>, &'static str> {
    if state.is_peer {
        return Ok(None);
    }
    extract_remote_machine(&*state.host, raw_query)
}

fn query_instance_id(raw_query: Option<&str>) -> String {
    url::form_urlencoded::parse(raw_query.unwrap_or_default().as_bytes())
        .find_map(|(k, v)| (k == "instanceId").then(|| v.trim().to_owned()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "aside".to_owned())
}

fn to_aside_config(resolved: &ResolvedAsideInstance) -> AsideAcpConfig {
    let mut cfg = AsideAcpConfig::from_env();
    // Strictly isolate runtime credentials and overrides to the selected GOAT provider instance
    // so clearing a field in Settings never silently inherits an unrelated shell token/selector.
    cfg.api_token = resolved.api_token().map(str::to_owned);
    cfg.api_url = resolved
        .api_url
        .as_deref()
        .unwrap_or(DEFAULT_ASIDE_API_URL)
        .trim_end_matches('/')
        .to_owned();
    cfg.account = resolved.aside_account.clone();
    cfg.profile = resolved.aside_profile.clone();
    cfg.host = resolved.aside_host.clone();
    if let Some(ref bin) = resolved.aside_bin {
        cfg.aside_bin = bin.clone();
    }
    if let Some(ref home) = resolved.aside_home {
        cfg.aside_home = Some(home.clone());
    }
    cfg
}

fn map_config_err(err: AsideConfigError) -> (StatusCode, &'static str, String) {
    match err {
        AsideConfigError::InvalidInstanceId => (
            StatusCode::BAD_REQUEST,
            "invalid_instance_id",
            err.to_string(),
        ),
        AsideConfigError::NotFound => (StatusCode::NOT_FOUND, "not_found", err.to_string()),
        AsideConfigError::WrongDriver => (StatusCode::BAD_REQUEST, "wrong_driver", err.to_string()),
        AsideConfigError::Unreadable(msg) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "config_unreadable",
            msg.to_owned(),
        ),
    }
}

fn map_aside_err(err: &AsideError) -> (StatusCode, &'static str) {
    match err {
        AsideError::InvalidSelection { .. } => (StatusCode::BAD_REQUEST, "invalid_request"),
        AsideError::Auth { .. } | AsideError::SignedOut { .. } => {
            (StatusCode::UNAUTHORIZED, "aside_unauthorized")
        }
        AsideError::RateLimit { .. } => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
        AsideError::RemoteUnavailable { code, .. } => match code.as_str() {
            "NO_API_TOKEN" => (StatusCode::BAD_REQUEST, "no_api_token"),
            "UNAUTHORIZED" => (StatusCode::UNAUTHORIZED, "aside_unauthorized"),
            "HOST_OFFLINE" | "NO_ONLINE_HOST" => (StatusCode::SERVICE_UNAVAILABLE, "host_offline"),
            _ => (StatusCode::BAD_GATEWAY, "remote_unavailable"),
        },
        AsideError::Offline { .. } | AsideError::BrowserClosed { .. } => {
            (StatusCode::SERVICE_UNAVAILABLE, "aside_offline")
        }
        AsideError::Cancelled { .. } | AsideError::Internal { .. } => {
            (StatusCode::BAD_GATEWAY, "aside_error")
        }
    }
}

async fn get_diagnostics(
    State(state): State<AsideHttpState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    match maybe_remote(&state, raw_query.as_deref()) {
        Err(msg) => {
            return err_resp(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_machine",
                msg,
            );
        }
        Ok(Some((machine_id, rest_query))) => {
            let target = if rest_query.is_empty() {
                PATH_DIAGNOSTICS.to_owned()
            } else {
                format!("{PATH_DIAGNOSTICS}?{rest_query}")
            };
            return match proxy_peer_http(
                &*state.host,
                &machine_id,
                PeerHttpRequest {
                    method: "GET",
                    path_and_query: &target,
                    content_type: None,
                    body: &[],
                    max_response_bytes: MAX_RESPONSE_BYTES,
                    timeout: PEER_PROXY_TIMEOUT,
                },
            )
            .await
            {
                Ok(resp) => translate_peer_response(&state, &headers, resp),
                Err(err) => err_resp(&state, &headers, err.status(), err.code(), err.message()),
            };
        }
        Ok(None) => {}
    }

    let instance_id = query_instance_id(raw_query.as_deref());
    let resolved = match resolve_aside_instance(&state.data_dir, &instance_id) {
        Ok(r) => r,
        Err(err) => {
            let (status, code, msg) = map_config_err(err);
            return err_resp(&state, &headers, status, code, &msg);
        }
    };
    let cfg = to_aside_config(&resolved);
    let report = ext::collect_diagnostics(&cfg).await;
    finish(
        &state,
        &headers,
        json_response(
            StatusCode::OK,
            json!({
                "instanceId": instance_id,
                "diagnostics": report
            }),
        ),
    )
}

async fn post_revoke_grant(
    State(state): State<AsideHttpState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    let bytes = match read_bounded_body(&headers, body, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(resp) => return finish(&state, &headers, *resp),
    };

    match maybe_remote(&state, raw_query.as_deref()) {
        Err(msg) => {
            return err_resp(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_machine",
                msg,
            );
        }
        Ok(Some((machine_id, rest_query))) => {
            let target = if rest_query.is_empty() {
                PATH_REVOKE_GRANT.to_owned()
            } else {
                format!("{PATH_REVOKE_GRANT}?{rest_query}")
            };
            return match proxy_peer_http(
                &*state.host,
                &machine_id,
                PeerHttpRequest {
                    method: "POST",
                    path_and_query: &target,
                    content_type: Some("application/json"),
                    body: &bytes,
                    max_response_bytes: MAX_RESPONSE_BYTES,
                    timeout: PEER_PROXY_TIMEOUT,
                },
            )
            .await
            {
                Ok(resp) => translate_peer_response(&state, &headers, resp),
                Err(err) => err_resp(&state, &headers, err.status(), err.code(), err.message()),
            };
        }
        Ok(None) => {}
    }

    let req: RevokeBody = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => {
            return err_resp(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_json",
                "Invalid JSON body for folder grant revocation.",
            );
        }
    };

    let instance_id = req
        .instance_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("aside")
        .to_owned();

    let resolved = match resolve_aside_instance(&state.data_dir, &instance_id) {
        Ok(r) => r,
        Err(err) => {
            let (status, code, msg) = map_config_err(err);
            return err_resp(&state, &headers, status, code, &msg);
        }
    };
    let cfg = to_aside_config(&resolved);

    let revoke_req = RevokeFolderGrantRequest {
        path: req.path,
        grant_id: req.grant_id,
        host_id: req.host_id,
    };
    let outcome = tokio::time::timeout(LOCAL_REVOKE_BUDGET, async {
        let _guard = REVOKE_LOCK.lock().await;
        ext::revoke_folder_grant(&cfg, &revoke_req).await
    })
    .await;
    match outcome {
        Ok(Ok(res)) => finish(&state, &headers, json_response(StatusCode::OK, json!(res))),
        Ok(Err(err)) => {
            let (status, code) = map_aside_err(&err);
            err_resp(
                &state,
                &headers,
                status,
                code,
                &cfg.without_token(&err.to_string()),
            )
        }
        Err(_) => err_resp(
            &state,
            &headers,
            StatusCode::GATEWAY_TIMEOUT,
            "revoke_timeout",
            "Folder grant revocation timed out before completing.",
        ),
    }
}

#[cfg(test)]
#[path = "aside_http_tests.rs"]
mod tests;
