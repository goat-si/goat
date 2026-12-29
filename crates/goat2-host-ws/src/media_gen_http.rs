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
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use goat2_contracts::{
    MediaEditImageArgs, MediaGenerateImageArgs, MediaGenerateVideoArgs,
    MediaProviderPreferenceArgs, MediaSaveOutputArgs, ThreadId,
};
use goat2_host_assets::assets::AssetService;
use goat2_host_media_gen::{
    MediaExecutionContext, MediaGenError, MediaGenService, validate_thread_id,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::account_http::{attach_origin_cors, json_response, read_bounded_body};
use crate::api::WsHost;
use crate::http_common::{
    ErrorEnvelope, HttpAnswer, HttpSurfaceGuard, PeerPolicy, check_bearer_auth as check_auth,
    error_json, finish_no_store as finish, finish_peer_json, ok_json, preflight, read_bounded,
    read_bounded_json, relay_peer_json,
};
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::{PeerHttpRequest, PeerHttpResponse, extract_remote_machine};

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

impl HttpSurfaceGuard for MediaGenHttpState {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::Nested;
    const UNAUTHORIZED: &'static str = "Invalid or missing authorization token.";
    fn http_guard(&self) -> Option<&HttpGuard> {
        self.http_guard.as_ref()
    }
    fn ui_token(&self) -> Option<&str> {
        self.ui_token.as_deref()
    }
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
    let methods = "GET, POST, PUT, PATCH, DELETE, OPTIONS";
    preflight(
        &state,
        &headers,
        methods,
        "authorization, content-type, range",
    )
}

fn service_for(
    state: &MediaGenHttpState,
    headers: &HeaderMap,
) -> Result<MediaGenService, Box<Response>> {
    let assets = state
        .assets_override
        .clone()
        .or_else(|| state.host.asset_service())
        .ok_or_else(|| {
            let message = "Media service unavailable on this host.";
            let status = StatusCode::SERVICE_UNAVAILABLE;
            Box::new(error_json(
                state,
                headers,
                status,
                "media_gen_unavailable",
                message,
            ))
        })?;
    Ok(MediaGenService::new(assets, state.data_dir.clone()))
}

/// The body as the arguments of one operation.
async fn read_args<T: DeserializeOwned>(
    state: &MediaGenHttpState,
    headers: &HeaderMap,
    body: Body,
) -> Result<T, Box<Response>> {
    let refuse = |error| bad_json(state, headers, &error);
    read_bounded_json(state, headers, body, MAX_MEDIA_GEN_HTTP_BODY, refuse).await
}

fn bad_json(state: &MediaGenHttpState, headers: &HeaderMap, error: &serde_json::Error) -> Response {
    let refusal = MediaGenError::InvalidRequest(format!("Invalid JSON payload: {error}"));
    error_response(state, headers, refusal)
}

/// What the service made of one operation.
fn answer(
    state: &MediaGenHttpState,
    headers: &HeaderMap,
    result: Result<impl Serialize, MediaGenError>,
) -> Response {
    match result {
        Ok(value) => ok_json(state, headers, value),
        Err(error) => error_response(state, headers, error),
    }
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

/// [resolve_exec_ctx], with its refusal as an answer.
async fn exec_ctx(
    state: &MediaGenHttpState,
    headers: &HeaderMap,
    raw_thread_id: Option<&str>,
) -> Result<MediaExecutionContext, Box<Response>> {
    resolve_exec_ctx(state, raw_thread_id)
        .await
        .map_err(|error| Box::new(error_response(state, headers, error)))
}

const OUTDATED_FOR_AVATARS: &str =
    "Update GOAT 2 on that machine to generate bot avatars remotely.";

/// The other machine the query names. The peer router never asks a second machine.
fn remote_machine(
    state: &MediaGenHttpState,
    headers: &HeaderMap,
    query: Option<&str>,
) -> Result<Option<String>, Box<Response>> {
    if !state.allow_peer_proxy {
        return Ok(None);
    }
    match extract_remote_machine(&*state.host, query) {
        Ok(remote) => Ok(remote.map(|(machine_id, _)| machine_id)),
        Err(message) => {
            let refusal = MediaGenError::InvalidRequest(message.into());
            Err(Box::new(error_response(state, headers, refusal)))
        }
    }
}

/// The library's name for a relayed answer ([library_http] asks the peer itself).
fn finish_peer_media_json(
    state: &MediaGenHttpState,
    headers: &HeaderMap,
    resp: PeerHttpResponse,
    outdated_msg: &str,
) -> Response {
    finish_peer_json(state, headers, resp, &PeerPolicy::pass_json(outdated_msg))
}

async fn handle_capabilities(
    State(state): State<MediaGenHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let answer: HttpAnswer = async {
        check_auth(&state, &headers)?;
        if let Some(machine_id) = remote_machine(&state, &headers, query.as_deref())? {
            let request = PeerHttpRequest {
                method: "GET",
                path_and_query: "/api/media-gen/capabilities",
                content_type: None,
                body: &[],
                max_response_bytes: MAX_PEER_JSON_RESPONSE_BYTES,
                timeout: PEER_MEDIA_QUERY_TIMEOUT,
            };
            let policy = PeerPolicy::pass_json(OUTDATED_FOR_AVATARS);
            return Ok(relay_peer_json(
                &state,
                &headers,
                &*state.host,
                &machine_id,
                request,
                &policy,
            )
            .await);
        }
        let svc = service_for(&state, &headers)?;
        Ok(ok_json(&state, &headers, svc.capabilities_live().await))
    }
    .await;
    answer.into_response()
}

async fn handle_set_provider_pref(
    State(state): State<MediaGenHttpState>,
    AxumPath(provider): AxumPath<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let answer: HttpAnswer = async {
        check_auth(&state, &headers)?;
        let parsed: MediaProviderPreferenceArgs = read_args(&state, &headers, body).await?;
        let svc = service_for(&state, &headers)?;
        let caps = svc.set_provider_enabled(&provider, parsed.enabled).await;
        Ok(answer(&state, &headers, caps))
    }
    .await;
    answer.into_response()
}

async fn handle_set_provider_key(
    State(state): State<MediaGenHttpState>,
    AxumPath(provider): AxumPath<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let answer: HttpAnswer = async {
        check_auth(&state, &headers)?;
        let parsed: HttpProviderKeyBody = read_args(&state, &headers, body).await?;
        let svc = service_for(&state, &headers)?;
        let caps = svc.set_provider_api_key(&provider, &parsed.api_key).await;
        Ok(answer(&state, &headers, caps))
    }
    .await;
    answer.into_response()
}

async fn handle_delete_provider_key(
    State(state): State<MediaGenHttpState>,
    AxumPath(provider): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let answer: HttpAnswer = async {
        check_auth(&state, &headers)?;
        let svc = service_for(&state, &headers)?;
        let caps = svc.delete_provider_api_key(&provider).await;
        Ok(answer(&state, &headers, caps))
    }
    .await;
    answer.into_response()
}

async fn handle_generate_image(
    State(state): State<MediaGenHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let answer: HttpAnswer = async {
        check_auth(&state, &headers)?;
        let remote_machine = remote_machine(&state, &headers, query.as_deref())?;
        let bytes = read_bounded(&state, &headers, body, MAX_MEDIA_GEN_HTTP_BODY).await?;
        let parsed: HttpGenerateImageBody =
            serde_json::from_slice(&bytes).map_err(|error| bad_json(&state, &headers, &error))?;
        if let Some(machine_id) = remote_machine {
            let request = PeerHttpRequest {
                method: "POST",
                path_and_query: "/api/media-gen/generate-image",
                content_type: Some("application/json"),
                body: &bytes,
                max_response_bytes: MAX_PEER_JSON_RESPONSE_BYTES,
                timeout: PEER_MEDIA_GENERATE_TIMEOUT,
            };
            let policy = PeerPolicy::pass_json(OUTDATED_FOR_AVATARS);
            return Ok(relay_peer_json(
                &state,
                &headers,
                &*state.host,
                &machine_id,
                request,
                &policy,
            )
            .await);
        }
        let svc = service_for(&state, &headers)?;
        let ctx = exec_ctx(&state, &headers, parsed.thread_id.as_deref()).await?;
        Ok(answer(
            &state,
            &headers,
            svc.generate_image(&ctx, &parsed.args).await,
        ))
    }
    .await;
    answer.into_response()
}

async fn handle_edit_image(
    State(state): State<MediaGenHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let answer: HttpAnswer = async {
        check_auth(&state, &headers)?;
        let parsed: HttpEditImageBody = read_args(&state, &headers, body).await?;
        let svc = service_for(&state, &headers)?;
        let ctx = exec_ctx(&state, &headers, parsed.thread_id.as_deref()).await?;
        Ok(answer(
            &state,
            &headers,
            svc.edit_image(&ctx, &parsed.args).await,
        ))
    }
    .await;
    answer.into_response()
}

async fn handle_generate_video(
    State(state): State<MediaGenHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let answer: HttpAnswer = async {
        check_auth(&state, &headers)?;
        let parsed: HttpGenerateVideoBody = read_args(&state, &headers, body).await?;
        let svc = service_for(&state, &headers)?;
        let ctx = exec_ctx(&state, &headers, parsed.thread_id.as_deref()).await?;
        Ok(answer(
            &state,
            &headers,
            svc.generate_video(&ctx, &parsed.args).await,
        ))
    }
    .await;
    answer.into_response()
}

async fn handle_save_output(
    State(state): State<MediaGenHttpState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let answer: HttpAnswer = async {
        check_auth(&state, &headers)?;
        let parsed: MediaSaveOutputArgs = read_args(&state, &headers, body).await?;
        let svc = service_for(&state, &headers)?;
        let ctx = exec_ctx(&state, &headers, Some(&parsed.thread_id)).await?;
        Ok(answer(
            &state,
            &headers,
            svc.save_output_to_path(&ctx, &parsed.attachment_id, &parsed.output_path),
        ))
    }
    .await;
    answer.into_response()
}

#[cfg(test)]
#[path = "media_gen_http_unit_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "media_gen_http_tests.rs"]
mod library_tests;
