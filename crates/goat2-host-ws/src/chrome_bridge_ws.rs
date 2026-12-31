//! The local listener and settings route of the opt-in Chrome WebSocket carrier ([ws_bridge]).
//!
//! The carrier has a loopback port of its own that serves nothing else, so the guard of the host's main port keeps
//! refusing extension origins. The port is open only while the carrier is on, and closes with the router that owns it.
//! With a second switch, a paired browser can also come over Pen ([relay]).

use std::collections::BTreeMap;
use std::future::ready;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::get;
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_host_kit::net::bind_exclusive;
use goat2_host_screen::chrome_bridge::auth::{profile_key, validate_extension_id};
use goat2_host_screen::chrome_bridge::installer::BridgeChannel;
use goat2_host_screen::chrome_bridge::ws_bridge::{
    CODE_TTL, MAX_MESSAGE_BYTES, OPEN_TIMEOUT, Outgoing, PROTOCOL, WsBridge,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::tungstenite;
use tungstenite::Message;
use tungstenite::handshake::server::{ErrorResponse, Request, Response as Upgrade};
use tungstenite::protocol::{CloseFrame, WebSocketConfig};

use crate::account_http::json_response;
use crate::api::WsHost;
use crate::http_common::{
    ErrorEnvelope, HttpAnswer, HttpSurfaceGuard, check_bearer_auth, error_json, finish_no_store,
    preflight, read_bounded_json,
};
use crate::http_guard::HttpGuard;
use crate::peer_http_proxy::extract_remote_machine;

mod relay;

/// Fixed, so that the extension finds the host without being told. Below every system's ephemeral range.
const PORT: u16 = 17_831;
const DEV_PORT: u16 = 17_832;
const PATH: &str = "/chrome-bridge";
/// Connections that have not proved a paired key yet.
const MAX_WAITING: usize = 8;
const MAX_BODY_BYTES: usize = 4 * 1024;
/// How long sessions have to tell their browsers that they end.
const LAST_WORDS: Duration = Duration::from_secs(5);
/// Another GOAT may hold the port, or this one's last listener may still be closing.
const BIND_RETRY: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct Carrier {
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
    bridge: Result<Arc<WsBridge>, &'static str>,
    port: u16,
    listener: Arc<Mutex<Listener>>,
}

#[derive(Default)]
struct Listener {
    /// What the tasks belong to: they end by themselves with it.
    turn: Option<u64>,
    task: Option<JoinHandle<()>>,
    /// The same browsers over Pen.
    relay: Option<JoinHandle<()>>,
    /// Why the port could not be opened yet.
    error: Arc<Mutex<Option<String>>>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        for task in [self.task.take(), self.relay.take()].into_iter().flatten() {
            task.abort();
        }
    }
}

impl HttpSurfaceGuard for Carrier {
    const ENVELOPE: ErrorEnvelope = ErrorEnvelope::Nested;
    fn http_guard(&self) -> Option<&HttpGuard> {
        Some(&self.http_guard)
    }
    fn ui_token(&self) -> Option<&str> {
        Some(&self.ui_token)
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum Action {
    Enable,
    Disable,
    EnableRemote,
    DisableRemote,
    Pair,
    Remove { id: String },
}

/// `/api/browser/chrome-bridge/ws`, and the carrier's listener when it was left on.
pub(crate) fn router(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
) -> Router {
    let port = match BridgeChannel::for_data_dir(&data_dir) {
        BridgeChannel::Stable => PORT,
        BridgeChannel::Dev => DEV_PORT,
    };
    router_on(host, data_dir, ui_token, http_guard, port)
}

static BRIDGES: Mutex<BTreeMap<PathBuf, Weak<WsBridge>>> = Mutex::new(BTreeMap::new());

/// The one bridge of `data_dir`, so that whoever takes a browser's access away ends its open sessions too.
pub(crate) fn shared_bridge(data_dir: &Path) -> std::io::Result<Arc<WsBridge>> {
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_owned());
    let mut bridges = BRIDGES.lock().unwrap_or_else(PoisonError::into_inner);
    bridges.retain(|_, bridge| bridge.strong_count() > 0);
    if let Some(bridge) = bridges.get(&key).and_then(Weak::upgrade) {
        return Ok(bridge);
    }
    let bridge = Arc::new(WsBridge::open(data_dir)?);
    bridges.insert(key, Arc::downgrade(&bridge));
    Ok(bridge)
}

fn router_on(
    host: Arc<dyn WsHost>,
    data_dir: PathBuf,
    ui_token: String,
    http_guard: HttpGuard,
    port: u16,
) -> Router {
    let bridge = shared_bridge(&data_dir).map_err(|err| {
        tracing::warn!(kind = ?err.kind(), "chrome websocket carrier settings cannot be used");
        "chrome-bridge/ws.json in the GOAT data folder cannot be used. Delete it, restart GOAT and pair again."
    });
    let carrier = Carrier {
        host,
        data_dir,
        ui_token,
        http_guard,
        bridge,
        port,
        listener: Arc::default(),
    };
    carrier.follow_setting();
    Router::new()
        .route(
            "/api/browser/chrome-bridge/ws",
            get(read).post(change).options(options),
        )
        .with_state(carrier)
}

impl Carrier {
    /// Opens or closes the port to match the setting.
    fn follow_setting(&self) {
        let mut listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        let turn = |bridge: &Arc<WsBridge>| Some((bridge.clone(), bridge.watch().borrow().turn()?));
        let on = self.bridge.as_ref().ok().and_then(turn);
        if listener.turn == on.as_ref().map(|(_, turn)| *turn) {
            return;
        }
        // Not aborted, so that sessions can still tell their browsers.
        (listener.task, listener.relay) = (None, None);
        let Some((bridge, turn)) = on else {
            *listener = Listener::default();
            return;
        };
        let relay = tokio::spawn(relay::run(bridge.clone(), self.data_dir.clone(), turn));
        let port = self.port;
        let mut bound = bind_exclusive(port);
        let error = Arc::new(Mutex::new(bound.as_ref().err().cloned()));
        let shown = error.clone();
        let task = tokio::spawn(async move {
            let mut state = bridge.watch();
            let mut connections = JoinSet::new();
            let listen = async {
                let (socket, _port_guard) = loop {
                    match bound {
                        Ok(bound) => break bound,
                        Err(_) => tokio::time::sleep(BIND_RETRY).await,
                    }
                    bound = bind_exclusive(port);
                };
                *shown.lock().unwrap_or_else(PoisonError::into_inner) = None;
                accept(bridge, socket, &mut connections).await;
            };
            tokio::select! {
                biased;
                _ = state.wait_for(|state| state.turn() != Some(turn)) => {}
                () = listen => {}
            }
            let told = async { while connections.join_next().await.is_some() {} };
            let _ = tokio::time::timeout(LAST_WORDS, told).await;
        });
        *listener = Listener {
            turn: Some(turn),
            task: Some(task),
            relay: Some(relay),
            error,
        };
    }

    fn status(&self, bridge: &WsBridge) -> Value {
        let listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        let error = listener
            .error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let browsers: Vec<Value> = bridge
            .browsers()
            .into_iter()
            .map(|b| {
                json!({
                    "id": b.id,
                    "extensionId": b.extension_id,
                    "profileKey": profile_key(&b.instance_id),
                    "pairedAtMs": b.paired_at_ms,
                })
            })
            .collect();
        let (remote, unreachable) = bridge.remote();
        json!({
            "enabled": bridge.enabled(),
            "listening": listener.task.is_some() && error.is_none(),
            "port": self.port,
            "error": error,
            "browsers": browsers,
            "codeWaits": bridge.code_waits(),
            "remote": { "enabled": remote, "error": unreachable.filter(|_| remote) },
        })
    }

    /// The caller may use this route and means this machine.
    fn admit(
        &self,
        headers: &HeaderMap,
        query: Option<&str>,
    ) -> Result<Arc<WsBridge>, Box<axum::response::Response>> {
        check_bearer_auth(self, headers)?;
        let refuse = |status, code, message: &str| {
            Err(Box::new(error_json(self, headers, status, code, message)))
        };
        // Another machine's carrier has no peer route yet. Its pairing code never gets one: it is a credential.
        match extract_remote_machine(&*self.host, query) {
            Ok(None) => {}
            Ok(Some(_)) => {
                let message =
                    "Open GOAT on that machine to change its Chrome WebSocket connection.";
                return refuse(StatusCode::NOT_IMPLEMENTED, "local_only", message);
            }
            Err(message) => return refuse(StatusCode::BAD_REQUEST, "invalid_request", message),
        }
        match &self.bridge {
            Ok(bridge) => Ok(bridge.clone()),
            Err(message) => refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "settings_unreadable",
                message,
            ),
        }
    }
}

async fn options(State(carrier): State<Carrier>, headers: HeaderMap) -> axum::response::Response {
    preflight(
        &carrier,
        &headers,
        "GET, POST, OPTIONS",
        "Authorization, Content-Type",
    )
}

async fn read(
    State(carrier): State<Carrier>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    let bridge = carrier.admit(&headers, query.as_deref())?;
    Ok(finish_no_store(
        &carrier,
        &headers,
        json_response(StatusCode::OK, carrier.status(&bridge)),
    ))
}

async fn change(
    State(carrier): State<Carrier>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    let bridge = carrier.admit(&headers, query.as_deref())?;
    let refuse =
        |status, code, message: &str| error_json(&carrier, &headers, status, code, message);
    let action: Action = read_bounded_json(&carrier, &headers, body, MAX_BODY_BYTES, |_| {
        refuse(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Unknown action.",
        )
    })
    .await?;
    let mut code = None;
    let saved = match action {
        Action::Pair => {
            code = bridge.new_code();
            if code.is_none() {
                let message =
                    "Turn the connection on first, and keep at most eight paired browsers.";
                return Ok(refuse(StatusCode::CONFLICT, "cannot_pair", message));
            }
            Ok(true)
        }
        // Off the async threads: a durable write can take seconds.
        change => {
            let (bridge, carrier) = (bridge.clone(), carrier.clone());
            let write = move || {
                let saved = match change {
                    Action::Remove { id } => bridge.remove(&id).map(|_| true),
                    Action::EnableRemote => bridge.set_remote(true),
                    Action::DisableRemote => bridge.set_remote(false),
                    other => bridge
                        .set_enabled(matches!(other, Action::Enable))
                        .map(|()| true),
                };
                // Here, so that the port follows even when the caller went away during the write.
                carrier.follow_setting();
                saved
            };
            let written = tokio::task::spawn_blocking(write).await;
            written.unwrap_or_else(|err| Err(std::io::Error::other(err)))
        }
    };
    if let Ok(false) = saved {
        let message = "Turn the connection on first, then try again.";
        return Ok(refuse(StatusCode::CONFLICT, "cannot_change", message));
    }
    if let Err(err) = saved {
        tracing::warn!(kind = ?err.kind(), "chrome websocket carrier settings were not saved");
        let message = "The GOAT data folder could not be written. Turning on did not happen. Turning off or removing a browser lasts until GOAT restarts.";
        return Ok(refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "not_saved",
            message,
        ));
    }
    let mut status = carrier.status(&bridge);
    if let Some(code) = code {
        status["pairing"] = json!({ "code": code, "expiresInMs": CODE_TTL.as_millis() as u64 });
    }
    Ok(finish_no_store(
        &carrier,
        &headers,
        json_response(StatusCode::OK, status),
    ))
}

async fn accept(bridge: Arc<WsBridge>, listener: TcpListener, connections: &mut JoinSet<()>) {
    let waiting = Arc::new(Semaphore::new(MAX_WAITING));
    loop {
        tokio::select! {
            Some(_) = connections.join_next() => {}
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    if let Ok(place) = waiting.clone().try_acquire_owned() {
                        connections.spawn(connect(bridge.clone(), stream, place));
                    }
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }
}

#[allow(clippy::result_large_err)] // reason: tungstenite's callback fixes the error type
async fn connect(bridge: Arc<WsBridge>, stream: TcpStream, waiting: OwnedSemaphorePermit) {
    let deadline = tokio::time::Instant::now() + OPEN_TIMEOUT;
    let mut extension_id = None;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let upgrade = tokio_tungstenite::accept_hdr_async_with_config(
        stream,
        |request: &Request, response: Upgrade| admit_upgrade(request, response, &mut extension_id),
        Some(config),
    );
    let Ok(Ok(socket)) = tokio::time::timeout_at(deadline, upgrade).await else {
        return;
    };
    let Some(extension_id) = extension_id else {
        return;
    };
    let (tx, rx) = socket.split();
    let tx = tx.with(|out| {
        ready(Ok::<_, tungstenite::Error>(match out {
            Outgoing::Message(bytes) => Message::Binary(bytes.into()),
            Outgoing::Close(why) => Message::Close(Some(CloseFrame {
                code: (why as u16).into(),
                reason: "".into(),
            })),
        }))
    });
    // Text ends the stream: the protocol has none. Pings are answered by the socket itself.
    let rx = rx
        .take_while(|message| {
            ready(matches!(
                message,
                Ok(Message::Binary(_) | Message::Ping(_) | Message::Pong(_))
            ))
        })
        .filter_map(|message| {
            ready(match message {
                Ok(Message::Binary(bytes)) => Some(bytes.to_vec()),
                _ => None,
            })
        });
    bridge
        .serve(&extension_id, None, deadline, waiting, tx, rx)
        .await;
}

/// Lets in one kind of request: a browser extension that asks for this protocol. Browsers set `Origin` themselves, so no
/// web page passes. Other programs can forge it and still have to prove a paired key.
#[allow(clippy::result_large_err)] // reason: tungstenite's callback fixes the error type
fn admit_upgrade(
    request: &Request,
    mut response: Upgrade,
    extension_id: &mut Option<String>,
) -> Result<Upgrade, ErrorResponse> {
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let id = match (origins.next(), origins.next()) {
        (Some(origin), None) => origin
            .to_str()
            .ok()
            .and_then(|o| o.strip_prefix("chrome-extension://")),
        _ => None,
    };
    let offered = request
        .headers()
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok());
    let speaks = offered.is_some_and(|v| v.split(',').any(|p| p.trim() == PROTOCOL));
    match id.filter(|id| validate_extension_id(id) && speaks && request.uri().path() == PATH) {
        Some(id) => {
            *extension_id = Some(id.to_owned());
            let protocol = header::HeaderValue::from_static(PROTOCOL);
            response
                .headers_mut()
                .insert(header::SEC_WEBSOCKET_PROTOCOL, protocol);
            Ok(response)
        }
        None => {
            let mut refused = ErrorResponse::new(None);
            *refused.status_mut() = StatusCode::FORBIDDEN;
            Err(refused)
        }
    }
}

#[cfg(test)]
#[path = "chrome_bridge_ws_tests.rs"]
mod tests;
