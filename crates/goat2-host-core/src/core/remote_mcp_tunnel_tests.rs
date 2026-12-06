use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_host_kit::auth::{REMOTE_MCP_ENCRYPTION_NOTICE, RemoteMcpScope};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, oneshot};
use tokio_tungstenite::tungstenite::Message;

use super::remote_mcp_tunnel::{
    RemoteMcpConfig, RemoteMcpController, RemoteMcpTestOverrides, RemoteMcpTunnelState,
    write_config_atomic_0600,
};
use crate::api::WsHost as _;
use crate::core::{Host, HostOptions};

fn test_host_with_dir(dir: &std::path::Path) -> Host {
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "test-ui-token".to_owned(),
        dir.to_string_lossy().into_owned(),
    );
    let (store, _) = crate::store::LaneAStore::open(dir).expect("open store");
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(Default::default()));
    Host::open(
        opts,
        Arc::new(store),
        fake,
        crate::stall::StallRecorder::open(dir).expect("stall recorder"),
    )
    .expect("open host")
}

#[test]
fn config_persists_with_0600_and_never_stores_tokens() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ctrl = RemoteMcpController::new(dir.path().to_path_buf());
    let default_cfg = ctrl.config();
    assert!(!default_cfg.enabled);
    assert_eq!(default_cfg.default_scope, RemoteMcpScope::Read);
    assert_eq!(default_cfg.gateway_url, "https://mcp.trygoat.ai");

    let next = RemoteMcpConfig {
        enabled: true,
        default_scope: RemoteMcpScope::Act,
        gateway_url: "https://mcp.trygoat.ai".to_owned(),
    };
    write_config_atomic_0600(dir.path(), &next).expect("write config");
    let path = ctrl.config_path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "remote_mcp.json must be mode 0600");
    }

    let raw = std::fs::read_to_string(&path).expect("read");
    assert!(!raw.contains("g2mcp_"));
    assert!(!raw.contains("eyJ"));

    let reloaded = RemoteMcpController::new(dir.path().to_path_buf());
    assert_eq!(reloaded.config(), next);
}

#[tokio::test]
// tungstenite::accept_hdr_async requires returning Result<Response, ErrorResponse> (136 B)
#[allow(clippy::result_large_err)]
async fn outbound_ws_tunnel_dispatches_rpc_enforces_gates_and_tears_down_immediately() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    let jwt = "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX3Rlc3RfMDEifQ.sig";

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
    let addr = listener.local_addr().expect("addr");

    let (connected_tx, connected_rx) = oneshot::channel::<String>();
    let (closed_tx, closed_rx) = oneshot::channel::<()>();
    let (req_tx, mut req_rx) = tokio::sync::mpsc::channel::<String>(16);
    let (resp_tx, mut resp_rx) = tokio::sync::mpsc::channel::<Value>(16);

    let gw_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let captured_auth = Arc::new(Mutex::new(String::new()));
        let captured_auth_cb = captured_auth.clone();
        let ws = tokio_tungstenite::accept_hdr_async(
            tcp,
            move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                  resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                assert_eq!(req.uri().path(), "/host/connect");
                let auth = req
                    .headers()
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                if let Ok(mut guard) = captured_auth_cb.try_lock() {
                    *guard = auth;
                }
                Ok(resp)
            },
        )
        .await
        .expect("accept ws");
        let auth_val = captured_auth.lock().await.clone();
        let _ = connected_tx.send(auth_val);

        let (mut sink, mut stream) = ws.split();
        loop {
            tokio::select! {
                Some(outbound) = req_rx.recv() => {
                    if sink.send(Message::Text(outbound.into())).await.is_err() {
                        break;
                    }
                }
                incoming = stream.next() => {
                    match incoming {
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(val) = serde_json::from_str::<Value>(text.as_str()) {
                                let _ = resp_tx.send(val).await;
                            }
                        }
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                            let _ = closed_tx.send(());
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }
    });

    host.inner
        .remote_mcp
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some("http://127.0.0.1:9".to_owned()),
            node_id: Some("node_test_01".to_owned()),
            entitlement_token: Some(jwt.to_owned()),
        });

    let updated = host
        .remote_mcp_update_settings(json!({
            "enabled": true,
            "defaultScope": "mcp:read",
            "gatewayUrl": format!("http://{addr}")
        }))
        .await
        .expect("enable remote mcp");
    assert_eq!(updated["enabled"], true);
    assert_eq!(updated["encryptionNotice"], REMOTE_MCP_ENCRYPTION_NOTICE);
    assert_eq!(
        updated["mcpEndpoint"],
        format!("http://{addr}/m/node_test_01/mcp")
    );

    let auth_header = tokio::time::timeout(Duration::from_secs(5), connected_rx)
        .await
        .expect("ws connected")
        .expect("auth header");
    assert_eq!(auth_header, format!("Bearer {jwt}"));

    // Wait briefly for state to register Connected.
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        host.inner.remote_mcp.tunnel_state(),
        RemoteMcpTunnelState::Connected
    );

    // 1. Valid initialize (using exact M5-A mcp-gateway mcp_request / mcp_response wire envelope)
    req_tx
        .send(
            json!({
                "type": "mcp_request",
                "requestId": "req-init",
                "grantId": "grt-1",
                "scope": "mcp:read",
                "body": { "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26" } }
            })
            .to_string(),
        )
        .await
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(5), resp_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r["type"], "mcp_response");
    assert_eq!(r["requestId"], "req-init");
    assert_eq!(r["status"], 200);
    assert_eq!(r["body"]["result"]["serverInfo"]["name"], "goat2-host");

    // 2. Valid ping + tools/list
    req_tx
        .send(
            json!({
                "requestId": "req-list",
                "grantId": "grt-1",
                "scope": "mcp:read",
                "body": { "jsonrpc": "2.0", "id": 2, "method": "tools/list" }
            })
            .to_string(),
        )
        .await
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(5), resp_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r["status"], 200);
    assert!(
        r["body"]["result"]["tools"]
            .as_array()
            .is_some_and(|t| !t.is_empty())
    );

    // 3. Disallowed method -> 403 / -32601
    req_tx
        .send(
            json!({
                "requestId": "req-bad-method",
                "grantId": "grt-1",
                "scope": "mcp:full",
                "body": { "jsonrpc": "2.0", "id": 3, "method": "resources/read" }
            })
            .to_string(),
        )
        .await
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(5), resp_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r["status"], 403);
    assert_eq!(r["body"]["error"]["code"], -32601);

    // 4. Local-only control-plane tool under mcp:full MUST still return local_only_control_plane
    req_tx
        .send(
            json!({
                "requestId": "req-control-plane",
                "grantId": "grt-full",
                "scope": "mcp:full",
                "body": {
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "goat_call",
                        "arguments": {
                            "path": "environment.settings_update",
                            "args": {}
                        }
                    }
                }
            })
            .to_string(),
        )
        .await
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(5), resp_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r["status"], 200);
    let content_text = r["body"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        content_text.contains("local_only_control_plane"),
        "expected local_only_control_plane in tool error, got: {r}"
    );

    // 5. Write tool under mcp:read -> capability_denied; under mcp:read mcp:act -> approval_required
    req_tx
        .send(
            json!({
                "requestId": "req-read-write",
                "grantId": "grt-read",
                "scope": "mcp:read",
                "body": {
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "goat_call",
                        "arguments": {
                            "path": "thread.send",
                            "args": { "threadId": "t1", "text": "hi", "clientRequestId": "k1" }
                        }
                    }
                }
            })
            .to_string(),
        )
        .await
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(5), resp_rx.recv())
        .await
        .unwrap()
        .unwrap();
    let txt = r["body"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(txt.contains("capability_denied"), "got: {r}");

    req_tx
        .send(
            json!({
                "requestId": "req-act-write",
                "grantId": "grt-act",
                "scope": "mcp:read mcp:act",
                "body": {
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "tools/call",
                    "params": {
                        "name": "goat_call",
                        "arguments": {
                            "path": "thread.send",
                            "args": { "threadId": "t1", "text": "hi", "clientRequestId": "k2" }
                        }
                    }
                }
            })
            .to_string(),
        )
        .await
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(5), resp_rx.recv())
        .await
        .unwrap()
        .unwrap();
    let txt = r["body"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(txt.contains("approval_required"), "got: {r}");

    // 5b. Valid read call (thread.list) under mcp:read succeeds cleanly
    req_tx
        .send(
            json!({
                "type": "mcp_request",
                "requestId": "req-read-ok",
                "grantId": "grt-read",
                "scope": "mcp:read",
                "body": {
                    "jsonrpc": "2.0",
                    "id": 7,
                    "method": "tools/call",
                    "params": {
                        "name": "goat_call",
                        "arguments": {
                            "path": "thread.list",
                            "args": {}
                        }
                    }
                }
            })
            .to_string(),
        )
        .await
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(5), resp_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r["type"], "mcp_response");
    assert_eq!(r["status"], 200);
    assert_eq!(r["body"]["result"]["isError"], false, "got: {r}");

    // 5c. Oversized > 256 KiB JSON-RPC body -> 413
    req_tx
        .send(
            json!({
                "type": "mcp_request",
                "requestId": "req-too-large",
                "grantId": "grt-read",
                "scope": "mcp:read",
                "body": "x".repeat(260 * 1024)
            })
            .to_string(),
        )
        .await
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(5), resp_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r["type"], "mcp_response");
    assert_eq!(r["requestId"], "req-too-large");
    assert_eq!(r["status"], 413);

    // 6. Disabling immediately tears down the active WS tunnel
    let disabled = host
        .remote_mcp_update_settings(json!({ "enabled": false }))
        .await
        .expect("disable remote mcp");
    assert_eq!(disabled["enabled"], false);
    assert_eq!(disabled["state"], "off");
    tokio::time::timeout(Duration::from_secs(3), closed_rx)
        .await
        .expect("tunnel closed immediately on disable")
        .ok();

    gw_task.abort();
}

#[derive(Clone, Default)]
struct MockAuthState {
    expected_jwt: String,
    create_calls: Arc<AtomicUsize>,
    revoke_calls: Arc<AtomicUsize>,
    revoke_all_calls: Arc<AtomicUsize>,
}

#[tokio::test]
async fn grant_crud_proxy_enforces_confirm_autonomous_and_revoke_all_tears_down_tunnel() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    let jwt = "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX3Byb3h5In0.secret_sig";

    let mock_state = MockAuthState {
        expected_jwt: jwt.to_owned(),
        ..Default::default()
    };

    let app =
        Router::new()
            .route(
                "/v1/mcp/grants",
                get(
                    |State(st): State<MockAuthState>, headers: HeaderMap| async move {
                        assert_eq!(
                            headers.get("authorization").and_then(|v| v.to_str().ok()),
                            Some(format!("Bearer {}", st.expected_jwt).as_str())
                        );
                        Json(json!({
                            "grants": [{
                                "grantId": "grt_1",
                                "nodeId": "node_proxy",
                                "label": "Claude Desktop",
                                "scope": "mcp:read",
                                "tokenPrefix": "g2mcp_grt_1",
                                "createdAtMs": 1700000000000u64,
                                "expiresAtMs": 1702592000000u64,
                                "lastSeenAtMs": null,
                                "callCount": 3
                            }]
                        }))
                    },
                )
                .post(
                    |State(st): State<MockAuthState>,
                     headers: HeaderMap,
                     Json(body): Json<Value>| async move {
                        assert_eq!(
                            headers.get("authorization").and_then(|v| v.to_str().ok()),
                            Some(format!("Bearer {}", st.expected_jwt).as_str())
                        );
                        st.create_calls.fetch_add(1, Ordering::SeqCst);
                        (
                            StatusCode::CREATED,
                            Json(json!({
                                "grant": {
                                    "grantId": "grt_new",
                                    "nodeId": body["nodeId"],
                                    "label": body["label"],
                                    "scope": body["scope"],
                                    "tokenPrefix": "g2mcp_grt_new",
                                    "createdAtMs": 1700000000000u64,
                                    "expiresAtMs": 1702592000000u64,
                                    "lastSeenAtMs": null,
                                    "callCount": 0
                                },
                                "token": "g2mcp_grt_new.super_secret_one_time_token_123456"
                            })),
                        )
                    },
                ),
            )
            .route(
                "/v1/mcp/grants/{grant_id}/revoke",
                post(|State(st): State<MockAuthState>| async move {
                    st.revoke_calls.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "revoked": 1 }))
                }),
            )
            .route(
                "/v1/mcp/grants/revoke-all",
                post(|State(st): State<MockAuthState>| async move {
                    st.revoke_all_calls.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "revoked": 2 }))
                }),
            )
            .with_state(mock_state.clone());

    let auth_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind auth");
    let auth_addr = auth_listener.local_addr().expect("auth addr");
    let auth_task = tokio::spawn(async move {
        let _ = axum::serve(auth_listener, app).await;
    });

    host.inner
        .remote_mcp
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some(format!("http://{auth_addr}")),
            node_id: Some("node_proxy".to_owned()),
            entitlement_token: Some(jwt.to_owned()),
        });

    // 1. mcp:full without confirmAutonomous: true MUST fail locally with 400
    let err = host
        .remote_mcp_create_grant(json!({
            "label": "Auto Agent",
            "scope": "mcp:full",
            "ttlDays": 30
        }))
        .await
        .expect_err("mcp:full requires confirmAutonomous");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "autonomous_confirmation_required");
    assert_eq!(mock_state.create_calls.load(Ordering::SeqCst), 0);

    // 2. mcp:full WITH confirmAutonomous: true succeeds and returns one-time token without disk persistence
    let created = host
        .remote_mcp_create_grant(json!({
            "label": "Auto Agent",
            "scope": "mcp:full",
            "ttlDays": 30,
            "confirmAutonomous": true
        }))
        .await
        .expect("create mcp:full grant");
    assert_eq!(created["grant"]["grantId"], "grt_new");
    assert_eq!(
        created["token"],
        "g2mcp_grt_new.super_secret_one_time_token_123456"
    );
    assert_eq!(mock_state.create_calls.load(Ordering::SeqCst), 1);

    // Ensure token was NOT written to remote_mcp.json
    if let Ok(raw) = std::fs::read_to_string(host.inner.remote_mcp.config_path()) {
        assert!(!raw.contains("g2mcp_"));
        assert!(!raw.contains(jwt));
    }

    // 3. status returns grants + encryptionNotice and never leaks raw JWT
    let st = host.remote_mcp_status().await.expect("status");
    let st_raw = st.to_string();
    assert!(!st_raw.contains(jwt));
    assert_eq!(st["encryptionNotice"], REMOTE_MCP_ENCRYPTION_NOTICE);
    assert_eq!(st["grants"][0]["grantId"], "grt_1");

    // 4. revoke single grant
    let rev = host.remote_mcp_revoke_grant("grt_1").await.expect("revoke");
    assert_eq!(rev["revoked"], 1);
    assert_eq!(mock_state.revoke_calls.load(Ordering::SeqCst), 1);

    // 5. revoke-all disables Remote MCP + tears down tunnel + calls upstream revoke-all
    let rev_all = host.remote_mcp_revoke_all().await.expect("revoke-all");
    assert_eq!(rev_all["revoked"], 2);
    assert_eq!(rev_all["enabled"], false);
    assert_eq!(rev_all["state"], "off");
    assert_eq!(
        host.inner.remote_mcp.tunnel_state(),
        RemoteMcpTunnelState::Off
    );
    assert_eq!(mock_state.revoke_all_calls.load(Ordering::SeqCst), 1);

    auth_task.abort();
}
