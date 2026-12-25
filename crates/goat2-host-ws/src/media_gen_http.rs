//! HTTP routes for official BYOK media generation, editing, capabilities, and save-to-path.
//!
//! Two routers share the exact same Layer 2 `MediaGenService` engine:
//! - `router(...)`: loopback UI routes merged inside `auth_routing_router` (Bearer `ui_token` +
//!   `HttpGuard` CORS, +0 lines in `crates/goat2-host/src/server.rs`).
//! - `phone_router(...)`: Pen 2 paired-phone routes mounted inside `phone_router_with_services_and_mode`
//!   behind `require_paired_phone` + `orchestration:operate` scope, forcing `is_phone_caller = true`
//!   so paired mobile devices can never write arbitrary host `output_path`s (thread blobs only).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, patch, post, put};
use goat2_contracts::{
    MediaEditImageArgs, MediaGenerateImageArgs, MediaGenerateVideoArgs,
    MediaProviderPreferenceArgs, MediaSaveOutputArgs, ThreadId,
};
use goat2_host_assets::assets::AssetService;
use goat2_host_media_gen::{
    MediaExecutionContext, MediaGenError, MediaGenService, validate_thread_id,
};
use serde::Deserialize;
use serde_json::json;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::{PeerHttpRequest, extract_remote_machine, proxy_peer_http};

#[path = "media_gen_library_http.rs"]
mod library_http;

const MAX_MEDIA_GEN_HTTP_BODY: usize = 256 * 1024;
const MAX_PEER_JSON_RESPONSE_BYTES: usize = 512 * 1024;
const PEER_MEDIA_QUERY_TIMEOUT: Duration = Duration::from_secs(30);
const PEER_MEDIA_GENERATE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone)]
struct MediaGenHttpState {
    host: Arc<dyn WsHost>,
    assets_override: Option<Arc<AssetService>>,
    data_dir: PathBuf,
    ui_token: Option<String>,
    http_guard: Option<HttpGuard>,
    is_phone_caller: bool,
    allow_peer_proxy: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpGenerateImageBody {
    thread_id: Option<String>,
    #[serde(flatten)]
    args: MediaGenerateImageArgs,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpEditImageBody {
    thread_id: Option<String>,
    #[serde(flatten)]
    args: MediaEditImageArgs,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpProviderKeyBody {
    api_key: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpGenerateVideoBody {
    thread_id: Option<String>,
    #[serde(flatten)]
    args: MediaGenerateVideoArgs,
}

/// Loopback UI router (`/api/media-gen/*`) authenticated with `ui_token` + `HttpGuard`.
pub fn router(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    let state = MediaGenHttpState {
        host,
        assets_override: None,
        data_dir,
        ui_token: Some(ui_token),
        http_guard: Some(http_guard),
        is_phone_caller: false,
        allow_peer_proxy: true,
    };
    build_routes(state)
}

fn phone_state(
    host: Arc<dyn WsHost>,
    assets: Arc<AssetService>,
    data_dir: PathBuf,
) -> MediaGenHttpState {
    MediaGenHttpState {
        host,
        assets_override: Some(assets),
        data_dir,
        ui_token: None,
        http_guard: None,
        is_phone_caller: true,
        allow_peer_proxy: true,
    }
}

/// Paired-phone Pen 2 read-only router (`GET /api/media-gen/{capabilities,library,file/{token}}`).
/// Mounted behind `require_paired_phone` + `orchestration:read`.
pub fn phone_read_router(
    host: Arc<dyn WsHost>,
    assets: Arc<AssetService>,
    data_dir: PathBuf,
) -> Router {
    Router::new()
        .route(
            "/api/media-gen/capabilities",
            get(handle_capabilities).options(handle_preflight),
        )
        .route(
            "/api/media-gen/library",
            get(library_http::list).options(handle_preflight),
        )
        .route(
            "/api/media-gen/file/{token}",
            get(library_http::file).options(handle_preflight),
        )
        .with_state(phone_state(host, assets, data_dir))
}

/// Paired-phone Pen 2 mutating router (`/api/media-gen/*` POST/PUT/PATCH/DELETE).
/// Mounted behind `require_paired_phone` + `orchestration:operate`; forces `is_phone_caller = true`.
pub fn phone_write_router(
    host: Arc<dyn WsHost>,
    assets: Arc<AssetService>,
    data_dir: PathBuf,
) -> Router {
    Router::new()
        .route(
            "/api/media-gen/providers/{provider}",
            patch(handle_set_provider_pref).options(handle_preflight),
        )
        .route(
            "/api/media-gen/providers/{provider}/key",
            put(handle_set_provider_key)
                .delete(handle_delete_provider_key)
                .options(handle_preflight),
        )
        .route(
            "/api/media-gen/providers/{provider}/key/delete",
            post(handle_delete_provider_key).options(handle_preflight),
        )
        .route(
            "/api/media-gen/generate-image",
            post(handle_generate_image).options(handle_preflight),
        )
        .route(
            "/api/media-gen/edit-image",
            post(handle_edit_image).options(handle_preflight),
        )
        .route(
            "/api/media-gen/generate-video",
            post(handle_generate_video).options(handle_preflight),
        )
        .route(
            "/api/media-gen/save-output",
            post(handle_save_output).options(handle_preflight),
        )
        .route(
            "/api/media-gen/library/{id}",
            axum::routing::patch(library_http::patch)
                .delete(library_http::delete)
                .options(handle_preflight),
        )
        .route(
            "/api/media-gen/library/{id}/delete",
            post(library_http::delete).options(handle_preflight),
        )
        .route(
            "/api/media-gen/inputs",
            post(library_http::upload).options(handle_preflight),
        )
        .with_state(phone_state(host, assets, data_dir))
}

/// Paired-phone Pen 2 router (`/api/media-gen/*`): caller middleware enforces `require_paired_phone`
/// and scope; never uses `ui_token` and forces `is_phone_caller = true`.
pub fn phone_router(host: Arc<dyn WsHost>, assets: Arc<AssetService>, data_dir: PathBuf) -> Router {
    phone_read_router(host.clone(), assets.clone(), data_dir.clone())
        .merge(phone_write_router(host, assets, data_dir))
}

/// Peer router for remote bot avatar AI generation (`/api/media-gen/{capabilities,generate-image,library,file/{token}}`).
/// Mounted behind `PeerCapability::ManageSettings`; forces `is_phone_caller = true` (no arbitrary
/// host output paths) and `allow_peer_proxy = false` (strictly 1-hop max).
pub fn peer_bot_avatar_router(host: Arc<dyn WsHost>, data_dir: PathBuf) -> Router {
    let state = MediaGenHttpState {
        host,
        assets_override: None,
        data_dir,
        ui_token: None,
        http_guard: None,
        is_phone_caller: true,
        allow_peer_proxy: false,
    };
    Router::new()
        .route("/api/media-gen/capabilities", get(handle_capabilities))
        .route("/api/media-gen/generate-image", post(handle_generate_image))
        .route("/api/media-gen/library", get(library_http::list))
        .route("/api/media-gen/file/{token}", get(library_http::file))
        .with_state(state)
}

fn build_routes(state: MediaGenHttpState) -> Router {
    Router::new()
        .route(
            "/api/media-gen/capabilities",
            get(handle_capabilities).options(handle_preflight),
        )
        .route(
            "/api/media-gen/providers/{provider}",
            patch(handle_set_provider_pref).options(handle_preflight),
        )
        .route(
            "/api/media-gen/providers/{provider}/key",
            put(handle_set_provider_key)
                .delete(handle_delete_provider_key)
                .options(handle_preflight),
        )
        .route(
            "/api/media-gen/providers/{provider}/key/delete",
            post(handle_delete_provider_key).options(handle_preflight),
        )
        .route(
            "/api/media-gen/generate-image",
            post(handle_generate_image).options(handle_preflight),
        )
        .route(
            "/api/media-gen/edit-image",
            post(handle_edit_image).options(handle_preflight),
        )
        .route(
            "/api/media-gen/generate-video",
            post(handle_generate_video).options(handle_preflight),
        )
        .route(
            "/api/media-gen/save-output",
            post(handle_save_output).options(handle_preflight),
        )
        .route(
            "/api/media-gen/library",
            get(library_http::list).options(handle_preflight),
        )
        .route(
            "/api/media-gen/library/{id}",
            axum::routing::patch(library_http::patch)
                .delete(library_http::delete)
                .options(handle_preflight),
        )
        .route(
            "/api/media-gen/library/{id}/delete",
            post(library_http::delete).options(handle_preflight),
        )
        .route(
            "/api/media-gen/inputs",
            post(library_http::upload).options(handle_preflight),
        )
        .route(
            "/api/media-gen/file/{token}",
            get(library_http::file).options(handle_preflight),
        )
        .with_state(state)
}

async fn handle_preflight(State(state): State<MediaGenHttpState>, headers: HeaderMap) -> Response {
    match &state.http_guard {
        Some(guard) => cors_preflight_response(
            guard,
            &headers,
            "GET, POST, PUT, PATCH, DELETE, OPTIONS",
            "authorization, content-type, range",
        ),
        None => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .unwrap_or_else(|_| Response::new(Body::empty())),
    }
}

fn finish(state: &MediaGenHttpState, headers: &HeaderMap, mut resp: Response) -> Response {
    attach_no_store_headers(&mut resp);
    if let Some(guard) = &state.http_guard {
        attach_origin_cors(guard, headers, &mut resp);
    }
    resp
}

fn check_auth(state: &MediaGenHttpState, headers: &HeaderMap) -> Result<(), Box<Response>> {
    if let Some(token) = &state.ui_token
        && !auth_ok(headers, token)
    {
        return Err(Box::new(finish(
            state,
            headers,
            json_response(
                StatusCode::UNAUTHORIZED,
                json!({"error": {"code": "unauthorized", "message": "Invalid or missing authorization token."}}),
            ),
        )));
    }
    Ok(())
}

fn service_for(state: &MediaGenHttpState) -> Result<MediaGenService, Box<Response>> {
    let assets = state
        .assets_override
        .clone()
        .or_else(|| state.host.asset_service())
        .ok_or_else(|| {
            Box::new(json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error": {"code": "media_gen_unavailable", "message": "Media service unavailable on this host."}}),
            ))
        })?;
    Ok(MediaGenService::new(assets, state.data_dir.clone()))
}

fn error_response(state: &MediaGenHttpState, headers: &HeaderMap, err: MediaGenError) -> Response {
    let retry_after_secs = err.retry_after_secs();
    let retry_after_ms = match &err {
        MediaGenError::CircuitOpen(open) => Some(open.retry_after_ms),
        _ => None,
    };
    let status = match err {
        MediaGenError::InvalidRequest(_)
        | MediaGenError::UnsupportedCapability(_)
        | MediaGenError::ParamConflict(_)
        | MediaGenError::DeprecatedOrShutdown(_) => StatusCode::BAD_REQUEST,
        MediaGenError::AuthMissing(_) | MediaGenError::PathDenied(_) => StatusCode::FORBIDDEN,
        MediaGenError::IdempotencyConflict(_) => StatusCode::CONFLICT,
        MediaGenError::QuotaExceeded(_) => StatusCode::TOO_MANY_REQUESTS,
        MediaGenError::SafetyBlocked(_) => StatusCode::UNPROCESSABLE_ENTITY,
        MediaGenError::SsrfBlocked(_) | MediaGenError::WorkspaceData => StatusCode::FORBIDDEN,
        MediaGenError::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
        MediaGenError::Cancelled(_) => StatusCode::REQUEST_TIMEOUT,
        MediaGenError::CircuitOpen(_) => StatusCode::SERVICE_UNAVAILABLE,
        MediaGenError::Provider(_) | MediaGenError::Storage(_) => StatusCode::BAD_GATEWAY,
    };
    let mut error_body = json!({
        "code": err.code(),
        "message": err.safe_message(),
        "retryable": err.retryable(),
    });
    if let Some(ms) = retry_after_ms
        && let Some(obj) = error_body.as_object_mut()
    {
        obj.insert("retryAfterMs".into(), json!(ms));
    }
    let mut resp = json_response(status, json!({ "error": error_body }));
    if let Some(secs) = retry_after_secs
        && let Ok(val) = axum::http::HeaderValue::from_str(&secs.to_string())
    {
        resp.headers_mut()
            .insert(axum::http::header::RETRY_AFTER, val);
    }
    finish(state, headers, resp)
}

async fn resolve_exec_ctx(
    state: &MediaGenHttpState,
    raw_thread_id: Option<&str>,
) -> Result<MediaExecutionContext, MediaGenError> {
    let raw_thread_id = raw_thread_id.map(str::trim).filter(|s| !s.is_empty());
    let Some(raw_thread_id) = raw_thread_id else {
        return Ok(MediaExecutionContext {
            thread_id: None,
            workspace_root: None,
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            is_plan_mode: false,
            is_phone_caller: state.is_phone_caller,
            fenced: None,
            may_receive: None,
        });
    };
    let thread_id = ThreadId::new(raw_thread_id.to_owned());
    validate_thread_id(&thread_id)?;
    let ctx = state
        .host
        .thread_media_context(&thread_id)
        .await
        .ok_or_else(|| MediaGenError::InvalidRequest("Unknown threadId.".into()))?;
    Ok(MediaExecutionContext {
        thread_id: Some(thread_id),
        workspace_root: ctx.workspace_root,
        runtime_mode: ctx.runtime_mode,
        is_plan_mode: ctx.is_plan_mode,
        is_phone_caller: state.is_phone_caller,
        fenced: None,
        may_receive: None,
    })
}

fn finish_peer_media_json(
    state: &MediaGenHttpState,
    headers: &HeaderMap,
    resp: crate::peer_http_proxy::PeerHttpResponse,
    outdated_msg: &str,
) -> Response {
    if resp.status == StatusCode::NOT_FOUND
        && !resp
            .content_type
            .as_deref()
            .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"))
    {
        return finish(
            state,
            headers,
            json_response(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": {"code": "remote_outdated", "message": outdated_msg}}),
            ),
        );
    }
    let parsed: serde_json::Value = match serde_json::from_slice(&resp.body) {
        Ok(v) => v,
        Err(_) => {
            return finish(
                state,
                headers,
                json_response(
                    StatusCode::BAD_GATEWAY,
                    json!({"error": {"code": "remote_error", "message": "The remote machine returned an invalid response."}}),
                ),
            );
        }
    };
    finish(state, headers, json_response(resp.status, parsed))
}

async fn handle_capabilities(
    State(state): State<MediaGenHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    if state.allow_peer_proxy {
        match extract_remote_machine(&*state.host, query.as_deref()) {
            Ok(Some((machine_id, _))) => {
                return match proxy_peer_http(
                    &*state.host,
                    &machine_id,
                    PeerHttpRequest {
                        method: "GET",
                        path_and_query: "/api/media-gen/capabilities",
                        content_type: None,
                        body: &[],
                        max_response_bytes: MAX_PEER_JSON_RESPONSE_BYTES,
                        timeout: PEER_MEDIA_QUERY_TIMEOUT,
                    },
                )
                .await
                {
                    Ok(resp) => finish_peer_media_json(
                        &state,
                        &headers,
                        resp,
                        "Update GOAT 2 on that machine to generate bot avatars remotely.",
                    ),
                    Err(err) => finish(
                        &state,
                        &headers,
                        json_response(
                            err.status(),
                            json!({"error": {"code": err.code(), "message": err.message()}}),
                        ),
                    ),
                };
            }
            Ok(None) => {}
            Err(msg) => {
                return error_response(&state, &headers, MediaGenError::InvalidRequest(msg.into()));
            }
        }
    }
    let svc = match service_for(&state) {
        Ok(s) => s,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    finish(
        &state,
        &headers,
        json_response(StatusCode::OK, json!(svc.capabilities_live().await)),
    )
}

async fn handle_set_provider_pref(
    State(state): State<MediaGenHttpState>,
    AxumPath(provider): AxumPath<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    let bytes = match read_bounded_body(&headers, body, MAX_MEDIA_GEN_HTTP_BODY).await {
        Ok(b) => b,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let parsed: MediaProviderPreferenceArgs = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            return error_response(
                &state,
                &headers,
                MediaGenError::InvalidRequest(format!("Invalid JSON payload: {e}")),
            );
        }
    };
    let svc = match service_for(&state) {
        Ok(s) => s,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    match svc.set_provider_enabled(&provider, parsed.enabled).await {
        Ok(caps) => finish(&state, &headers, json_response(StatusCode::OK, json!(caps))),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn handle_set_provider_key(
    State(state): State<MediaGenHttpState>,
    AxumPath(provider): AxumPath<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    let bytes = match read_bounded_body(&headers, body, MAX_MEDIA_GEN_HTTP_BODY).await {
        Ok(b) => b,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let parsed: HttpProviderKeyBody = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            return error_response(
                &state,
                &headers,
                MediaGenError::InvalidRequest(format!("Invalid JSON payload: {e}")),
            );
        }
    };
    let svc = match service_for(&state) {
        Ok(s) => s,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    match svc.set_provider_api_key(&provider, &parsed.api_key).await {
        Ok(caps) => finish(&state, &headers, json_response(StatusCode::OK, json!(caps))),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn handle_delete_provider_key(
    State(state): State<MediaGenHttpState>,
    AxumPath(provider): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    let svc = match service_for(&state) {
        Ok(s) => s,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    match svc.delete_provider_api_key(&provider).await {
        Ok(caps) => finish(&state, &headers, json_response(StatusCode::OK, json!(caps))),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn handle_generate_image(
    State(state): State<MediaGenHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    let remote_machine = if state.allow_peer_proxy {
        match extract_remote_machine(&*state.host, query.as_deref()) {
            Ok(Some((machine_id, _))) => Some(machine_id),
            Ok(None) => None,
            Err(msg) => {
                return error_response(&state, &headers, MediaGenError::InvalidRequest(msg.into()));
            }
        }
    } else {
        None
    };
    let bytes = match read_bounded_body(&headers, body, MAX_MEDIA_GEN_HTTP_BODY).await {
        Ok(b) => b,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let parsed: HttpGenerateImageBody = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            return error_response(
                &state,
                &headers,
                MediaGenError::InvalidRequest(format!("Invalid JSON payload: {e}")),
            );
        }
    };
    if let Some(machine_id) = remote_machine {
        return match proxy_peer_http(
            &*state.host,
            &machine_id,
            PeerHttpRequest {
                method: "POST",
                path_and_query: "/api/media-gen/generate-image",
                content_type: Some("application/json"),
                body: &bytes,
                max_response_bytes: MAX_PEER_JSON_RESPONSE_BYTES,
                timeout: PEER_MEDIA_GENERATE_TIMEOUT,
            },
        )
        .await
        {
            Ok(resp) => finish_peer_media_json(
                &state,
                &headers,
                resp,
                "Update GOAT 2 on that machine to generate bot avatars remotely.",
            ),
            Err(err) => finish(
                &state,
                &headers,
                json_response(
                    err.status(),
                    json!({"error": {"code": err.code(), "message": err.message()}}),
                ),
            ),
        };
    }
    let svc = match service_for(&state) {
        Ok(s) => s,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let ctx = match resolve_exec_ctx(&state, parsed.thread_id.as_deref()).await {
        Ok(c) => c,
        Err(err) => return error_response(&state, &headers, err),
    };
    match svc.generate_image(&ctx, &parsed.args).await {
        Ok(result) => finish(
            &state,
            &headers,
            json_response(StatusCode::OK, json!(result)),
        ),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn handle_edit_image(
    State(state): State<MediaGenHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    let bytes = match read_bounded_body(&headers, body, MAX_MEDIA_GEN_HTTP_BODY).await {
        Ok(b) => b,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let parsed: HttpEditImageBody = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            return error_response(
                &state,
                &headers,
                MediaGenError::InvalidRequest(format!("Invalid JSON payload: {e}")),
            );
        }
    };
    let svc = match service_for(&state) {
        Ok(s) => s,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let ctx = match resolve_exec_ctx(&state, parsed.thread_id.as_deref()).await {
        Ok(c) => c,
        Err(err) => return error_response(&state, &headers, err),
    };
    match svc.edit_image(&ctx, &parsed.args).await {
        Ok(result) => finish(
            &state,
            &headers,
            json_response(StatusCode::OK, json!(result)),
        ),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn handle_generate_video(
    State(state): State<MediaGenHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    let bytes = match read_bounded_body(&headers, body, MAX_MEDIA_GEN_HTTP_BODY).await {
        Ok(b) => b,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let parsed: HttpGenerateVideoBody = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            return error_response(
                &state,
                &headers,
                MediaGenError::InvalidRequest(format!("Invalid JSON payload: {e}")),
            );
        }
    };
    let svc = match service_for(&state) {
        Ok(s) => s,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let ctx = match resolve_exec_ctx(&state, parsed.thread_id.as_deref()).await {
        Ok(c) => c,
        Err(err) => return error_response(&state, &headers, err),
    };
    match svc.generate_video(&ctx, &parsed.args).await {
        Ok(result) => finish(
            &state,
            &headers,
            json_response(StatusCode::OK, json!(result)),
        ),
        Err(err) => error_response(&state, &headers, err),
    }
}

async fn handle_save_output(
    State(state): State<MediaGenHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = check_auth(&state, &headers) {
        return *resp;
    }
    let bytes = match read_bounded_body(&headers, body, MAX_MEDIA_GEN_HTTP_BODY).await {
        Ok(b) => b,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let parsed: MediaSaveOutputArgs = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            return error_response(
                &state,
                &headers,
                MediaGenError::InvalidRequest(format!("Invalid JSON payload: {e}")),
            );
        }
    };
    let svc = match service_for(&state) {
        Ok(s) => s,
        Err(resp) => return finish(&state, &headers, *resp),
    };
    let ctx = match resolve_exec_ctx(&state, Some(&parsed.thread_id)).await {
        Ok(c) => c,
        Err(err) => return error_response(&state, &headers, err),
    };
    match svc.save_output_to_path(&ctx, &parsed.attachment_id, &parsed.output_path) {
        Ok(result) => finish(
            &state,
            &headers,
            json_response(StatusCode::OK, json!(result)),
        ),
        Err(err) => error_response(&state, &headers, err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_host_ports::api::{CardUpdate, Command, CommandReply, StreamingItem, ThreadLive};

    struct DummyWsHost {
        assets: Arc<AssetService>,
        store: Arc<dyn goat2_host_store::ThreadStore>,
        data_dir: PathBuf,
        is_plan_mode: bool,
    }

    #[async_trait::async_trait]
    impl WsHost for DummyWsHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }

        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }

        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }

        fn ui_token(&self) -> String {
            "secret-tok".into()
        }
        fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<CardUpdate> {
            tokio::sync::broadcast::channel(1).1
        }
        fn watch_thread(
            &self,
            _: &ThreadId,
        ) -> (
            tokio::sync::broadcast::Receiver<ThreadLive>,
            Vec<StreamingItem>,
        ) {
            (tokio::sync::broadcast::channel(1).1, Vec::new())
        }
        fn live_streams(&self, _: &ThreadId, _: &[u64]) -> std::collections::HashSet<u64> {
            std::collections::HashSet::new()
        }
        fn running_items(&self, _: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(&self, _: &ThreadId, _: &Arc<goat2_contracts::TurnItem>) -> bool {
            false
        }
        fn asset_service(&self) -> Option<Arc<AssetService>> {
            Some(self.assets.clone())
        }
        async fn thread_media_context(
            &self,
            thread_id: &ThreadId,
        ) -> Option<crate::api::MediaCallerContext> {
            if thread_id.as_str() != "thr_1" {
                return None;
            }
            Some(crate::api::MediaCallerContext {
                workspace_root: Some(self.data_dir.join("ws")),
                runtime_mode: goat2_contracts::RuntimeMode::AutoAcceptEdits,
                is_plan_mode: self.is_plan_mode,
            })
        }
        fn storage_measure_dir(&self) -> Option<PathBuf> {
            Some(self.data_dir.clone())
        }
        async fn command(&self, _command: Command) -> CommandReply {
            unreachable!()
        }
    }

    fn make_state_with_plan(
        is_phone_caller: bool,
        is_plan_mode: bool,
    ) -> (tempfile::TempDir, MediaGenHttpState) {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(data_dir.join("ws")).unwrap();
        let (store, _) = goat2_host_store::LaneAStore::open(&data_dir).unwrap();
        let store: Arc<dyn goat2_host_store::ThreadStore> = Arc::new(store);
        let assets = Arc::new(AssetService::new(
            data_dir.join("threads"),
            store.clone(),
            Some(data_dir.clone()),
        ));
        let host: Arc<dyn WsHost> = Arc::new(DummyWsHost {
            assets: assets.clone(),
            store,
            data_dir: data_dir.clone(),
            is_plan_mode,
        });
        let state = MediaGenHttpState {
            host,
            assets_override: Some(assets),
            data_dir,
            ui_token: if is_phone_caller {
                None
            } else {
                Some("secret-tok".into())
            },
            http_guard: None,
            is_phone_caller,
            allow_peer_proxy: true,
        };
        (tmp, state)
    }

    pub(super) fn make_state(is_phone_caller: bool) -> (tempfile::TempDir, MediaGenHttpState) {
        make_state_with_plan(is_phone_caller, false)
    }

    #[tokio::test]
    async fn http_disconnect_drops_pending_handler_after_request_body() {
        use std::time::Duration;
        struct Guard(Arc<tokio::sync::Notify>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }
        let entered = Arc::new(tokio::sync::Notify::new());
        let dropped = Arc::new(tokio::sync::Notify::new());
        let app = Router::new().route(
            "/probe",
            post({
                let entered = entered.clone();
                let dropped = dropped.clone();
                move |body: Body| async move {
                    axum::body::to_bytes(body, 1024).await.unwrap();
                    let _guard = Guard(dropped);
                    entered.notify_one();
                    std::future::pending::<()>().await;
                    StatusCode::OK
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = tokio::spawn(async move {
            reqwest::Client::new()
                .post(format!("http://{addr}/probe"))
                .body("{}")
                .send()
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        client.abort();
        let released = tokio::time::timeout(Duration::from_secs(2), dropped.notified()).await;
        server.abort();
        assert!(released.is_ok(), "disconnect did not drop handler future");
    }

    #[tokio::test]
    async fn local_router_enforces_bearer_token_and_returns_capabilities() {
        let (_tmp, state) = make_state(false);
        let unauth =
            handle_capabilities(State(state.clone()), RawQuery(None), HeaderMap::new()).await;
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer secret-tok".parse().unwrap());
        let ok = handle_capabilities(State(state), RawQuery(None), headers).await;
        assert_eq!(ok.status(), StatusCode::OK);
        let body = axum::body::to_bytes(ok.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let models = parsed["models"].as_array().unwrap();
        assert!(
            models
                .iter()
                .any(|m| m["modelId"] == "gemini-nano-banana-3")
        );
        assert!(
            models
                .iter()
                .any(|m| m["modelId"] == "grok-imagine-video-1.5")
        );
        assert!(
            !models
                .iter()
                .any(|m| m["modelId"].as_str().unwrap_or("").starts_with("sora"))
        );
    }

    #[tokio::test]
    async fn phone_router_rejects_arbitrary_host_output_path_writes() {
        let (_tmp, state) = make_state(true);
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "application/json".parse().unwrap());
        let body = Body::from(
            serde_json::to_vec(&json!({
                "threadId": "thr_1",
                "attachmentId": "att_1",
                "outputPath": "/tmp/escape.png"
            }))
            .unwrap(),
        );
        let res = handle_save_output(State(state), headers, body).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
        let bytes = axum::body::to_bytes(res.into_body(), 64 * 1024)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["error"]["code"], "path_denied");
    }

    #[tokio::test]
    async fn rejects_traversal_unknown_thread_and_plan_mode_output_path() {
        let (_tmp, state) = make_state(false);
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer secret-tok".parse().unwrap());
        headers.insert("content-type", "application/json".parse().unwrap());

        // Traversal threadId -> 400 invalid_request before any input read or vendor call.
        let res_trav = handle_generate_image(
            State(state.clone()),
            RawQuery(None),
            headers.clone(),
            Body::from(
                serde_json::to_vec(&json!({
                    "threadId": "../escape",
                    "prompt": "clean mark"
                }))
                .unwrap(),
            ),
        )
        .await;
        assert_eq!(res_trav.status(), StatusCode::BAD_REQUEST);

        // Unknown threadId -> 400 invalid_request.
        let res_unknown = handle_generate_image(
            State(state),
            RawQuery(None),
            headers.clone(),
            Body::from(
                serde_json::to_vec(&json!({
                    "threadId": "thr_does_not_exist",
                    "prompt": "clean mark"
                }))
                .unwrap(),
            ),
        )
        .await;
        assert_eq!(res_unknown.status(), StatusCode::BAD_REQUEST);

        // Plan mode thread blocks even relative outputPath writes -> 403 path_denied.
        let (_tmp2, plan_state) = make_state_with_plan(false, true);
        let res_plan = handle_save_output(
            State(plan_state),
            headers,
            Body::from(
                serde_json::to_vec(&json!({
                    "threadId": "thr_1",
                    "attachmentId": "att_1",
                    "outputPath": "assets/out.png"
                }))
                .unwrap(),
            ),
        )
        .await;
        assert_eq!(res_plan.status(), StatusCode::FORBIDDEN);
        let bytes = axum::body::to_bytes(res_plan.into_body(), 64 * 1024)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["error"]["code"], "path_denied");
    }

    #[tokio::test]
    async fn provider_toggle_and_inline_vault_key_routes_enforce_auth_and_never_leak_key() {
        let (_tmp, state) = make_state(false);
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "application/json".parse().unwrap());

        // Missing Bearer token -> 401.
        let unauth = handle_set_provider_pref(
            State(state.clone()),
            AxumPath("openai".into()),
            headers.clone(),
            Body::from(r#"{"enabled":false}"#),
        )
        .await;
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        headers.insert("authorization", "Bearer secret-tok".parse().unwrap());

        // Save OpenAI key into Vault -> 200, ready=true, hasStoredKey=true, zero plaintext echo.
        let put_res = handle_set_provider_key(
            State(state.clone()),
            AxumPath("openai".into()),
            headers.clone(),
            Body::from(r#"{"apiKey":"sk-http-secret-999"}"#),
        )
        .await;
        assert_eq!(put_res.status(), StatusCode::OK);
        let put_bytes = axum::body::to_bytes(put_res.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let put_text = String::from_utf8_lossy(&put_bytes);
        assert!(!put_text.contains("sk-http-secret-999"));
        let put_json: serde_json::Value = serde_json::from_slice(&put_bytes).unwrap();
        let openai = put_json["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["provider"] == "openai")
            .unwrap();
        assert_eq!(openai["hasStoredKey"], true);
        assert_eq!(openai["ready"], true);

        // Toggle OpenAI OFF -> enabled=false, ready=false, openai models configured=false.
        let patch_res = handle_set_provider_pref(
            State(state.clone()),
            AxumPath("openai".into()),
            headers.clone(),
            Body::from(r#"{"enabled":false}"#),
        )
        .await;
        assert_eq!(patch_res.status(), StatusCode::OK);
        let patch_bytes = axum::body::to_bytes(patch_res.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let patch_json: serde_json::Value = serde_json::from_slice(&patch_bytes).unwrap();
        let openai_off = patch_json["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["provider"] == "openai")
            .unwrap();
        assert_eq!(openai_off["enabled"], false);
        assert_eq!(openai_off["ready"], false);
        assert!(
            patch_json["models"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["provider"] == "openai")
                .all(|m| m["configured"] == false)
        );

        // Delete key -> hasStoredKey=false.
        let del_res =
            handle_delete_provider_key(State(state), AxumPath("openai".into()), headers).await;
        assert_eq!(del_res.status(), StatusCode::OK);
        let del_bytes = axum::body::to_bytes(del_res.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let del_json: serde_json::Value = serde_json::from_slice(&del_bytes).unwrap();
        let openai_del = del_json["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["provider"] == "openai")
            .unwrap();
        assert_eq!(openai_del["hasStoredKey"], false);
    }

    #[tokio::test]
    async fn circuit_open_error_maps_to_503_with_retry_after_header_and_ms() {
        let (_tmp, state) = make_state(false);
        let headers = HeaderMap::new();
        let resp = error_response(
            &state,
            &headers,
            MediaGenError::CircuitOpen(Box::new(goat2_host_media_gen::ByokCircuitOpen {
                provider: "openai".into(),
                state: goat2_contracts::MediaProviderCircuitState::Open,
                failure_count: 3,
                retry_after_ms: 42_500,
                last_error_code: Some("provider_error".into()),
                last_error_summary: Some("HTTP 503".into()),
            })),
        );
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            resp.headers()
                .get(axum::http::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()),
            Some("43")
        );
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["error"]["code"], "circuit_open");
        assert_eq!(parsed["error"]["retryAfterMs"], 42_500);
    }
}

#[cfg(test)]
#[path = "media_gen_http_tests.rs"]
mod library_tests;
