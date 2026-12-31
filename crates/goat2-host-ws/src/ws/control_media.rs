//! Dedicated zero-`/ws` binary control media + human takeover input WebSocket and ticket/revoke
//! HTTP endpoints (`/api/control/media/ticket`, `/api/control/media/revoke`, `/ws/control/media`).
//!
//! Security & privacy invariants:
//! - Mounted inside `auth_routing_router` with full `HttpGuard` Origin/CORS/preflight protection
//!   and `Cache-Control: no-store` (+0 lines in `crates/goat2-host/src/` and `goat2-host-core/src/`).
//! - Dedicated single-use 30s HMAC `WsTicketStore` with strict `scope == "control_media"`,
//!   cryptographically isolated from `/auth/ws-ticket`, binding `(session_id, surface, thread_id,
//!   target_id, is_remote, origin)`.
//! - Subscribes directly to existing `host.preview_frames()` (`LiveFramesHub`) and
//!   `host.browser_preview_frames()` (`BrowserLiveFramesHub`), inheriting `DisplayMaskPolicy`,
//!   `undelivered_private` carry, `LiveStateSignal` generation fencing, and capture switches.
//! - Routes all human takeover input (`takeControl`, `releaseControl`, `input`, max 16 KiB inbound)
//!   through `LiveViewControlQueue` (`ControlAlive`, lease checks, `not_in_control` refusal) with a
//!   dedicated lossless control `Tx` that never sends frames on `/ws`.
//! - Refuses `surface = "phone"` (`ControlMediaSurface::Phone`) fail-closed (`403` / `not_allowed`)
//!   so phone live-view policy is never bypassed.
//! - Revocation (`POST /api/control/media/revoke` or remote `LiveAccessFence::on_lowered`) flips
//!   lock-free atomics, clears the pending media slot, cancels any in-flight `sink.send` via a
//!   biased `tokio::select!`, releases active takeover leases, and immediately closes with `4401`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use axum::extract::{Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    LiveAccessMode, LiveViewInputEvent, PreviewFrameEvent, PreviewFrameMime, PreviewFrameNoPicture,
    PreviewFrameSurface, ThreadId, screen_relay::ScreenRelayTabId,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc;

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::auth::ws_ticket::{WsTicketPrincipal, WsTicketStore};
use crate::http_guard::{HttpGuard, parse_canonical_origin};
use crate::screen::control_media::{
    AdaptiveCadence, CONTROL_MEDIA_CLOSE_REVOKED, ControlMediaCodec, ControlMediaFrameEnvelope,
    ControlMediaStreamHub, ControlMediaSurface, ControlSignal, DedupDecision, DualMediaQueue,
    FLAG_KEYFRAME, FLAG_TAKEOVER_ACTIVE, OutboundMediaItem, encode_signal_envelope,
    shared_control_media_hub_for_data_dir,
};
use crate::screen::live_frames::LiveStateSignal;

use super::{
    LiveViewControlQueue, Outgoing, PREVIEW_HOST_LIMIT_MESSAGE, PreviewHostSlot, Tx, live_access,
};

pub const CONTROL_MEDIA_TICKET_PATH: &str = "/api/control/media/ticket";
pub const CONTROL_MEDIA_REVOKE_PATH: &str = "/api/control/media/revoke";
pub const CONTROL_MEDIA_WS_PATH: &str = "/ws/control/media";

const CONTROL_MEDIA_TICKET_SCOPE: &str = "control_media";
const MAX_HTTP_BODY_BYTES: usize = 16 * 1024;
const MAX_INBOUND_WS_BYTES: usize = 16 * 1024;
const MAX_TICKET_META_ENTRIES: usize = 1_024;
const TICKET_META_TTL: Duration = Duration::from_secs(60);
const CLOSE_SEND_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct BoundTicketMeta {
    session_id: String,
    surface: ControlMediaSurface,
    thread_id: String,
    target_id: Option<String>,
    bundle_id: Option<String>,
    max_width: Option<u32>,
    frame_interval_ms: Option<u32>,
    frame_cap: Option<goat2_contracts::PreviewFrameCap>,
    is_remote: bool,
    expires_at: Instant,
}

#[derive(Clone)]
struct ControlMediaState {
    host: Arc<dyn WsHost>,
    ui_token: String,
    http_guard: HttpGuard,
    tickets: WsTicketStore,
    ticket_meta: Arc<Mutex<HashMap<String, BoundTicketMeta>>>,
    hub: Arc<ControlMediaStreamHub>,
    /// Optional deterministic test hook invoked after popping a binary frame and before `sink.send`.
    #[cfg(test)]
    before_binary_send: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl ControlMediaState {
    fn new(
        host: Arc<dyn WsHost>,
        data_dir: PathBuf,
        ui_token: String,
        http_guard: HttpGuard,
    ) -> Self {
        let hub = shared_control_media_hub_for_data_dir(&data_dir);
        Self {
            host,
            ui_token,
            http_guard,
            tickets: WsTicketStore::default(),
            ticket_meta: Arc::new(Mutex::new(HashMap::new())),
            hub,
            #[cfg(test)]
            before_binary_send: None,
        }
    }

    fn insert_ticket_meta(&self, key: String, meta: BoundTicketMeta) {
        let now = Instant::now();
        let mut map = self
            .ticket_meta
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.retain(|_, v| now <= v.expires_at);
        if map.len() >= MAX_TICKET_META_ENTRIES {
            let oldest = map
                .iter()
                .min_by_key(|(_, v)| v.expires_at)
                .map(|(k, _)| k.clone());
            if let Some(old_key) = oldest {
                map.remove(&old_key);
            }
        }
        map.insert(key, meta);
    }

    fn take_ticket_meta(&self, key: &str) -> Option<BoundTicketMeta> {
        let now = Instant::now();
        let mut map = self
            .ticket_meta
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.retain(|_, v| now <= v.expires_at);
        map.remove(key)
    }
}

/// Mount `/api/control/media/{ticket,revoke}` and `/ws/control/media` in one `HttpGuard`-backed router.
pub fn router(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    let state = ControlMediaState::new(host, data_dir, ui_token, http_guard);
    build_router(state)
}

fn build_router(state: ControlMediaState) -> Router {
    Router::new()
        .route(
            CONTROL_MEDIA_TICKET_PATH,
            post(handle_mint_ticket).options(handle_options),
        )
        .route(
            CONTROL_MEDIA_REVOKE_PATH,
            post(handle_revoke).options(handle_options),
        )
        .route(CONTROL_MEDIA_WS_PATH, get(handle_ws_upgrade))
        .with_state(state)
}

async fn handle_options(State(state): State<ControlMediaState>, headers: HeaderMap) -> Response {
    cors_preflight_response(
        &state.http_guard,
        &headers,
        "GET, POST, OPTIONS",
        "authorization, content-type",
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MintTicketRequest {
    surface: String,
    thread_id: String,
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default)]
    bundle_id: Option<String>,
    #[serde(default)]
    max_width: Option<u32>,
    #[serde(default)]
    frame_interval_ms: Option<u32>,
    #[serde(default)]
    frame_cap: Option<goat2_contracts::PreviewFrameCap>,
    #[serde(default)]
    is_remote: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MintTicketResponse {
    ticket: String,
    session_id: String,
    expires_in_secs: u64,
    expires_at_ms: u64,
    ws_path: &'static str,
}

async fn handle_mint_ticket(
    State(state): State<ControlMediaState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut resp = json_response(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" }));
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }

    let raw_origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok());
    let bound_origin = match raw_origin {
        Some(raw) => match parse_canonical_origin(raw) {
            Ok(canonical) if state.http_guard.allowed_origin_header(&headers).is_some() => {
                Some(canonical)
            }
            _ => {
                let mut resp = json_response(
                    StatusCode::FORBIDDEN,
                    json!({ "error": "origin_not_allowed" }),
                );
                attach_no_store_headers(&mut resp);
                return resp;
            }
        },
        None => None,
    };

    let bytes = match read_bounded_body(&headers, body, MAX_HTTP_BODY_BYTES).await {
        Ok(b) => b,
        Err(mut resp) => {
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            attach_no_store_headers(&mut resp);
            return *resp;
        }
    };
    let req: MintTicketRequest = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(_) => {
            let mut resp = json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_request" }),
            );
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            attach_no_store_headers(&mut resp);
            return resp;
        }
    };

    let Some(surface) = ControlMediaSurface::parse(&req.surface) else {
        let mut resp = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_surface" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    };

    // Binding Condition A: fail-closed for Phone surface so phone live-view policy is never bypassed.
    if surface == ControlMediaSurface::Phone {
        let mut resp = json_response(
            StatusCode::FORBIDDEN,
            json!({
                "error": "not_allowed",
                "message": "Phone live streaming uses the policy-gated phone media path."
            }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }

    let thread_id = req.thread_id.trim();
    if thread_id.is_empty() || thread_id.len() > 256 {
        let mut resp = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_thread_id" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }

    if req.max_width == Some(0) || req.frame_interval_ms == Some(0) {
        let mut resp = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_dimensions_or_interval" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }

    let session_id = format!("cms_{}", uuid::Uuid::new_v4().simple());
    let mut principal = WsTicketPrincipal::new(session_id.clone(), CONTROL_MEDIA_TICKET_SCOPE);
    if let Some(origin) = bound_origin {
        principal = principal.with_origin(origin);
    }

    let minted = match state.tickets.mint(principal) {
        Ok(m) => m,
        Err(_) => {
            let mut resp = json_response(
                StatusCode::TOO_MANY_REQUESTS,
                json!({ "error": "ticket_capacity_exceeded" }),
            );
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            attach_no_store_headers(&mut resp);
            return resp;
        }
    };

    state.insert_ticket_meta(
        session_id.clone(),
        BoundTicketMeta {
            session_id: session_id.clone(),
            surface,
            thread_id: thread_id.to_owned(),
            target_id: req.target_id,
            bundle_id: req.bundle_id,
            max_width: req.max_width,
            frame_interval_ms: req.frame_interval_ms,
            frame_cap: req.frame_cap,
            is_remote: req.is_remote,
            expires_at: Instant::now() + TICKET_META_TTL,
        },
    );

    let payload = MintTicketResponse {
        ticket: minted.ticket,
        session_id,
        expires_in_secs: minted.expires_in_secs,
        expires_at_ms: minted.expires_at_ms,
        ws_path: CONTROL_MEDIA_WS_PATH,
    };
    let mut resp = json_response(StatusCode::OK, json!(payload));
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    attach_no_store_headers(&mut resp);
    resp
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeRequest {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

async fn handle_revoke(
    State(state): State<ControlMediaState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if !auth_ok(&headers, &state.ui_token) {
        let mut resp = json_response(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" }));
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }

    let bytes = match read_bounded_body(&headers, body, MAX_HTTP_BODY_BYTES).await {
        Ok(b) => b,
        Err(mut resp) => {
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            attach_no_store_headers(&mut resp);
            return *resp;
        }
    };
    let req: RevokeRequest = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(_) => {
            let mut resp = json_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_request" }),
            );
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            attach_no_store_headers(&mut resp);
            return resp;
        }
    };

    let reason = req
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .unwrap_or("session_revoked");

    let mut revoked_count = 0usize;
    if let Some(session_id) = req
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if state.hub.revoke_session(session_id, reason) {
            revoked_count += 1;
        }
    } else if let Some(thread_id) = req
        .thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        revoked_count += state.hub.revoke_thread(thread_id, reason);
    } else {
        let mut resp = json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "missing_session_or_thread_id" }),
        );
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        attach_no_store_headers(&mut resp);
        return resp;
    }

    let mut resp = json_response(
        StatusCode::OK,
        json!({ "ok": true, "revoked": revoked_count }),
    );
    attach_origin_cors(&state.http_guard, &headers, &mut resp);
    attach_no_store_headers(&mut resp);
    resp
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WsAuthQuery {
    #[serde(default)]
    ticket: Option<String>,
    #[serde(default)]
    surface: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
}

async fn handle_ws_upgrade(
    State(state): State<ControlMediaState>,
    Query(query): Query<WsAuthQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(raw_ticket) = query.ticket.as_deref() else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok());
    let Ok(principal) = state.tickets.consume_for_origin(raw_ticket, origin) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if principal.scope != CONTROL_MEDIA_TICKET_SCOPE {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(meta) = state.take_ticket_meta(&principal.subject) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if state.hub.is_session_revoked(&meta.session_id) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if meta.surface == ControlMediaSurface::Phone {
        return (StatusCode::FORBIDDEN, "not_allowed").into_response();
    }
    // If query params explicitly name surface or threadId, enforce exact binding match.
    if let Some(q_surface) = query.surface.as_deref()
        && ControlMediaSurface::parse(q_surface) != Some(meta.surface)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Some(q_thread) = query.thread_id.as_deref()
        && q_thread != meta.thread_id
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let Some(preview_surface) = preview_surface_of(meta.surface) else {
        return (StatusCode::FORBIDDEN, "not_allowed").into_response();
    };

    // Remote sessions are gated by LiveAccessFence; local UI sessions are never fenced by remote opt-out.
    if meta.is_remote
        && let Err(_denied) =
            live_access::admit(&*state.host, preview_surface, LiveAccessMode::View)
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let Some(host_slot) = PreviewHostSlot::acquire() else {
        return (StatusCode::TOO_MANY_REQUESTS, PREVIEW_HOST_LIMIT_MESSAGE).into_response();
    };

    ws.max_message_size(MAX_INBOUND_WS_BYTES)
        .max_frame_size(MAX_INBOUND_WS_BYTES)
        .on_upgrade(move |socket| session::run_control_media_socket(socket, state, meta, host_slot))
}

fn preview_surface_of(surface: ControlMediaSurface) -> Option<PreviewFrameSurface> {
    match surface {
        ControlMediaSurface::Desktop => Some(PreviewFrameSurface::Desktop),
        ControlMediaSurface::Browser => Some(PreviewFrameSurface::Browser),
        ControlMediaSurface::Phone => None,
    }
}

#[path = "control_media_session.rs"]
mod session;
#[cfg(test)]
use session::forward_preview_event;

/// Helper kept for compiling tests that verify FLAG_TAKEOVER_ACTIVE constant visibility.
#[allow(dead_code, reason = "re-exported for control media integration tests")]
pub(crate) const _TAKEOVER_FLAG: u8 = FLAG_TAKEOVER_ACTIVE;

#[cfg(test)]
#[path = "control_media_tests.rs"]
mod tests;
