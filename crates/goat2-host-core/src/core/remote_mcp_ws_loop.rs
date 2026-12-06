//! Outbound WebSocket bridge loop (`wss://<gateway>/host/connect`) for Remote MCP Connect.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use goat2_host_kit::auth::{RemoteExternalMcp, RemoteMcpScope, validate_remote_mcp_base_url};
use goat2_host_mcp::{
    REMOTE_MCP_MAX_REQUEST_BYTES, REMOTE_MCP_MAX_RESPONSE_BYTES, RemoteMcpDispatcher,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use super::{
    REMOTE_MCP_MAX_IN_FLIGHT, REMOTE_MCP_REQUEST_TIMEOUT, RemoteMcpTestOverrides,
    RemoteMcpTunnelState, RuntimeSlot, read_entitlement_token_from, resolve_node_id_from,
    sanitize_upstream_message,
};

pub(super) async fn run_tunnel_loop(
    runtime: Arc<Mutex<RuntimeSlot>>,
    overrides: Arc<Mutex<RemoteMcpTestOverrides>>,
    data_dir: PathBuf,
    gateway_url: String,
    dispatcher: RemoteMcpDispatcher,
    generation: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut backoff = Duration::from_millis(250);
    let max_backoff = Duration::from_secs(10);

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

        let ws_url = match gateway_to_ws_connect_url(&gateway_url) {
            Ok(url) => url,
            Err(err) => {
                update_state(&runtime, generation, RemoteMcpTunnelState::Error, Some(err));
                return;
            }
        };

        let node_id = resolve_node_id_from(&data_dir, &overrides).await;
        let mut request = match ws_url.into_client_request() {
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

        let connect_result = tokio::select! {
            biased;
            _ = wait_shutdown(&mut shutdown_rx) => return,
            res = tokio_tungstenite::connect_async(request) => res,
        };

        match connect_result {
            Ok((ws_stream, _)) => {
                backoff = Duration::from_millis(250);
                update_state(&runtime, generation, RemoteMcpTunnelState::Connected, None);
                let closed_by_shutdown =
                    serve_ws_session(ws_stream, dispatcher.clone(), &mut shutdown_rx).await;
                if closed_by_shutdown {
                    return;
                }
                update_state(
                    &runtime,
                    generation,
                    RemoteMcpTunnelState::Connecting,
                    Some("Gateway connection closed; reconnecting.".to_owned()),
                );
            }
            Err(err) => {
                let safe_msg =
                    sanitize_upstream_message(&format!("Gateway connect failed: {err}"), &token);
                update_state(
                    &runtime,
                    generation,
                    RemoteMcpTunnelState::Error,
                    Some(safe_msg),
                );
            }
        }

        if wait_or_shutdown(&mut shutdown_rx, backoff).await {
            return;
        }
        backoff = (backoff * 2).min(max_backoff);
    }
}

async fn serve_ws_session<S>(
    ws_stream: tokio_tungstenite::WebSocketStream<S>,
    dispatcher: RemoteMcpDispatcher,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> bool
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, mut stream) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::channel::<Message>(32);
    let in_flight = Arc::new(Semaphore::new(REMOTE_MCP_MAX_IN_FLIGHT));

    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if sink.send(msg).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    let closed_by_shutdown = loop {
        tokio::select! {
            biased;
            _ = wait_shutdown(shutdown_rx) => {
                let _ = out_tx.try_send(Message::Close(None));
                break true;
            }
            next = stream.next() => {
                match next {
                    Some(Ok(Message::Text(text))) => {
                        handle_gateway_envelope(text.as_str(), &dispatcher, &in_flight, &out_tx);
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        if let Ok(text) = std::str::from_utf8(&bytes) {
                            handle_gateway_envelope(text, &dispatcher, &in_flight, &out_tx);
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = out_tx.try_send(Message::Pong(payload));
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                        break false;
                    }
                    Some(Ok(_)) => {}
                }
            }
        }
    };

    drop(out_tx);
    let _ = tokio::time::timeout(Duration::from_millis(200), writer).await;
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

fn handle_gateway_envelope(
    raw: &str,
    dispatcher: &RemoteMcpDispatcher,
    in_flight: &Arc<Semaphore>,
    out_tx: &mpsc::Sender<Message>,
) {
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
        send_envelope_reply(
            out_tx,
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
        send_envelope_reply(
            out_tx,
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
        send_envelope_reply(
            out_tx,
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
    let out_tx = out_tx.clone();
    let remote = RemoteExternalMcp {
        grant_id: if env.grant_id.trim().is_empty() {
            "unknown".to_owned()
        } else {
            env.grant_id
        },
        scope,
    };
    let request_id = env.request_id;

    tokio::spawn(async move {
        let _permit = permit;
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
        send_envelope_reply(&out_tx, &request_id, status, body);
    });
}

fn send_envelope_reply(out_tx: &mpsc::Sender<Message>, request_id: &str, status: u16, body: Value) {
    let payload = json!({
        "type": "mcp_response",
        "requestId": request_id,
        "status": status,
        "contentType": "application/json; charset=utf-8",
        "body": body,
    });
    let Ok(encoded) = serde_json::to_string(&payload) else {
        return;
    };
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
        if let Ok(text) = serde_json::to_string(&fallback) {
            let _ = out_tx.try_send(Message::Text(text.into()));
        }
        return;
    }
    let _ = out_tx.try_send(Message::Text(encoded.into()));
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

fn gateway_to_ws_connect_url(gateway_url: &str) -> Result<String, String> {
    let valid = validate_remote_mcp_base_url(gateway_url)?;
    let ws_base = if let Some(rest) = valid.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = valid.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err("Unsupported Remote MCP gateway URL scheme.".to_owned());
    };
    Ok(format!("{ws_base}/host/connect"))
}
