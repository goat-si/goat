//! Authenticated WebSocket subscriptions for the UI.

pub mod peer;
pub mod phone;
#[cfg(test)]
pub(crate) mod test_ping;

mod cards;
mod connection;
mod feeds;
mod feeds_extra;
mod framing;
#[cfg(test)]
mod tests;
mod thread_replay;
mod thread_stream;

use std::sync::Arc;

use crate::{api::WsHost, util};
use axum::{
    Router,
    extract::{Query, State, WebSocketUpgrade},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;

pub use cards::OverflowTrigger;
pub use framing::WsOptions;

#[allow(unused_imports)]
pub(crate) use feeds_extra::{diff_fleet_summary, project_fleet_summary};
#[allow(unused_imports)]
pub(crate) use framing::{Outgoing, Tagged, WriterPause, retired};

// Internal re-exports kept on `crate::ws` so sibling modules (`peer.rs`, `phone.rs`) and tests
// continue using `super::*` / `crate::ws::*` unchanged.
use cards::cards;
use connection::{App, connection};
use feeds::InboxWires;
use framing::{AFTER_CARDS_SENT, Sub, Tx, error, send};

#[cfg(test)]
use cards::CardsSeen;
#[cfg(test)]
use feeds::{INBOX_FRAME_MAX_BYTES, InboxWireCell, inbox, inbox_frame};
#[cfg(test)]
use feeds_extra::phones_feed;
#[cfg(test)]
use framing::{
    ANSWER_TOO_LARGE, Body, FRAME_TOO_LARGE, OVER_CAP_WARNINGS, over_cap_refusal, within_frame_cap,
};
#[cfg(test)]
use thread_replay::{REPLAY_RULE, replay};
#[cfg(test)]
use thread_stream::{pieces, text_matches_at};

/// Kernel send buffer of each connection (set on the listening socket, which accepted sockets
/// inherit). The host's per-connection queue cap only bounds memory if the kernel cannot hold
/// megabytes more: Linux autotunes loopback buffers up to tcp_wmem (4 MiB on lidge), so a client
/// that stopped reading got about 4 MB before the cap filled (P5-N, owner option a).
/// Linux doubles the requested value for its own bookkeeping, so the ceiling there is 512 KiB.
pub const WS_SEND_BUFFER_BYTES: u32 = 256 * 1024;

/// Bound the kernel send buffer of a socket that will listen for UI and agent connections.
pub fn bound_send_buffer(socket: &tokio::net::TcpSocket) -> std::io::Result<()> {
    socket.set_send_buffer_size(WS_SEND_BUFFER_BYTES)
}

/// A loopback listener from the production bind path ([crate::server::bind_exclusive]), so the
/// ws tests fail if that path stops bounding the send buffer. The port guard lives as long as
/// the test process.
#[cfg(test)]
pub(crate) fn test_listener() -> tokio::net::TcpListener {
    let (listener, guard) = crate::server::bind_exclusive(0).unwrap();
    std::mem::forget(guard);
    listener
}

#[derive(Deserialize)]
struct Auth {
    token: Option<String>,
    ticket: Option<String>,
}

pub fn router(host: Arc<dyn WsHost>) -> Router {
    router_with(host, WsOptions::default())
}
pub fn router_with(host: Arc<dyn WsHost>, options: WsOptions) -> Router {
    router_inner(host, options, None, None)
}
pub fn router_with_tickets(
    host: Arc<dyn WsHost>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
) -> Router {
    router_inner(host, WsOptions::default(), Some(tickets), None)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticsQuery {
    #[serde(default)]
    include_logs: Option<bool>,
    #[serde(default)]
    log_limit: Option<usize>,
    #[serde(default)]
    min_log_level: Option<crate::diagnostics::HostLogLevel>,
    #[serde(default)]
    log_category: Option<String>,
    #[serde(default)]
    rescan_strays: Option<bool>,
    #[serde(default)]
    rescan_storage: Option<bool>,
}

/// [router_with] with a test's [WriterPause].
#[cfg(test)]
fn router_paused(
    host: Arc<dyn WsHost>,
    options: WsOptions,
    pause: Option<Arc<WriterPause>>,
) -> Router {
    router_inner(host, options, None, pause)
}
fn router_inner(
    host: Arc<dyn WsHost>,
    options: WsOptions,
    ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
    pause: Option<Arc<WriterPause>>,
) -> Router {
    Router::new()
        .route("/ws", get(upgrade))
        .route("/diagnostics", get(get_diagnostics))
        .with_state(App {
            host,
            options,
            inbox_wires: Arc::default(),
            ws_tickets,
            pause,
        })
}

async fn get_diagnostics(
    State(app): State<App>,
    Query(query): Query<DiagnosticsQuery>,
    headers: HeaderMap,
) -> Response {
    let header = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let expected = app.host.ui_token();
    if !header.is_some_and(|s| util::token_eq(s, &expected)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let opts = crate::diagnostics::HostDiagnosticsOptions {
        include_logs: query.include_logs.unwrap_or(true),
        log_limit: query
            .log_limit
            .unwrap_or(100)
            .clamp(1, crate::diagnostics::DEFAULT_RING_CAPACITY),
        min_log_level: query.min_log_level,
        log_category: query.log_category,
        rescan_strays: query.rescan_strays.unwrap_or(false),
        rescan_storage: query.rescan_storage.unwrap_or(false),
    };
    match app.host.diagnostics_snapshot(opts).await {
        Some(snapshot) => axum::Json(snapshot).into_response(),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
fn phone_app(host: Arc<dyn WsHost>, options: WsOptions, inbox_wires: Arc<InboxWires>) -> App {
    App {
        host,
        options,
        inbox_wires,
        ws_tickets: None,
        pause: None,
    }
}

async fn upgrade(
    State(app): State<App>,
    Query(auth): Query<Auth>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Some(raw_ticket) = auth.ticket.as_deref() {
        let Some(store) = &app.ws_tickets else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        let origin = headers
            .get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok());
        let Ok(principal) = store.consume_for_origin(raw_ticket, origin) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        if principal.scope != "ws" {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    } else {
        let header = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "));
        let expected = app.host.ui_token();
        if !header.is_some_and(|s| util::token_eq(s, &expected))
            && !auth
                .token
                .as_deref()
                .is_some_and(|s| util::token_eq(s, &expected))
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| connection(socket, app, None))
}
