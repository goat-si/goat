//! Outbound WebSocket bridge loop (`wss://<gateway>/host/connect`) for Remote MCP Connect.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::{REMOTE_MCP_MAX_REQUEST_BYTES, REMOTE_MCP_MAX_RESPONSE_BYTES, RemoteMcpDispatcher};
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_host_kit::auth::remote_mcp::{
    REMOTE_MCP_GATEWAY_URL_ENV, validate_trusted_remote_mcp_gateway_url,
};
use goat2_host_kit::auth::{RemoteExternalMcp, RemoteMcpScope};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use super::{
    REMOTE_MCP_MAX_IN_FLIGHT, REMOTE_MCP_REQUEST_TIMEOUT, RemoteMcpTestOverrides,
    RemoteMcpTunnelState, RuntimeSlot, read_entitlement_token_from, resolve_node_id_from,
    sanitize_upstream_message,
};

const TUNNEL_SHUTDOWN_GRACE: Duration = Duration::from_millis(250);

const DEFAULT_WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_WS_PING_INTERVAL: Duration = Duration::from_secs(25);
const DEFAULT_WS_PONG_TIMEOUT: Duration = Duration::from_secs(15);
const WS_MAX_MESSAGE_BYTES: usize = REMOTE_MCP_MAX_REQUEST_BYTES + 16 * 1024;
const WS_MAX_FRAME_BYTES: usize = REMOTE_MCP_MAX_REQUEST_BYTES + 16 * 1024;
const OUTBOUND_CONTROL_SEND_TIMEOUT: Duration = Duration::from_millis(200);
const OUTBOUND_RESPONSE_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const WRITER_FLUSH_TIMEOUT: Duration = Duration::from_millis(150);
const RECONNECT_MIN: Duration = Duration::from_millis(250);
const RECONNECT_MAX: Duration = Duration::from_secs(10);
/// A connection that lasted this long worked, and the next wait starts over. A gateway that accepts
/// and hangs up at once was reconnected to several times a second for as long as it did so.
const RECONNECT_RESET_AFTER: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
pub struct WsTimingConfig {
    pub connect_timeout: Duration,
    pub ping_interval: Duration,
    pub pong_timeout: Duration,
}

impl WsTimingConfig {
    fn from_overrides(overrides: &Arc<Mutex<RemoteMcpTestOverrides>>) -> Self {
        let guard = overrides.lock().unwrap_or_else(|p| p.into_inner());
        Self {
            connect_timeout: guard.connect_timeout.unwrap_or(DEFAULT_WS_CONNECT_TIMEOUT),
            ping_interval: guard.ping_interval.unwrap_or(DEFAULT_WS_PING_INTERVAL),
            pong_timeout: guard.pong_timeout.unwrap_or(DEFAULT_WS_PONG_TIMEOUT),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub struct TestInFlightHook {
    pub started: tokio::sync::Notify,
    pub gate: tokio::sync::Notify,
    pub dropped: std::sync::atomic::AtomicUsize,
}

#[cfg(any(test, feature = "test-support"))]
struct TestInFlightDropGuard(Arc<TestInFlightHook>);

#[cfg(any(test, feature = "test-support"))]
impl Drop for TestInFlightDropGuard {
    fn drop(&mut self) {
        self.0
            .dropped
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

pub(super) async fn await_or_abort_tunnel(task: tokio::task::JoinHandle<()>) {
    let abort_handle = task.abort_handle();
    if tokio::time::timeout(TUNNEL_SHUTDOWN_GRACE, task)
        .await
        .is_err()
    {
        abort_handle.abort();
    }
}

pub(super) fn configured_gateway_url_from(
    overrides: &Arc<Mutex<RemoteMcpTestOverrides>>,
) -> Option<String> {
    if let Some(url) = overrides
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .configured_gateway_url
        .clone()
    {
        return Some(url);
    }
    std::env::var(REMOTE_MCP_GATEWAY_URL_ENV).ok()
}

pub(super) async fn run_tunnel_loop(
    runtime: Arc<Mutex<RuntimeSlot>>,
    overrides: Arc<Mutex<RemoteMcpTestOverrides>>,
    data_dir: PathBuf,
    gateway_url: String,
    dispatcher: RemoteMcpDispatcher,
    generation: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut backoff = RECONNECT_MIN;

    loop {
        if *shutdown_rx.borrow() {
            return;
        }
        update_state(&runtime, generation, RemoteMcpTunnelState::Connecting, None);

        let Some(token) = read_entitlement_token_from(&data_dir, &overrides) else {
            update_state(
                &runtime,
                generation,
                RemoteMcpTunnelState::Error,
                Some("Sign in to GOAT cloud to connect Remote MCP.".to_owned()),
            );
            if wait_or_shutdown(&mut shutdown_rx, Duration::from_secs(2)).await {
                return;
            }
            continue;
        };

        let configured_gw = configured_gateway_url_from(&overrides);
        let ws_url = match gateway_to_ws_connect_url(&gateway_url, configured_gw.as_deref()) {
            Ok(url) => url,
            Err(err) => {
                update_state(&runtime, generation, RemoteMcpTunnelState::Error, Some(err));
                return;
            }
        };

        let node_id = resolve_node_id_from(&data_dir, &overrides).await;
        let mut request = match ws_url.as_str().into_client_request() {
            Ok(req) => req,
            Err(_) => {
                update_state(
                    &runtime,
                    generation,
                    RemoteMcpTunnelState::Error,
                    Some("Invalid Remote MCP WebSocket URL.".to_owned()),
                );
                return;
            }
        };

        let Ok(auth_hdr) = HeaderValue::from_str(&format!("Bearer {token}")) else {
            update_state(
                &runtime,
                generation,
                RemoteMcpTunnelState::Error,
                Some("Host entitlement token contains invalid header characters.".to_owned()),
            );
            if wait_or_shutdown(&mut shutdown_rx, Duration::from_secs(5)).await {
                return;
            }
            continue;
        };
        request.headers_mut().insert("authorization", auth_hdr);
        if let Some(ref nid) = node_id
            && let Ok(hdr) = HeaderValue::from_str(nid)
        {
            request.headers_mut().insert("x-goat-node-id", hdr);
        }

        let timing = WsTimingConfig::from_overrides(&overrides);
        let ws_cfg = WebSocketConfig::default()
            .max_message_size(Some(WS_MAX_MESSAGE_BYTES))
            .max_frame_size(Some(WS_MAX_FRAME_BYTES));

        let connector = tokio_tungstenite::Connector::Rustls(goat2_pen_net::tls::default_tls());
        let connect_result = tokio::select! {
            biased;
            _ = wait_shutdown(&mut shutdown_rx) => return,
            res = tokio::time::timeout(
                timing.connect_timeout,
                tokio_tungstenite::connect_async_tls_with_config(
                    request,
                    Some(ws_cfg),
                    false,
                    Some(connector),
                ),
            ) => res,
        };

        match connect_result {
            Ok(Ok((ws_stream, _))) => {
                let connected = tokio::time::Instant::now();
                update_state(&runtime, generation, RemoteMcpTunnelState::Connected, None);
                #[cfg(any(test, feature = "test-support"))]
                let in_flight_hook = overrides
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .in_flight_hook
                    .clone();
                let closed_by_shutdown = serve_ws_session(
                    ws_stream,
                    dispatcher.clone(),
                    &mut shutdown_rx,
                    timing,
                    #[cfg(any(test, feature = "test-support"))]
                    in_flight_hook,
                )
                .await;
                if closed_by_shutdown {
                    return;
                }
                if connected.elapsed() >= RECONNECT_RESET_AFTER {
                    backoff = RECONNECT_MIN;
                }
                update_state(
                    &runtime,
                    generation,
                    RemoteMcpTunnelState::Connecting,
                    Some("Gateway connection closed; reconnecting.".to_owned()),
                );
            }
            Ok(Err(err)) => {
                let is_tls_failure = matches!(err, tokio_tungstenite::tungstenite::Error::Tls(_))
                    || (matches!(err, tokio_tungstenite::tungstenite::Error::Io(_))
                        && goat2_host_kit::outbound::classify_error_chain(&err)
                            != goat2_host_kit::outbound::TlsHandshakeFailureKind::Other);
                if is_tls_failure
                    && let Ok(parsed) = url::Url::parse(&ws_url)
                    && parsed.scheme().eq_ignore_ascii_case("wss")
                {
                    let endpoint = goat2_host_kit::outbound::endpoint_key_from_url(&parsed);
                    let _ = goat2_host_kit::outbound::shared_tls_log_limiter()
                        .log_error_chain(&endpoint, &err);
                }
                let safe_msg =
                    sanitize_upstream_message(&format!("Gateway connect failed: {err}"), &token);
                update_state(
                    &runtime,
                    generation,
                    RemoteMcpTunnelState::Error,
                    Some(safe_msg),
                );
            }
            Err(_) => {
                update_state(
                    &runtime,
                    generation,
                    RemoteMcpTunnelState::Error,
                    Some("Gateway connect timed out.".to_owned()),
                );
            }
        }

        // Between half and all of the step, so hosts cut off together do not come back together.
        let wait = backoff.mul_f64(rand::random_range(0.5..=1.0));
        if wait_or_shutdown(&mut shutdown_rx, wait).await {
            return;
        }
        backoff = (backoff * 2).min(RECONNECT_MAX);
    }
}

pub async fn serve_ws_session<S>(
    ws_stream: tokio_tungstenite::WebSocketStream<S>,
    dispatcher: RemoteMcpDispatcher,
    shutdown_rx: &mut watch::Receiver<bool>,
    timing: WsTimingConfig,
    #[cfg(any(test, feature = "test-support"))] in_flight_hook: Option<Arc<TestInFlightHook>>,
) -> bool
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, mut stream) = ws_stream.split();
    // Separate priority queues so bursts of pre-semaphore error replies (`err_tx`) can never
    // starve control frames (`Ping`/`Pong`/`Close`) or valid dispatched `mcp_response` frames.
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<Message>(16);
    let (resp_tx, mut resp_rx) = mpsc::channel::<Message>(32);
    let (err_tx, mut err_rx) = mpsc::channel::<Message>(16);
    let (writer_done_tx, mut writer_done_rx) = oneshot::channel::<()>();
    let in_flight = Arc::new(Semaphore::new(REMOTE_MCP_MAX_IN_FLIGHT));
    let mut in_flight_tasks: JoinSet<()> = JoinSet::new();

    let writer = tokio::spawn(async move {
        let mut ctrl_closed = false;
        let mut resp_closed = false;
        let mut err_closed = false;
        loop {
            if ctrl_closed && resp_closed && err_closed {
                break;
            }
            let next_msg = tokio::select! {
                biased;
                msg = ctrl_rx.recv(), if !ctrl_closed => match msg {
                    Some(m) => Some(m),
                    None => {
                        ctrl_closed = true;
                        None
                    }
                },
                msg = resp_rx.recv(), if !resp_closed => match msg {
                    Some(m) => Some(m),
                    None => {
                        resp_closed = true;
                        None
                    }
                },
                msg = err_rx.recv(), if !err_closed => match msg {
                    Some(m) => Some(m),
                    None => {
                        err_closed = true;
                        None
                    }
                },
            };
            let Some(msg) = next_msg else {
                continue;
            };
            let is_close = matches!(msg, Message::Close(_));
            if sink.send(msg).await.is_err() {
                break;
            }
            if is_close {
                break;
            }
        }
        let _ = sink.close().await;
        let _ = writer_done_tx.send(());
    });

    let mut ping_timer = tokio::time::interval(timing.ping_interval);
    ping_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Consume the immediate tick so the first client Ping fires after `ping_interval`.
    ping_timer.tick().await;
    let mut awaiting_pong_deadline: Option<tokio::time::Instant> = None;

    let dispatch_ctx = DispatchCtx {
        dispatcher: &dispatcher,
        in_flight: &in_flight,
        resp_tx: &resp_tx,
        err_tx: &err_tx,
        #[cfg(any(test, feature = "test-support"))]
        in_flight_hook: in_flight_hook.as_ref(),
    };

    let closed_by_shutdown = loop {
        tokio::select! {
            biased;
            _ = wait_shutdown(shutdown_rx) => {
                in_flight_tasks.abort_all();
                let _ = tokio::time::timeout(
                    Duration::from_millis(50),
                    ctrl_tx.send(Message::Close(None)),
                )
                .await;
                break true;
            }
            _ = &mut writer_done_rx => {
                break false;
            }
            _ = async {
                match awaiting_pong_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                // Half-open TCP or silent peer missed Pong deadline -> disconnect & reconnect.
                break false;
            }
            Some(_) = in_flight_tasks.join_next(), if !in_flight_tasks.is_empty() => {}
            _ = ping_timer.tick() => {
                if awaiting_pong_deadline.is_none() {
                    let sent = tokio::time::timeout(
                        OUTBOUND_CONTROL_SEND_TIMEOUT,
                        ctrl_tx.send(Message::Ping(Vec::new().into())),
                    )
                    .await;
                    if !matches!(sent, Ok(Ok(()))) {
                        break false;
                    }
                    awaiting_pong_deadline =
                        Some(tokio::time::Instant::now() + timing.pong_timeout);
                }
            }
            next = stream.next() => {
                match next {
                    Some(Ok(Message::Text(text))) => {
                        handle_gateway_envelope(text.as_str(), &dispatch_ctx, &mut in_flight_tasks);
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        if let Ok(text) = std::str::from_utf8(&bytes) {
                            handle_gateway_envelope(text, &dispatch_ctx, &mut in_flight_tasks);
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let sent = tokio::time::timeout(
                            OUTBOUND_CONTROL_SEND_TIMEOUT,
                            ctrl_tx.send(Message::Pong(payload)),
                        )
                        .await;
                        if !matches!(sent, Ok(Ok(()))) {
                            break false;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        awaiting_pong_deadline = None;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                        break false;
                    }
                    Some(Ok(_)) => {}
                }
            }
        }
    };

    in_flight_tasks.abort_all();
    drop(err_tx);
    drop(resp_tx);
    drop(ctrl_tx);
    let writer_abort = writer.abort_handle();
    if tokio::time::timeout(WRITER_FLUSH_TIMEOUT, writer)
        .await
        .is_err()
    {
        writer_abort.abort();
    }
    while in_flight_tasks.join_next().await.is_some() {}
    closed_by_shutdown
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GatewayEnvelope {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    request_id: String,
    #[serde(default)]
    grant_id: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    body: Value,
}

struct DispatchCtx<'a> {
    dispatcher: &'a RemoteMcpDispatcher,
    in_flight: &'a Arc<Semaphore>,
    resp_tx: &'a mpsc::Sender<Message>,
    err_tx: &'a mpsc::Sender<Message>,
    #[cfg(any(test, feature = "test-support"))]
    in_flight_hook: Option<&'a Arc<TestInFlightHook>>,
}

fn handle_gateway_envelope(raw: &str, ctx: &DispatchCtx<'_>, in_flight_tasks: &mut JoinSet<()>) {
    let DispatchCtx {
        dispatcher,
        in_flight,
        resp_tx,
        err_tx,
        #[cfg(any(test, feature = "test-support"))]
        in_flight_hook,
    } = *ctx;
    // Reject oversized envelopes before JSON parsing to bound memory.
    if raw.len() > REMOTE_MCP_MAX_REQUEST_BYTES + 16 * 1024 {
        return;
    }
    let Ok(env) = serde_json::from_str::<GatewayEnvelope>(raw) else {
        return;
    };
    if let Some(kind) = env.kind.as_deref()
        && kind != "mcp_request"
    {
        return;
    }
    if env.request_id.trim().is_empty() {
        return;
    }

    let Some(scope) = RemoteMcpScope::parse(&env.scope) else {
        try_send_error_reply(
            err_tx,
            &env.request_id,
            403,
            json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32600, "message": "Invalid Remote MCP scope on gateway envelope." }
            }),
        );
        return;
    };

    let body_bytes = match env.body {
        Value::String(s) => s.into_bytes(),
        other => serde_json::to_vec(&other).unwrap_or_default(),
    };
    if body_bytes.len() > REMOTE_MCP_MAX_REQUEST_BYTES {
        try_send_error_reply(
            err_tx,
            &env.request_id,
            413,
            json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32600, "message": "Request body exceeds the 256 KiB Remote MCP limit." }
            }),
        );
        return;
    }

    let Ok(permit) = in_flight.clone().try_acquire_owned() else {
        try_send_error_reply(
            err_tx,
            &env.request_id,
            429,
            json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32029, "message": "Too many concurrent Remote MCP requests (max 4)." }
            }),
        );
        return;
    };

    let dispatcher = dispatcher.clone();
    let resp_tx = resp_tx.clone();
    let remote = RemoteExternalMcp {
        grant_id: if env.grant_id.trim().is_empty() {
            "unknown".to_owned()
        } else {
            env.grant_id
        },
        scope,
    };
    let request_id = env.request_id;
    #[cfg(any(test, feature = "test-support"))]
    let hook = in_flight_hook.cloned();

    in_flight_tasks.spawn(async move {
        let _permit = permit;
        #[cfg(any(test, feature = "test-support"))]
        let _drop_guard = hook.as_ref().map(|h| {
            let guard = TestInFlightDropGuard(Arc::clone(h));
            h.started.notify_one();
            guard
        });
        #[cfg(any(test, feature = "test-support"))]
        if let Some(ref h) = hook {
            h.gate.notified().await;
        }
        let (status, body) = match tokio::time::timeout(
            REMOTE_MCP_REQUEST_TIMEOUT,
            dispatcher.dispatch_jsonrpc(remote, &body_bytes),
        )
        .await
        {
            Ok(pair) => pair,
            Err(_) => (
                504,
                json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32000, "message": "Remote MCP request timed out after 30s." }
                }),
            ),
        };
        send_envelope_reply_reliable(&resp_tx, &request_id, status, body).await;
    });
}

fn encode_envelope_reply(request_id: &str, status: u16, body: Value) -> Option<Message> {
    let payload = json!({
        "type": "mcp_response",
        "requestId": request_id,
        "status": status,
        "contentType": "application/json; charset=utf-8",
        "body": body,
    });
    let encoded = serde_json::to_string(&payload).ok()?;
    if encoded.len() > REMOTE_MCP_MAX_RESPONSE_BYTES + 1024 {
        let fallback = json!({
            "type": "mcp_response",
            "requestId": request_id,
            "status": 502,
            "contentType": "application/json; charset=utf-8",
            "body": {
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32603, "message": "Response exceeded 8 MiB Remote MCP cap." }
            }
        });
        return serde_json::to_string(&fallback)
            .ok()
            .map(|text| Message::Text(text.into()));
    }
    Some(Message::Text(encoded.into()))
}

fn try_send_error_reply(
    err_tx: &mpsc::Sender<Message>,
    request_id: &str,
    status: u16,
    body: Value,
) {
    if let Some(msg) = encode_envelope_reply(request_id, status, body) {
        let _ = err_tx.try_send(msg);
    }
}

async fn send_envelope_reply_reliable(
    resp_tx: &mpsc::Sender<Message>,
    request_id: &str,
    status: u16,
    body: Value,
) {
    if let Some(msg) = encode_envelope_reply(request_id, status, body) {
        let _ = tokio::time::timeout(OUTBOUND_RESPONSE_SEND_TIMEOUT, resp_tx.send(msg)).await;
    }
}

fn update_state(
    runtime: &Arc<Mutex<RuntimeSlot>>,
    generation: u64,
    state: RemoteMcpTunnelState,
    last_error: Option<String>,
) {
    let mut slot = runtime.lock().unwrap_or_else(|p| p.into_inner());
    if slot.generation == generation {
        slot.state = state;
        slot.last_error = last_error;
    }
}

async fn wait_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    if *shutdown_rx.borrow() {
        return;
    }
    while shutdown_rx.changed().await.is_ok() {
        if *shutdown_rx.borrow() {
            return;
        }
    }
}

async fn wait_or_shutdown(shutdown_rx: &mut watch::Receiver<bool>, delay: Duration) -> bool {
    tokio::select! {
        biased;
        _ = wait_shutdown(shutdown_rx) => true,
        _ = tokio::time::sleep(delay) => false,
    }
}

fn gateway_to_ws_connect_url(
    gateway_url: &str,
    configured_gateway_url: Option<&str>,
) -> Result<String, String> {
    let valid = validate_trusted_remote_mcp_gateway_url(gateway_url, configured_gateway_url)?;
    let ws_base = if let Some(rest) = valid.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = valid.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err("Unsupported Remote MCP gateway URL scheme.".to_owned());
    };
    Ok(format!("{ws_base}/host/connect"))
}
