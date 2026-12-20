//! Durable custom bot avatar upload, media-library promotion, and serving HTTP routes.
//!
//! Mounted on both:
//! - `router(...)`: loopback UI router (`auth_routing_router`, Bearer `ui_token` + `HttpGuard`).
//! - `phone_router(...)`: Pen 2 paired-phone router (behind `require_paired_phone` + scope).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use goat2_contracts::bot::is_valid_bot_avatar_filename;
use goat2_host_media_gen::library::MediaLibrary;
use serde::Deserialize;
use serde_json::json;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::{PeerHttpRequest, extract_remote_machine, proxy_peer_http};

pub const MAX_BOT_AVATAR_BYTES: usize = 5 * 1024 * 1024;
const MAX_JSON_BODY_BYTES: usize = 16 * 1024;
const PEER_PROXY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
struct BotAvatarHttpState {
    host: Option<Arc<dyn WsHost>>,
    data_dir: PathBuf,
    ui_token: Option<String>,
    http_guard: Option<HttpGuard>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FromMediaBody {
    library_item_id: String,
}

/// Loopback UI router (`/api/bots/avatars/*`) authenticated with `ui_token` + `HttpGuard`.
/// Supports `?machine=<nodeId>` 1-hop proxying over Pen 2 to owning fleet peers.
pub fn router(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    build_routes(BotAvatarHttpState {
        host: Some(host),
        data_dir,
        ui_token: Some(ui_token),
        http_guard: Some(http_guard),
    })
}

/// Paired-phone Pen 2 read-only router (`GET /api/bots/avatars/{filename}`).
/// Mounted behind `require_paired_phone` + `orchestration:read`.
pub fn phone_read_router(host: Arc<dyn WsHost>, data_dir: PathBuf) -> Router {
    Router::new()
        .route(
            "/api/bots/avatars/{filename}",
            get(handle_get).options(handle_preflight),
        )
        .with_state(BotAvatarHttpState {
            host: Some(host),
            data_dir,
            ui_token: None,
            http_guard: None,
        })
}

/// Paired-phone Pen 2 mutating router (`POST /api/bots/avatars`, `POST /api/bots/avatars/from-media`).
/// Mounted behind `require_paired_phone` + `orchestration:operate`.
pub fn phone_write_router(host: Arc<dyn WsHost>, data_dir: PathBuf) -> Router {
    Router::new()
        .route(
            "/api/bots/avatars",
            post(handle_upload).options(handle_preflight),
        )
        .route(
            "/api/bots/avatars/from-media",
            post(handle_from_media).options(handle_preflight),
        )
        .with_state(BotAvatarHttpState {
            host: Some(host),
            data_dir,
            ui_token: None,
            http_guard: None,
        })
}

/// Paired-phone Pen 2 router (`/api/bots/avatars/*`).
pub fn phone_router(host: Arc<dyn WsHost>, data_dir: PathBuf) -> Router {
    phone_read_router(host.clone(), data_dir.clone()).merge(phone_write_router(host, data_dir))
}

/// Peer read-only router (`GET /api/bots/avatars/{filename}`) mounted behind `PeerCapability::ReadCards`.
/// `host` is `None` so peer routes never proxy a second hop.
pub fn peer_read_router(data_dir: PathBuf) -> Router {
    Router::new()
        .route("/api/bots/avatars/{filename}", get(handle_get))
        .with_state(BotAvatarHttpState {
            host: None,
            data_dir,
            ui_token: None,
            http_guard: None,
        })
}

/// Peer write router (`POST /api/bots/avatars`, `POST /api/bots/avatars/from-media`) mounted behind
/// `PeerCapability::ManageSettings`. `host` is `None` so peer routes never proxy a second hop.
pub fn peer_write_router(data_dir: PathBuf) -> Router {
    Router::new()
        .route("/api/bots/avatars", post(handle_upload))
        .route("/api/bots/avatars/from-media", post(handle_from_media))
        .with_state(BotAvatarHttpState {
            host: None,
            data_dir,
            ui_token: None,
            http_guard: None,
        })
}

fn build_routes(state: BotAvatarHttpState) -> Router {
    Router::new()
        .route(
            "/api/bots/avatars",
            post(handle_upload).options(handle_preflight),
        )
        .route(
            "/api/bots/avatars/from-media",
            post(handle_from_media).options(handle_preflight),
        )
        .route(
            "/api/bots/avatars/{filename}",
            get(handle_get).options(handle_preflight),
        )
        .with_state(state)
}

async fn handle_preflight(State(state): State<BotAvatarHttpState>, headers: HeaderMap) -> Response {
    match &state.http_guard {
        Some(guard) => cors_preflight_response(
            guard,
            &headers,
            "GET, POST, OPTIONS",
            "authorization, content-type",
        ),
        None => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Body::empty())
            .unwrap_or_else(|_| Response::new(Body::empty())),
    }
}

fn finish(state: &BotAvatarHttpState, headers: &HeaderMap, mut resp: Response) -> Response {
    attach_no_store_headers(&mut resp);
    if let Some(guard) = &state.http_guard {
        attach_origin_cors(guard, headers, &mut resp);
    }
    resp
}

fn check_auth(state: &BotAvatarHttpState, headers: &HeaderMap) -> Result<(), Box<Response>> {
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

fn err_resp(
    state: &BotAvatarHttpState,
    headers: &HeaderMap,
    status: StatusCode,
    code: &str,
    message: &str,
) -> Response {
    finish(
        state,
        headers,
        json_response(status, json!({"error": {"code": code, "message": message}})),
    )
}

fn ext_for_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        _ => None,
    }
}

fn mime_for_filename(filename: &str) -> Option<&'static str> {
    let (_, ext) = filename.rsplit_once('.')?;
    match ext {
        "png" => Some("image/png"),
        "jpg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn reject_symlink_dir(path: &Path) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err("Refusing symlinked avatar storage directory.".into());
    }
    Ok(())
}

fn ensure_avatars_dir(data_dir: &Path) -> Result<PathBuf, String> {
    let bots_dir = data_dir.join("bots");
    reject_symlink_dir(&bots_dir)?;
    std::fs::create_dir_all(&bots_dir).map_err(|e| e.to_string())?;
    let dir = bots_dir.join("avatars");
    reject_symlink_dir(&dir)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

fn persist_avatar_bytes(
    data_dir: &Path,
    bytes: &[u8],
) -> Result<(String, &'static str, usize), String> {
    if bytes.is_empty() {
        return Err("Avatar image is empty.".into());
    }
    if bytes.len() > MAX_BOT_AVATAR_BYTES {
        return Err("Avatar image exceeds 5 MiB limit.".into());
    }
    let mime = goat2_host_media_gen::inputs::sniff_image_mime(bytes)
        .ok_or_else(|| "Unsupported image format; expected PNG, JPEG, WebP, or GIF.".to_owned())?;
    let ext = ext_for_mime(mime)
        .ok_or_else(|| "Unsupported image format; expected PNG, JPEG, WebP, or GIF.".to_owned())?;
    let dir = ensure_avatars_dir(data_dir)?;
    let filename = format!("av_{}.{}", uuid::Uuid::new_v4().simple(), ext);
    let tmp_name = format!(".tmp_{}", uuid::Uuid::new_v4().simple());
    let tmp_path = dir.join(tmp_name);
    let final_path = dir.join(&filename);
    std::fs::write(&tmp_path, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    if let Err(err) = std::fs::rename(&tmp_path, &final_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.to_string());
    }
    Ok((format!("/api/bots/avatars/{filename}"), mime, bytes.len()))
}

fn finish_peer_json(
    state: &BotAvatarHttpState,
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
        return err_resp(
            state,
            headers,
            StatusCode::NOT_IMPLEMENTED,
            "remote_outdated",
            outdated_msg,
        );
    }
    let parsed: serde_json::Value = match serde_json::from_slice(&resp.body) {
        Ok(v) => v,
        Err(_) => {
            return err_resp(
                state,
                headers,
                StatusCode::BAD_GATEWAY,
                "remote_error",
                "The remote machine returned an invalid response.",
            );
        }
    };
    finish(state, headers, json_response(resp.status, parsed))
}

async fn handle_upload(
    State(state): State<BotAvatarHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&state, &headers) {
        return *r;
    }
    let remote_machine = match state
        .host
        .as_deref()
        .map(|h| extract_remote_machine(h, query.as_deref()))
        .transpose()
    {
        Ok(Some(Some((machine_id, _)))) => Some(machine_id),
        Ok(_) => None,
        Err(msg) => {
            return err_resp(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_request",
                msg,
            );
        }
    };
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        content_type.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return err_resp(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Unsupported content type; expected PNG, JPEG, WebP, or GIF.",
        );
    }
    let bytes = match read_bounded_body(&headers, body, MAX_BOT_AVATAR_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return err_resp(
                &state,
                &headers,
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Avatar image exceeds 5 MiB limit.",
            );
        }
    };
    if goat2_host_media_gen::inputs::sniff_image_mime(&bytes) != Some(content_type.as_str()) {
        return err_resp(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Image bytes do not match declared content type.",
        );
    }
    if let (Some(host), Some(machine_id)) = (state.host.as_deref(), remote_machine) {
        return match proxy_peer_http(
            host,
            &machine_id,
            PeerHttpRequest {
                method: "POST",
                path_and_query: "/api/bots/avatars",
                content_type: Some(&content_type),
                body: &bytes,
                max_response_bytes: MAX_JSON_BODY_BYTES,
                timeout: PEER_PROXY_TIMEOUT,
            },
        )
        .await
        {
            Ok(resp) => finish_peer_json(
                &state,
                &headers,
                resp,
                "Update GOAT 2 on that machine to upload custom bot avatars remotely.",
            ),
            Err(err) => err_resp(&state, &headers, err.status(), err.code(), err.message()),
        };
    }
    let data = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || persist_avatar_bytes(&data, &bytes)).await {
        Ok(Ok((avatar_path, mime_type, size_bytes))) => finish(
            &state,
            &headers,
            json_response(
                StatusCode::OK,
                json!({
                    "avatarPath": avatar_path,
                    "mimeType": mime_type,
                    "sizeBytes": size_bytes,
                }),
            ),
        ),
        Ok(Err(msg)) => err_resp(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            &msg,
        ),
        Err(_) => err_resp(
            &state,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "storage_failed",
            "Failed to persist bot avatar.",
        ),
    }
}

async fn handle_from_media(
    State(state): State<BotAvatarHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = check_auth(&state, &headers) {
        return *r;
    }
    let remote_machine = match state
        .host
        .as_deref()
        .map(|h| extract_remote_machine(h, query.as_deref()))
        .transpose()
    {
        Ok(Some(Some((machine_id, _)))) => Some(machine_id),
        Ok(_) => None,
        Err(msg) => {
            return err_resp(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_request",
                msg,
            );
        }
    };
    let bytes = match read_bounded_body(&headers, body, MAX_JSON_BODY_BYTES).await {
        Ok(b) => b,
        Err(r) => return finish(&state, &headers, *r),
    };
    let parsed: FromMediaBody = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => {
            return err_resp(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Invalid JSON body; expected libraryItemId.",
            );
        }
    };
    let id = parsed.library_item_id.trim().to_owned();
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return err_resp(
            &state,
            &headers,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Invalid libraryItemId.",
        );
    }
    if let (Some(host), Some(machine_id)) = (state.host.as_deref(), remote_machine) {
        let payload = json!({ "libraryItemId": id }).to_string();
        return match proxy_peer_http(
            host,
            &machine_id,
            PeerHttpRequest {
                method: "POST",
                path_and_query: "/api/bots/avatars/from-media",
                content_type: Some("application/json"),
                body: payload.as_bytes(),
                max_response_bytes: MAX_JSON_BODY_BYTES,
                timeout: PEER_PROXY_TIMEOUT,
            },
        )
        .await
        {
            Ok(resp) => finish_peer_json(
                &state,
                &headers,
                resp,
                "Update GOAT 2 on that machine to adopt generated bot avatars remotely.",
            ),
            Err(err) => err_resp(&state, &headers, err.status(), err.code(), err.message()),
        };
    }
    let data = state.data_dir.clone();
    let result = tokio::task::spawn_blocking(
        move || -> Result<(String, &'static str, usize), (StatusCode, String)> {
            let lib = MediaLibrary::new(&data)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.safe_message()))?;
            let Some(item) = lib
                .get(&id)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.safe_message()))?
            else {
                return Err((StatusCode::NOT_FOUND, "Media item not found.".into()));
            };
            let (mut file, len) = lib
                .open_item(&item)
                .map_err(|e| (StatusCode::NOT_FOUND, e.safe_message()))?;
            if len as usize > MAX_BOT_AVATAR_BYTES {
                return Err((
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Generated image exceeds 5 MiB avatar limit.".into(),
                ));
            }
            let mut buf = Vec::with_capacity(len as usize);
            file.by_ref()
                .take((MAX_BOT_AVATAR_BYTES + 1) as u64)
                .read_to_end(&mut buf)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            persist_avatar_bytes(&data, &buf).map_err(|msg| (StatusCode::BAD_REQUEST, msg))
        },
    )
    .await;
    match result {
        Ok(Ok((avatar_path, mime_type, size_bytes))) => finish(
            &state,
            &headers,
            json_response(
                StatusCode::OK,
                json!({
                    "avatarPath": avatar_path,
                    "mimeType": mime_type,
                    "sizeBytes": size_bytes,
                }),
            ),
        ),
        Ok(Err((status, msg))) => err_resp(&state, &headers, status, "invalid_request", &msg),
        Err(_) => err_resp(
            &state,
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "storage_failed",
            "Failed to adopt media image as bot avatar.",
        ),
    }
}

async fn handle_get(
    State(state): State<BotAvatarHttpState>,
    AxumPath(filename): AxumPath<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if !is_valid_bot_avatar_filename(&filename) {
        return err_resp(
            &state,
            &headers,
            StatusCode::NOT_FOUND,
            "not_found",
            "Avatar not found.",
        );
    }
    let Some(mime) = mime_for_filename(&filename) else {
        return err_resp(
            &state,
            &headers,
            StatusCode::NOT_FOUND,
            "not_found",
            "Avatar not found.",
        );
    };
    let remote_machine = match state
        .host
        .as_deref()
        .map(|h| extract_remote_machine(h, query.as_deref()))
        .transpose()
    {
        Ok(Some(Some((machine_id, _)))) => Some(machine_id),
        Ok(_) => None,
        Err(msg) => {
            return err_resp(
                &state,
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_request",
                msg,
            );
        }
    };
    let bytes = if let (Some(host), Some(machine_id)) = (state.host.as_deref(), remote_machine) {
        let remote_path = format!("/api/bots/avatars/{filename}");
        match proxy_peer_http(
            host,
            &machine_id,
            PeerHttpRequest {
                method: "GET",
                path_and_query: &remote_path,
                content_type: None,
                body: &[],
                max_response_bytes: MAX_BOT_AVATAR_BYTES,
                timeout: PEER_PROXY_TIMEOUT,
            },
        )
        .await
        {
            Ok(resp) if resp.status == StatusCode::OK => {
                // Defense-in-depth: sniff actual image bytes from peer and match expected raster MIME.
                if goat2_host_media_gen::inputs::sniff_image_mime(&resp.body) != Some(mime) {
                    return err_resp(
                        &state,
                        &headers,
                        StatusCode::BAD_GATEWAY,
                        "remote_error",
                        "Remote avatar bytes failed image validation.",
                    );
                }
                resp.body
            }
            Ok(resp) if resp.status == StatusCode::NOT_FOUND => {
                return err_resp(
                    &state,
                    &headers,
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "Avatar not found.",
                );
            }
            Ok(_) => {
                return err_resp(
                    &state,
                    &headers,
                    StatusCode::BAD_GATEWAY,
                    "remote_error",
                    "Failed to load remote avatar.",
                );
            }
            Err(err) => {
                return err_resp(&state, &headers, err.status(), err.code(), err.message());
            }
        }
    } else {
        let data = state.data_dir.clone();
        let name = filename.clone();
        let read = tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
            let bots_dir = data.join("bots");
            if reject_symlink_dir(&bots_dir).is_err() {
                return None;
            }
            let dir = bots_dir.join("avatars");
            if reject_symlink_dir(&dir).is_err() {
                return None;
            }
            let path = dir.join(&name);
            let meta = std::fs::symlink_metadata(&path).ok()?;
            if !meta.file_type().is_file() || meta.len() as usize > MAX_BOT_AVATAR_BYTES {
                return None;
            }
            std::fs::read(&path).ok()
        })
        .await;
        let Ok(Some(bytes)) = read else {
            return err_resp(
                &state,
                &headers,
                StatusCode::NOT_FOUND,
                "not_found",
                "Avatar not found.",
            );
        };
        bytes
    };
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, bytes.len())
        // Each upload gets a new `av_<uuid>` name and a name is never rewritten: its bytes never change.
        .header(
            header::CACHE_CONTROL,
            crate::http_wire::IMMUTABLE_CACHE_CONTROL,
        )
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; sandbox"),
        )
        .body(Body::from(bytes))
        .unwrap_or_else(|_| Response::new(Body::empty()));
    if let Some(guard) = &state.http_guard {
        attach_origin_cors(guard, &headers, &mut response);
    }
    response
}

#[cfg(test)]
#[path = "bot_avatar_http_tests.rs"]
mod tests;
