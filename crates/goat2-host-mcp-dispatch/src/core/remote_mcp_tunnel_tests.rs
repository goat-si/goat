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

use super::remote_mcp_tunnel::ws_loop::{TestInFlightHook, WsTimingConfig, serve_ws_session};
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
    )
    .with_peer_tools(Arc::new(crate::McpDispatch));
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
// discipline-allow: suppression-reason moved unchanged from goat2-host-core core/remote_mcp_tunnel_tests.rs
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

    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some("http://127.0.0.1:9".to_owned()),
            node_id: Some("node_test_01".to_owned()),
            entitlement_token: Some(jwt.to_owned()),
            ..Default::default()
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
    // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/remote_mcp_tunnel_tests.rs
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        host.mcp_state().remote_mcp().tunnel_state(),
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

    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some(format!("http://{auth_addr}")),
            node_id: Some("node_proxy".to_owned()),
            entitlement_token: Some(jwt.to_owned()),
            ..Default::default()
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
    if let Ok(raw) = std::fs::read_to_string(host.mcp_state().remote_mcp().config_path()) {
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
        host.mcp_state().remote_mcp().tunnel_state(),
        RemoteMcpTunnelState::Off
    );
    assert_eq!(mock_state.revoke_all_calls.load(Ordering::SeqCst), 1);

    auth_task.abort();
}

#[tokio::test]
async fn settings_rejects_untrusted_gateway_url_and_allows_official_and_loopback() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some("http://127.0.0.1:9".to_owned()),
            node_id: Some("node_gw_check".to_owned()),
            entitlement_token: Some(
                "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX2d3In0.sig".to_owned(),
            ),
            ..Default::default()
        });

    for bad in [
        "https://evil.example",
        "https://mcp.trygoat.ai.evil.example",
        "https://mcp.trygoat.ai:8443",
        "https://mcp.trygoat.ai/subpath",
        "https://user:pass@mcp.trygoat.ai",
    ] {
        let err = host
            .remote_mcp_update_settings(json!({
                "enabled": false,
                "gatewayUrl": bad
            }))
            .await
            .unwrap_err();
        assert_eq!(err.status, 400, "bad url: {bad}");
        assert_eq!(err.code, "invalid_gateway_url", "bad url: {bad}");
    }

    for good in [
        "https://mcp.trygoat.ai",
        "http://127.0.0.1:9999",
        "http://localhost:9999",
        "http://[::1]:9999",
    ] {
        let ok = host
            .remote_mcp_update_settings(json!({
                "enabled": false,
                "gatewayUrl": good
            }))
            .await
            .unwrap_or_else(|e| panic!("trusted gatewayUrl '{good}' must pass: {e:?}"));
        assert_eq!(ok["gatewayUrl"], good);
    }

    // Tampered config on disk with untrusted third-party gatewayUrl must reset to default.
    let tampered_dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        tampered_dir.path().join("remote_mcp.json"),
        r#"{"enabled":false,"defaultScope":"mcp:read","gatewayUrl":"https://evil.example"}"#,
    )
    .expect("write tampered config");
    let reloaded = RemoteMcpController::new(tampered_dir.path().to_path_buf());
    assert_eq!(reloaded.config().gateway_url, "https://mcp.trygoat.ai");

    // Host-configured custom gateway override permits only that exact origin.
    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some("http://127.0.0.1:9".to_owned()),
            node_id: Some("node_gw_check".to_owned()),
            entitlement_token: Some(
                "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX2d3In0.sig".to_owned(),
            ),
            configured_gateway_url: Some("https://staging-mcp.trygoat.ai".to_owned()),
            ..Default::default()
        });
    let ok = host
        .remote_mcp_update_settings(json!({
            "enabled": false,
            "gatewayUrl": "https://staging-mcp.trygoat.ai/"
        }))
        .await
        .expect("configured custom gateway origin must pass");
    assert_eq!(ok["gatewayUrl"], "https://staging-mcp.trygoat.ai");
    let err = host
        .remote_mcp_update_settings(json!({
            "enabled": false,
            "gatewayUrl": "https://other.example"
        }))
        .await
        .expect_err("non-matching third-party origin must still fail");
    assert_eq!(err.status, 400);
    assert_eq!(err.code, "invalid_gateway_url");
}

#[tokio::test]
async fn concurrent_update_settings_and_revoke_all_stays_consistent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some("http://127.0.0.1:9".to_owned()),
            node_id: None,
            entitlement_token: None,
            ..Default::default()
        });

    for _ in 0..16 {
        let (res_update, res_revoke) = tokio::join!(
            host.remote_mcp_update_settings(json!({
                "enabled": true,
                "gatewayUrl": "http://127.0.0.1:9"
            })),
            host.remote_mcp_revoke_all()
        );
        res_update.expect("update_settings succeeds");
        res_revoke.expect("revoke_all succeeds");

        let mem_cfg = host.mcp_state().remote_mcp().config();
        let raw = std::fs::read_to_string(host.mcp_state().remote_mcp().config_path())
            .expect("read persisted config");
        let disk_cfg: RemoteMcpConfig = serde_json::from_str(&raw).expect("parse config");
        assert_eq!(
            disk_cfg.enabled, mem_cfg.enabled,
            "disk and in-memory enabled state must never diverge"
        );
        if !mem_cfg.enabled {
            assert_eq!(
                host.mcp_state().remote_mcp().tunnel_state(),
                RemoteMcpTunnelState::Off,
                "tunnel must remain Off when final state is disabled"
            );
        }
    }

    host.mcp_state().remote_mcp().stop_tunnel();
}

#[tokio::test]
async fn ws_connect_timeout_transitions_to_error_without_hanging() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    // Accept TCP connections and hold them silent without an HTTP 101 WS upgrade response.
    let hold_srv = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });

    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some("http://127.0.0.1:9".to_owned()),
            node_id: Some("node_timeout".to_owned()),
            entitlement_token: Some(
                "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX3RpbWVvdXQifQ.sig".to_owned(),
            ),
            connect_timeout: Some(Duration::from_millis(120)),
            ..Default::default()
        });

    host.remote_mcp_update_settings(json!({
        "enabled": true,
        "gatewayUrl": format!("http://{addr}")
    }))
    .await
    .expect("enable");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let mut saw_timeout = false;
    while tokio::time::Instant::now() < deadline {
        let st = host.remote_mcp_status().await.expect("status");
        if st["state"] == "error"
            && st["lastError"]
                .as_str()
                .is_some_and(|s| s.contains("timed out"))
        {
            saw_timeout = true;
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/remote_mcp_tunnel_tests.rs
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        saw_timeout,
        "unresponsive WS TCP handshake must hit connect timeout and report error"
    );

    host.mcp_state().remote_mcp().stop_tunnel();
    hold_srv.abort();
}

#[tokio::test]
async fn ws_pong_timeout_disconnects_half_open_and_reconnects() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (saw_ping_tx, saw_ping_rx) = oneshot::channel::<()>();
    let (reconnected_tx, reconnected_rx) = oneshot::channel::<()>();

    let gw = tokio::spawn(async move {
        // Session 1: accept WS handshake, then unwrap raw TCP so tungstenite cannot auto-reply
        // with Pong — simulating a half-open/blackholed peer after observing the client Ping frame.
        let (tcp1, _) = listener.accept().await.expect("accept 1");
        let ws1 = tokio_tungstenite::accept_async(tcp1).await.expect("ws 1");
        let mut raw_tcp1 = ws1.into_inner();
        let mut ping_notified = Some(saw_ping_tx);
        let reader1 = tokio::spawn(async move {
            let mut buf = [0u8; 64];
            loop {
                match tokio::io::AsyncReadExt::read(&mut raw_tcp1, &mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        // RFC 6455 client Ping frame: FIN=1 + opcode 0x9 => first byte 0x89.
                        if buf[..n].contains(&0x89)
                            && let Some(tx) = ping_notified.take()
                        {
                            let _ = tx.send(());
                        }
                    }
                }
            }
        });

        // Session 2: wait for client to drop half-open session 1 and reconnect cleanly.
        let (tcp2, _) = listener.accept().await.expect("accept 2");
        let _ws2 = tokio_tungstenite::accept_async(tcp2).await.expect("ws 2");
        let _ = reconnected_tx.send(());
        reader1.abort();
    });

    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some("http://127.0.0.1:9".to_owned()),
            node_id: Some("node_pong".to_owned()),
            entitlement_token: Some(
                "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX3BvbmcifQ.sig".to_owned(),
            ),
            ping_interval: Some(Duration::from_millis(60)),
            pong_timeout: Some(Duration::from_millis(100)),
            ..Default::default()
        });

    host.remote_mcp_update_settings(json!({
        "enabled": true,
        "gatewayUrl": format!("http://{addr}")
    }))
    .await
    .expect("enable");

    tokio::time::timeout(Duration::from_secs(2), saw_ping_rx)
        .await
        .expect("client must send periodic Ping")
        .expect("ping tx");
    tokio::time::timeout(Duration::from_secs(3), reconnected_rx)
        .await
        .expect("client must disconnect silent peer after Pong timeout and reconnect")
        .expect("reconnect tx");

    host.mcp_state().remote_mcp().stop_tunnel();
    gw.abort();
}

#[tokio::test]
async fn read_json_bounded_aborts_streaming_payload_over_1mib() {
    use tokio::io::AsyncWriteExt as _;

    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let hold = Arc::new(tokio::sync::Notify::new());
    let hold_srv = hold.clone();
    let srv = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.expect("accept");
        let mut req_buf = [0u8; 4096];
        let _ = tokio::io::AsyncReadExt::read(&mut tcp, &mut req_buf).await;
        let header = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n";
        let _ = tcp.write_all(header.as_bytes()).await;
        // Stream 1.1 MiB in 64 KiB chunks, then hold open without sending the final 0-chunk.
        let chunk_payload = vec![b'a'; 64 * 1024];
        let chunk_hdr = format!("{:x}\r\n", chunk_payload.len());
        for _ in 0..18 {
            if tcp.write_all(chunk_hdr.as_bytes()).await.is_err() {
                return;
            }
            if tcp.write_all(&chunk_payload).await.is_err() {
                return;
            }
            if tcp.write_all(b"\r\n").await.is_err() {
                return;
            }
        }
        let _ = tcp.flush().await;
        // Wait indefinitely until test finishes; streaming reader must abort before EOF!
        hold_srv.notified().await;
    });

    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some(format!("http://{addr}")),
            node_id: Some("node_stream".to_owned()),
            entitlement_token: Some(
                "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX3N0cmVhbSJ9.sig".to_owned(),
            ),
            ..Default::default()
        });

    let res = tokio::time::timeout(
        Duration::from_secs(2),
        host.remote_mcp_create_grant(json!({
            "label": "Stream Cap",
            "scope": "mcp:read",
            "ttlDays": 7
        })),
    )
    .await
    .expect("read_json_bounded must abort streaming >1 MiB without waiting for EOF");

    let err = res.expect_err("oversized streaming upstream JSON must fail");
    assert_eq!(err.status, 502);
    assert_eq!(err.code, "invalid_upstream_response");

    hold.notify_waiters();
    srv.abort();
}

#[tokio::test]
async fn rejected_envelope_burst_does_not_drop_valid_responses_or_pong() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    let jwt = "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX2J1cnN0In0.sig";

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (result_tx, result_rx) = oneshot::channel::<(bool, bool)>();

    let gw = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let ws = tokio_tungstenite::accept_async(tcp).await.expect("ws");
        let (mut sink, mut stream) = ws.split();

        // Burst 64 invalid-scope envelopes + a valid initialize + a Ping before reading responses.
        for i in 0..64 {
            let bad = json!({
                "type": "mcp_request",
                "requestId": format!("bad-{i}"),
                "grantId": "grt-bad",
                "scope": "mcp:bogus",
                "body": { "jsonrpc": "2.0", "id": i, "method": "ping" }
            })
            .to_string();
            sink.send(Message::Text(bad.into()))
                .await
                .expect("send bad");
        }
        sink.send(Message::Ping(b"alive".to_vec().into()))
            .await
            .expect("send ping");
        let valid = json!({
            "type": "mcp_request",
            "requestId": "req-valid-after-burst",
            "grantId": "grt-ok",
            "scope": "mcp:read",
            "body": { "jsonrpc": "2.0", "id": 999, "method": "initialize", "params": { "protocolVersion": "2025-03-26" } }
        })
        .to_string();
        sink.send(Message::Text(valid.into()))
            .await
            .expect("send valid");
        sink.flush().await.expect("flush");

        // Wait briefly so the client's reader loop drains all 66 frames before the server starts reading.
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/remote_mcp_tunnel_tests.rs
        tokio::time::sleep(Duration::from_millis(80)).await;

        let mut got_pong = false;
        let mut got_valid_resp = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && !(got_pong && got_valid_resp) {
            let Ok(Some(Ok(msg))) =
                tokio::time::timeout(Duration::from_millis(500), stream.next()).await
            else {
                break;
            };
            match msg {
                Message::Pong(payload) if payload.as_ref() == b"alive" => {
                    got_pong = true;
                }
                Message::Text(text) => {
                    if let Ok(val) = serde_json::from_str::<Value>(text.as_str())
                        && val["requestId"] == "req-valid-after-burst"
                        && val["status"] == 200
                    {
                        got_valid_resp = true;
                    }
                }
                _ => {}
            }
        }
        let _ = result_tx.send((got_pong, got_valid_resp));
    });

    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some("http://127.0.0.1:9".to_owned()),
            node_id: Some("node_burst".to_owned()),
            entitlement_token: Some(jwt.to_owned()),
            ..Default::default()
        });

    host.remote_mcp_update_settings(json!({
        "enabled": true,
        "gatewayUrl": format!("http://{addr}")
    }))
    .await
    .expect("enable");

    let (got_pong, got_valid_resp) = tokio::time::timeout(Duration::from_secs(5), result_rx)
        .await
        .expect("server completed")
        .expect("result");
    assert!(
        got_pong,
        "Message::Pong must not be dropped under rejected-envelope burst"
    );
    assert!(
        got_valid_resp,
        "valid mcp_response must not be dropped under rejected-envelope burst"
    );

    host.mcp_state().remote_mcp().stop_tunnel();
    gw.abort();
}

#[tokio::test]
async fn serve_ws_session_backpressure_burst_preserves_valid_response_and_pong() {
    use goat2_host_mcp::RemoteMcpDispatcher;
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::protocol::Role;

    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    let dispatcher = RemoteMcpDispatcher::new(Arc::new(crate::McpSurface(host)));

    // Tiny 256-byte duplex buffer guarantees outbound writer backpressure under a burst.
    let (client_io, server_io) = tokio::io::duplex(256);
    let client_ws = WebSocketStream::from_raw_socket(client_io, Role::Client, None).await;
    let server_ws = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);

    let session_task = tokio::spawn(async move {
        serve_ws_session(
            client_ws,
            dispatcher,
            &mut shutdown_rx,
            WsTimingConfig {
                connect_timeout: Duration::from_secs(5),
                ping_interval: Duration::from_secs(60),
                pong_timeout: Duration::from_secs(60),
            },
            None,
        )
        .await
    });

    let (mut srv_sink, mut srv_stream) = server_ws.split();
    let writer_srv = tokio::spawn(async move {
        for i in 0..64 {
            let bad = json!({
                "type": "mcp_request",
                "requestId": format!("bp-bad-{i}"),
                "grantId": "grt-bad",
                "scope": "mcp:bogus",
                "body": { "jsonrpc": "2.0", "id": i, "method": "ping" }
            })
            .to_string();
            srv_sink.send(Message::Text(bad.into())).await.expect("bad");
        }
        srv_sink
            .send(Message::Ping(b"bp-alive".to_vec().into()))
            .await
            .expect("ping");
        let valid = json!({
            "type": "mcp_request",
            "requestId": "bp-valid",
            "grantId": "grt-ok",
            "scope": "mcp:read",
            "body": { "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26" } }
        })
        .to_string();
        srv_sink
            .send(Message::Text(valid.into()))
            .await
            .expect("valid");
        srv_sink.flush().await.expect("flush");
        srv_sink
    });

    // Give the client reader a head start to saturate err_tx while the 256-byte pipe is full.
    // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/remote_mcp_tunnel_tests.rs
    tokio::time::sleep(Duration::from_millis(40)).await;

    let mut got_pong = false;
    let mut got_valid = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline && !(got_pong && got_valid) {
        let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_millis(500), srv_stream.next()).await
        else {
            break;
        };
        match msg {
            Message::Pong(p) if p.as_ref() == b"bp-alive" => got_pong = true,
            Message::Text(t) => {
                if let Ok(v) = serde_json::from_str::<Value>(t.as_str())
                    && v["requestId"] == "bp-valid"
                    && v["status"] == 200
                {
                    got_valid = true;
                }
            }
            _ => {}
        }
    }
    assert!(got_pong, "Pong must survive backpressured error burst");
    assert!(
        got_valid,
        "valid mcp_response must survive backpressured error burst"
    );

    let _ = shutdown_tx.send(true);
    let _ = writer_srv.await;
    let closed_by_shutdown = tokio::time::timeout(Duration::from_secs(2), session_task)
        .await
        .expect("session exits")
        .expect("join");
    assert!(closed_by_shutdown);
}

#[tokio::test]
async fn stop_tunnel_cancels_inflight_task_and_sends_close_frame_gracefully() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    let jwt = "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX2Nsb3NlIn0.sig";

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (close_frame_tx, close_frame_rx) = oneshot::channel::<bool>();

    let hook = Arc::new(TestInFlightHook {
        started: tokio::sync::Notify::new(),
        gate: tokio::sync::Notify::new(),
        dropped: AtomicUsize::new(0),
    });

    let gw = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let ws = tokio_tungstenite::accept_async(tcp).await.expect("ws");
        let (mut sink, mut stream) = ws.split();
        let req = json!({
            "type": "mcp_request",
            "requestId": "req-hung-inflight",
            "grantId": "grt-1",
            "scope": "mcp:read",
            "body": { "jsonrpc": "2.0", "id": 1, "method": "ping" }
        })
        .to_string();
        sink.send(Message::Text(req.into()))
            .await
            .expect("send inflight");
        let mut saw_close_frame = false;
        while let Some(item) = stream.next().await {
            match item {
                Ok(Message::Close(_)) => {
                    saw_close_frame = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let _ = close_frame_tx.send(saw_close_frame);
    });

    host.mcp_state()
        .remote_mcp()
        .set_test_overrides(RemoteMcpTestOverrides {
            auth_url: Some("http://127.0.0.1:9".to_owned()),
            node_id: Some("node_close".to_owned()),
            entitlement_token: Some(jwt.to_owned()),
            in_flight_hook: Some(hook.clone()),
            ..Default::default()
        });

    host.remote_mcp_update_settings(json!({
        "enabled": true,
        "gatewayUrl": format!("http://{addr}")
    }))
    .await
    .expect("enable");

    // Wait until the spawned per-request task is actively in-flight holding its permit.
    tokio::time::timeout(Duration::from_secs(3), hook.started.notified())
        .await
        .expect("in-flight task started");
    assert_eq!(hook.dropped.load(Ordering::SeqCst), 0);

    host.mcp_state().remote_mcp().stop_tunnel();

    let saw_close = tokio::time::timeout(Duration::from_secs(2), close_frame_rx)
        .await
        .expect("closed promptly")
        .expect("rx");
    assert!(
        saw_close,
        "stop_tunnel() must allow graceful Message::Close(None) frame before aborting"
    );

    // Wait briefly for JoinSet::abort_all() to drop the cancelled task.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while tokio::time::Instant::now() < deadline && hook.dropped.load(Ordering::SeqCst) == 0 {
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/remote_mcp_tunnel_tests.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        hook.dropped.load(Ordering::SeqCst),
        1,
        "stop_tunnel() must immediately cancel in-flight JoinSet tasks"
    );
    gw.abort();
}

#[tokio::test]
async fn disk_reads_refuse_symlinks_and_oversized_files() {
    // 1. Oversized remote_mcp.json (> 16 KiB) must be refused.
    let big_dir = tempfile::tempdir().expect("tempdir");
    let big_json = format!(
        r#"{{"enabled":true,"defaultScope":"mcp:read","gatewayUrl":"https://mcp.trygoat.ai"}}{}"#,
        " ".repeat(20 * 1024)
    );
    std::fs::write(big_dir.path().join("remote_mcp.json"), big_json).expect("write big cfg");
    let ctrl_big = RemoteMcpController::new(big_dir.path().to_path_buf());
    assert!(
        !ctrl_big.config().enabled,
        "oversized remote_mcp.json must be refused"
    );

    // 1b. Oversized pen/entitlement.token (> 16 KiB) must be refused.
    std::fs::create_dir_all(big_dir.path().join("pen")).expect("mkdir pen");
    std::fs::write(
        big_dir.path().join("pen").join("entitlement.token"),
        "a".repeat(20 * 1024),
    )
    .expect("write big token");
    let big_host = test_host_with_dir(big_dir.path());
    let big_tok_err = big_host
        .remote_mcp_create_grant(json!({
            "label": "Big Tok",
            "scope": "mcp:read",
            "ttlDays": 7
        }))
        .await
        .expect_err("oversized entitlement.token must be refused");
    assert_eq!(big_tok_err.status, 401);
    assert_eq!(big_tok_err.code, "not_signed_in");

    // 2. Symlink remote_mcp.json and symlink pen/entitlement.token must be refused on Unix.
    #[cfg(unix)]
    {
        let target_dir = tempfile::tempdir().expect("tempdir");
        let real_cfg = target_dir.path().join("real_cfg.json");
        std::fs::write(
            &real_cfg,
            r#"{"enabled":true,"defaultScope":"mcp:full","gatewayUrl":"https://mcp.trygoat.ai"}"#,
        )
        .expect("write real cfg");
        let real_tok = target_dir.path().join("real_tok");
        std::fs::write(
            &real_tok,
            "eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJub2RlX3N5bSJ9.sig",
        )
        .expect("write real tok");

        let sym_dir = tempfile::tempdir().expect("tempdir");
        std::os::unix::fs::symlink(&real_cfg, sym_dir.path().join("remote_mcp.json"))
            .expect("symlink cfg");
        std::fs::create_dir_all(sym_dir.path().join("pen")).expect("mkdir pen");
        std::os::unix::fs::symlink(
            &real_tok,
            sym_dir.path().join("pen").join("entitlement.token"),
        )
        .expect("symlink tok");

        let host = test_host_with_dir(sym_dir.path());
        assert!(
            !host.mcp_state().remote_mcp().config().enabled,
            "symlink remote_mcp.json must be refused"
        );
        let err = host
            .remote_mcp_create_grant(json!({
                "label": "Sym Test",
                "scope": "mcp:read",
                "ttlDays": 7
            }))
            .await
            .expect_err("symlink entitlement.token must be refused");
        assert_eq!(err.status, 401);
        assert_eq!(err.code, "not_signed_in");
    }
}

/// A gateway that takes the connection and hangs up at once: the waits must grow all the same. They
/// started over at 250 ms on every accept.
#[tokio::test]
async fn a_gateway_that_accepts_and_hangs_up_is_reconnected_to_less_and_less_often() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = test_host_with_dir(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
    let addr = listener.local_addr().expect("addr");
    let gateway = tokio::spawn(async move {
        let mut taken = Vec::new();
        while taken.len() < 5 {
            let (tcp, _) = listener.accept().await.expect("accept");
            let mut ws = tokio_tungstenite::accept_async(tcp).await.expect("upgrade");
            taken.push(std::time::Instant::now());
            let _ = ws.close(None).await;
        }
        taken
    });
    let remote_mcp = host.mcp_state().remote_mcp();
    remote_mcp.set_test_overrides(RemoteMcpTestOverrides {
        auth_url: Some("http://127.0.0.1:9".to_owned()),
        node_id: Some("node_flap".to_owned()),
        entitlement_token: Some("eyJhbGciOiJFZERTQSJ9.eyJub2RlSWQiOiJuIn0.sig".to_owned()),
        ..Default::default()
    });
    host.remote_mcp_update_settings(json!({
        "enabled": true,
        "defaultScope": "mcp:read",
        "gatewayUrl": format!("http://{addr}")
    }))
    .await
    .expect("enable remote mcp");
    let taken = tokio::time::timeout(Duration::from_secs(60), gateway)
        .await
        .expect("it keeps reconnecting")
        .expect("gateway");
    // Steps of 250, 500, 1000 and 2000 ms, each waited at least by half.
    let gaps: Vec<Duration> = taken.windows(2).map(|w| w[1] - w[0]).collect();
    for (gap, least) in gaps.iter().zip([125, 250, 500, 1000]) {
        assert!(*gap >= Duration::from_millis(least), "{gaps:?}");
    }
    host.remote_mcp_update_settings(json!({ "enabled": false }))
        .await
        .expect("disable remote mcp");
}
