//! End-to-end integration tests for `aside-acp` over a mock Remote Control.

mod support;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::ws::{Message as AxumWsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use goat2_aside_acp::config::AsideAcpConfig;
use serde_json::{Value, json};
use support::TestClient;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, Notify};

#[derive(Default)]
struct MockRemoteState {
    project_path: String,
    created_payloads: Mutex<Vec<Value>>,
    updated_payloads: Mutex<Vec<Value>>,
    resolved_suspensions: Mutex<Vec<Value>>,
    suspension_resolved_notify: Notify,
    payment_required: bool,
}

async fn mock_hosts(
    State(st): State<Arc<MockRemoteState>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer test-rc-token") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "code": "UNAUTHORIZED", "error": "Invalid token" })),
        );
    }
    if st.payment_required {
        return (
            StatusCode::PAYMENT_REQUIRED,
            Json(
                json!({ "code": "PAYMENT_REQUIRED", "error": "Remote Control requires the Pro plan." }),
            ),
        );
    }
    (
        StatusCode::OK,
        Json(json!({
            "hosts": [{
                "id": "host-mac-1",
                "deviceName": "Test-Mac",
                "online": true,
                "remoteControlEnabled": true
            }]
        })),
    )
}

async fn mock_subscription() -> impl IntoResponse {
    Json(json!({
        "subscription": { "plan": { "slug": "pro", "name": "Pro" }, "status": "active" },
        "credit": { "remaining_percent": 84, "refresh_at": "2027-01-01T00:00:00Z" }
    }))
}

async fn mock_trpc(
    State(st): State<Arc<MockRemoteState>>,
    AxumPath((_host_id, proc_name)): AxumPath<(String, String)>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    match proc_name.as_str() {
        "models.listAvailable" => Json(json!({
            "result": [
                {
                    "id": "gpt-6.1-terra",
                    "name": "gpt-6.1-terra (native)",
                    "provider": "opencodex",
                    "reasoning": true,
                    "contextWindow": 400000,
                    "availableThinkingLevels": ["low", "medium", "high", "xhigh"],
                    "supportsFastMode": true,
                    "supportsUltrafastMode": true
                },
                {
                    "id": "normal",
                    "name": "Normal",
                    "provider": "aside",
                    "reasoning": true,
                    "contextWindow": 200000,
                    "availableThinkingLevels": ["low", "medium", "high", "max"],
                    "supportsFastMode": true
                }
            ]
        })),
        "projects.list" => Json(json!({
            "result": [{
                "id": "proj_goat_1",
                "name": "goat",
                "workspacePath": st.project_path
            }]
        })),
        "sessions.create" => {
            st.created_payloads.lock().await.push(body);
            Json(json!({ "result": { "id": "ses_rc_101", "status": "idle" } }))
        }
        "sessions.update" => {
            st.updated_payloads.lock().await.push(body);
            Json(json!({ "result": { "id": "ses_rc_101", "status": "idle" } }))
        }
        "sessions.get" => Json(json!({
            "result": {
                "id": "ses_rc_101",
                "status": "suspended",
                "suspension": {
                    "kind": "approval",
                    "toolCallId": "tc_perm_1",
                    "suspensionId": "susp_1",
                    "title": "Run shell command in workspace"
                }
            }
        })),
        "sessions.resolveSuspension" => {
            st.resolved_suspensions.lock().await.push(body);
            st.suspension_resolved_notify.notify_waiters();
            Json(json!({ "result": { "ok": true } }))
        }
        "sessions.interrupt" | "sessions.archive" => {
            Json(json!({ "result": { "id": "ses_rc_101" } }))
        }
        _ => Json(json!({ "result": {} })),
    }
}

async fn mock_bayside_ws(
    State(st): State<Arc<MockRemoteState>>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_mock_ws(socket, st))
}

async fn handle_mock_ws(mut socket: WebSocket, st: Arc<MockRemoteState>) {
    while let Some(Ok(AxumWsMessage::Text(raw))) = socket.recv().await {
        let Ok(frame) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if frame.get("op").and_then(Value::as_str) == Some("submit") {
            let req_id = frame["requestId"].as_str().unwrap_or_default().to_owned();
            let _ = socket
                .send(AxumWsMessage::Text(
                    json!({ "t": "ack", "requestId": req_id })
                        .to_string()
                        .into(),
                ))
                .await;
            let _ = socket
                .send(AxumWsMessage::Text(
                    json!({
                        "t": "draft",
                        "key": "m1",
                        "channel": "block:0:thinking",
                        "op": "append",
                        "chunk": "Inspecting project"
                    })
                    .to_string()
                    .into(),
                ))
                .await;
            let _ = socket
                .send(AxumWsMessage::Text(
                    json!({
                        "t": "draft",
                        "key": "m1",
                        "channel": "block:1:toolCall",
                        "op": "replace",
                        "value": { "id": "tc_perm_1", "name": "bash" }
                    })
                    .to_string()
                    .into(),
                ))
                .await;
            // Trigger an interactive approval suspension and await resolveSuspension before finishing.
            let _ = socket
                .send(AxumWsMessage::Text(
                    json!({ "t": "event", "event": { "kind": "park" } })
                        .to_string()
                        .into(),
                ))
                .await;
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                st.suspension_resolved_notify.notified(),
            )
            .await;
            let _ = socket
                .send(AxumWsMessage::Text(
                    json!({
                        "t": "event",
                        "event": {
                            "kind": "message",
                            "message": {
                                "role": "toolResult",
                                "toolCallId": "tc_perm_1",
                                "content": [{ "text": "ok" }],
                                "isError": false
                            }
                        }
                    })
                    .to_string()
                    .into(),
                ))
                .await;
            let _ = socket
                .send(AxumWsMessage::Text(
                    json!({
                        "t": "draft",
                        "key": "m1",
                        "channel": "block:2:text",
                        "op": "append",
                        "chunk": "Remote Control streaming succeeded!"
                    })
                    .to_string()
                    .into(),
                ))
                .await;
            let _ = socket
                .send(AxumWsMessage::Text(
                    json!({
                        "t": "event",
                        "event": { "kind": "turnEnd", "status": "completed" }
                    })
                    .to_string()
                    .into(),
                ))
                .await;
            break;
        }
    }
}

#[tokio::test]
async fn remote_control_dynamic_catalog_cwd_binding_suspension_and_mid_session_update() {
    let dir = tempfile::tempdir().expect("tempdir");
    let proj_dir = dir.path().join("goat-repo");
    std::fs::create_dir_all(&proj_dir).expect("mkdir");

    let state = Arc::new(MockRemoteState {
        project_path: proj_dir.to_string_lossy().into_owned(),
        ..Default::default()
    });
    let app = Router::new()
        .route("/remote/hosts", get(mock_hosts))
        .route("/billing/v2/subscription", get(mock_subscription))
        .route("/remote/hosts/{host_id}/trpc/{proc}", post(mock_trpc))
        .route(
            "/remote/hosts/{host_id}/bayside/sessions/{session_id}",
            get(mock_bayside_ws),
        )
        .with_state(Arc::clone(&state));

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = AsideAcpConfig {
        aside_bin: PathBuf::from("nonexistent-aside-cli"),
        api_token: Some("test-rc-token".to_owned()),
        api_url: format!("http://{addr}"),
        account: None,
        profile: None,
        host: None,
        caller_agent: "other".to_owned(),
        state_dir: dir.path().join("state"),
        models_config_path: dir.path().join("missing-models.toml"),
        aside_home: None,
    };

    let mut client = TestClient::start(cfg);
    let _ = client
        .call("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let (new_resp, _) = client
        .call(
            "session/new",
            json!({ "cwd": proj_dir.to_string_lossy(), "mcpServers": [] }),
        )
        .await;
    let sid = new_resp["result"]["sessionId"]
        .as_str()
        .expect("sid")
        .to_owned();
    let cfg_opts = new_resp["result"]["configOptions"]
        .as_array()
        .expect("configOptions");
    let model_opt = cfg_opts
        .iter()
        .find(|o| o["id"] == "model")
        .expect("model opt");
    assert_eq!(model_opt["_meta"]["transport"], "remote_control");
    assert_eq!(
        model_opt["_meta"]["providerSources"][0]["label"],
        "Opencodex"
    );
    assert_eq!(
        model_opt["_meta"]["providerSources"][1]["label"],
        "Aside Pro"
    );
    assert_eq!(
        model_opt["_meta"]["providerSources"][1]["remainingPercent"],
        84
    );

    let mut saw_perm_request = false;
    let (prompt_resp, updates) = client
        .call_with_handler(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "Run check" }]
            }),
            |method, params| {
                if method == "session/request_permission" {
                    saw_perm_request = true;
                    assert_eq!(params["toolCall"]["toolCallId"], "tc_perm_1");
                    json!({ "outcome": { "outcome": "selected", "optionId": "allow_once" } })
                } else {
                    json!({})
                }
            },
        )
        .await;

    assert_eq!(prompt_resp["result"]["stopReason"], "end_turn");
    assert!(
        saw_perm_request,
        "expected ACP permission prompt from park event"
    );
    assert!(updates.iter().any(|u| {
        u["params"]["update"]["content"]["text"] == "Remote Control streaming succeeded!"
    }));

    // Verify projectId + runtimeConfig.workingDirs were bound automatically from session/new(cwd).
    let created = state.created_payloads.lock().await;
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["projectId"], "proj_goat_1");
    assert_eq!(
        created[0]["runtimeConfig"]["workingDirs"][0],
        proj_dir.to_string_lossy().as_ref()
    );

    // Verify suspension resolution payload kept account: false.
    let resolved = state.resolved_suspensions.lock().await;
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0]["response"]["verdict"], "allow");
    assert_eq!(resolved[0]["response"]["account"], false);

    // Mid-session switch updates the SAME Aside session in-place via sessions.update.
    let (upd_resp, _) = client
        .call(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "model", "value": "aside/normal" }),
        )
        .await;
    assert!(upd_resp.get("error").is_none());
    let updated = updates_sent(&state, 1).await;
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0]["sessionId"], "ses_rc_101");
    assert_eq!(updated[0]["model"]["provider"], "aside");
    assert_eq!(updated[0]["model"]["modelId"], "normal");

    client.shutdown().await;
    srv.abort();
}

#[tokio::test]
async fn remote_control_payment_required_falls_back_gracefully_to_cli() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = Arc::new(MockRemoteState {
        payment_required: true,
        ..Default::default()
    });
    let app = Router::new()
        .route("/remote/hosts", get(mock_hosts))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = AsideAcpConfig {
        aside_bin: PathBuf::from("nonexistent-aside-cli"),
        api_token: Some("test-rc-token".to_owned()),
        api_url: format!("http://{addr}"),
        account: None,
        profile: None,
        host: None,
        caller_agent: "other".to_owned(),
        state_dir: dir.path().join("state"),
        models_config_path: dir.path().join("missing-models.toml"),
        aside_home: None,
    };

    let mut client = TestClient::start(cfg);
    let _ = client
        .call("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let (new_resp, _) = client.call("session/new", json!({ "cwd": "" })).await;
    assert!(new_resp.get("error").is_none());
    let model_opt = new_resp["result"]["configOptions"]
        .as_array()
        .and_then(|a| a.iter().find(|o| o["id"] == "model"))
        .expect("model opt");
    assert_eq!(model_opt["_meta"]["transport"], "cli_fallback");

    // Verify no HashMap unused import warning by referencing it cleanly.
    let _: HashMap<String, String> = HashMap::new();

    // Unknown session/resume must error instead of silently creating an empty session.
    let (unknown_resume, _) = client
        .call("session/resume", json!({ "sessionId": "acp_nonexistent" }))
        .await;
    assert!(
        unknown_resume.get("error").is_some(),
        "unknown session/resume must return JSON-RPC error"
    );

    // Invalid modeId must error instead of silently mapping to full-access.
    let (new_ok, _) = client.call("session/new", json!({ "cwd": "" })).await;
    let valid_sid = new_ok["result"]["sessionId"]
        .as_str()
        .expect("valid sid")
        .to_owned();
    let (bad_mode, _) = client
        .call(
            "session/set_mode",
            json!({ "sessionId": valid_sid, "modeId": "unknown-bogus-mode" }),
        )
        .await;
    assert!(
        bad_mode.get("error").is_some(),
        "invalid modeId must return JSON-RPC error"
    );

    client.shutdown().await;
    srv.abort();
}

#[tokio::test]
async fn remote_control_cancel_during_suspension_and_premature_close_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let proj_dir = dir.path().join("repo-cancel");
    std::fs::create_dir_all(&proj_dir).expect("mkdir");

    let interrupted = Arc::new(Mutex::new(0u32));
    let interrupted_clone = Arc::clone(&interrupted);
    let close_prematurely = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let close_clone = Arc::clone(&close_prematurely);

    let app = Router::new()
        .route(
            "/remote/hosts",
            get(|| async {
                Json(json!({
                    "hosts": [{
                        "id": "host-cancel-1",
                        "deviceName": "Test-Mac",
                        "online": true,
                        "remoteControlEnabled": true
                    }]
                }))
            }),
        )
        .route("/billing/v2/subscription", get(mock_subscription))
        .route(
            "/remote/hosts/{host_id}/trpc/{proc}",
            post(
                move |AxumPath((_, proc_name)): AxumPath<(String, String)>| {
                    let interrupted = Arc::clone(&interrupted_clone);
                    async move {
                        match proc_name.as_str() {
                            "models.listAvailable" => Json(json!({
                                "result": [{
                                    "id": "normal",
                                    "name": "Normal",
                                    "provider": "aside",
                                    "reasoning": true,
                                    "contextWindow": 200000,
                                    "availableThinkingLevels": ["low", "medium", "high"],
                                    "supportsFastMode": false
                                }]
                            })),
                            "projects.list" => Json(json!({ "result": [] })),
                            "sessions.create" => Json(
                                json!({ "result": { "id": "ses_susp_cancel", "status": "idle" } }),
                            ),
                            "sessions.get" => Json(json!({
                                "result": {
                                    "id": "ses_susp_cancel",
                                    "status": "suspended",
                                    "suspension": {
                                        "kind": "approval",
                                        "toolCallId": "tc_hang_1",
                                        "suspensionId": "susp_hang",
                                        "title": "Waiting on human approval"
                                    }
                                }
                            })),
                            "sessions.interrupt" => {
                                *interrupted.lock().await += 1;
                                Json(json!({ "result": { "id": "ses_susp_cancel" } }))
                            }
                            _ => Json(json!({ "result": {} })),
                        }
                    }
                },
            ),
        )
        .route(
            "/remote/hosts/{host_id}/bayside/sessions/{session_id}",
            get(move |ws: WebSocketUpgrade| {
                let premature = close_clone.load(std::sync::atomic::Ordering::SeqCst);
                async move {
                    ws.on_upgrade(move |mut socket| async move {
                        while let Some(Ok(AxumWsMessage::Text(raw))) = socket.recv().await {
                            let Ok(frame) = serde_json::from_str::<Value>(&raw) else {
                                continue;
                            };
                            if frame.get("op").and_then(Value::as_str) == Some("submit") {
                                if premature {
                                    // Drop socket immediately without turnEnd.
                                    return;
                                }
                                let _ = socket
                                    .send(AxumWsMessage::Text(
                                        json!({ "t": "event", "event": { "kind": "park" } })
                                            .to_string()
                                            .into(),
                                    ))
                                    .await;
                                // Keep socket open until cancelled.
                                while socket.recv().await.is_some() {}
                                return;
                            }
                        }
                    })
                }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = AsideAcpConfig {
        aside_bin: PathBuf::from("nonexistent-aside-cli"),
        api_token: Some("test-rc-token".to_owned()),
        api_url: format!("http://{addr}"),
        account: None,
        profile: None,
        host: None,
        caller_agent: "other".to_owned(),
        state_dir: dir.path().join("state"),
        models_config_path: dir.path().join("missing-models.toml"),
        aside_home: None,
    };

    let mut client = TestClient::start(cfg);
    let _ = client
        .call("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let (new_resp, _) = client
        .call("session/new", json!({ "cwd": proj_dir.to_string_lossy() }))
        .await;
    let sid = new_resp["result"]["sessionId"]
        .as_str()
        .expect("sid")
        .to_owned();

    // 1. Start a prompt that enters `park` suspension, do NOT reply to permission request,
    //    send another prompt, then send `session/cancel` and verify immediate cancel!
    let p1 = client
        .send_request(
            "session/prompt",
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "park me" }] }),
        )
        .await;

    // Wait until agent sends `session/request_permission`.
    loop {
        let msg = client.read_msg().await;
        if msg.get("method").and_then(Value::as_str) == Some("session/request_permission") {
            break;
        }
    }

    // A concurrent prompt goes into the running turn, so the cancel answers both.
    let dup_id = client
        .send_request(
            "session/prompt",
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "duplicate" }] }),
        )
        .await;
    // Concurrent set_mode("guard") must succeed and stay preserved after turn completes.
    let mode_id = client
        .send_request(
            "session/set_mode",
            json!({ "sessionId": sid, "modeId": "guard" }),
        )
        .await;
    let cancel_id = client
        .send_request("session/cancel", json!({ "sessionId": sid }))
        .await;

    let (mut got_dup_cancelled, mut got_mode_ok, mut got_cancel_ok, mut got_p1_cancelled) =
        (false, false, false, false);
    while !(got_dup_cancelled && got_mode_ok && got_cancel_ok && got_p1_cancelled) {
        let msg = client.read_msg().await;
        if msg.get("id") == Some(&json!(dup_id)) {
            assert_eq!(msg["result"]["stopReason"], "cancelled");
            got_dup_cancelled = true;
        } else if msg.get("id") == Some(&json!(mode_id)) {
            assert!(msg.get("error").is_none());
            got_mode_ok = true;
        } else if msg.get("id") == Some(&json!(cancel_id)) {
            assert!(msg.get("error").is_none());
            got_cancel_ok = true;
        } else if msg.get("id") == Some(&json!(p1)) {
            assert_eq!(msg["result"]["stopReason"], "cancelled");
            got_p1_cancelled = true;
        }
    }
    assert!(*interrupted.lock().await >= 1);

    // Confirm concurrent `guard` mode was NOT overwritten by turn completion.
    let (reloaded, _) = client
        .call("session/resume", json!({ "sessionId": sid }))
        .await;
    assert_eq!(reloaded["result"]["modes"]["currentModeId"], "guard");

    // 2. Premature WS close without `turnEnd` MUST return an error, never `end_turn`.
    close_prematurely.store(true, std::sync::atomic::Ordering::SeqCst);
    let (premature_resp, _) = client
        .call(
            "session/prompt",
            json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "drop ws" }] }),
        )
        .await;
    assert!(
        premature_resp.get("error").is_some(),
        "premature WS close must return JSON-RPC error"
    );

    client.shutdown().await;
    srv.abort();
}

/// Remote Control takes `/proactive` as the session's proactive mode, never as a message.
#[tokio::test]
async fn proactive_sets_the_remote_control_sessions_mode() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = Arc::new(MockRemoteState::default());
    let (mut client, srv) = remote_client(dir.path(), &state).await;
    let (new, _) = client.call("session/new", json!({ "cwd": "" })).await;
    let sid = new["result"]["sessionId"].as_str().expect("sid").to_owned();
    let prompt =
        |text: &str| json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": text }] });
    let allow = |_: &str, _: &Value| json!({ "outcome": { "outcome": "selected", "optionId": "allow_once" } });

    let (on, _) = client.call("session/prompt", prompt("/proactive")).await;
    assert_eq!(on["result"]["stopReason"], "end_turn", "{on}");
    assert!(
        state.created_payloads.lock().await.is_empty(),
        "no turn ran"
    );

    let (ran, _) = client
        .call_with_handler("session/prompt", prompt("Run check"), allow)
        .await;
    assert_eq!(ran["result"]["stopReason"], "end_turn", "{ran}");
    let created = state.created_payloads.lock().await.clone();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["runtimeConfig"]["proactiveMode"], true);

    client
        .call("session/prompt", prompt("/proactive off"))
        .await;
    let modes = |updates: &[Value]| -> Vec<Value> {
        let mode = |update: &Value| update["runtimeConfig"]["proactiveMode"].clone();
        updates.iter().map(mode).collect()
    };
    let updated = state.updated_payloads.lock().await.clone();
    assert_eq!(modes(&updated), [json!(false)]);

    let (ran, _) = client
        .call_with_handler("session/prompt", prompt("/proactive Run check"), allow)
        .await;
    assert_eq!(ran["result"]["stopReason"], "end_turn", "{ran}");
    let updated = state.updated_payloads.lock().await.clone();
    assert_eq!(modes(&updated), [json!(false), json!(true)]);
    client.shutdown().await;
    srv.abort();
}

/// An option changed while a turn runs is what Aside has after it. The end of the turn does not take that
/// back, so the next turn has nothing to send again.
#[tokio::test]
async fn an_option_changed_during_a_turn_stays_applied_after_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = Arc::new(MockRemoteState::default());
    let (mut client, srv) = remote_client(dir.path(), &state).await;
    let (new, _) = client.call("session/new", json!({ "cwd": "" })).await;
    let sid = new["result"]["sessionId"].as_str().expect("sid").to_owned();
    let prompt = json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": "Run check" }] });
    let allow = |_: &str, _: &Value| json!({ "outcome": { "outcome": "selected", "optionId": "allow_once" } });
    // The first turn binds the options to the Aside session.
    client
        .call_with_handler("session/prompt", prompt.clone(), allow)
        .await;

    let turn = client.send_request("session/prompt", prompt.clone()).await;
    let asked = loop {
        let message = client.read_msg().await;
        if message["method"] == "session/request_permission" {
            break message["id"].clone();
        }
    };
    let effort = json!({ "sessionId": sid, "configId": "thought_level", "value": "low" });
    let (set, _) = client.call("session/set_config_option", effort).await;
    assert!(set.get("error").is_none(), "{set}");
    assert_eq!(updates_sent(&state, 1).await.len(), 1);
    client
        .send_raw(json!({ "jsonrpc": "2.0", "id": asked, "result": allow("", &Value::Null) }))
        .await;
    while client.read_msg().await.get("id") != Some(&json!(turn)) {}

    client
        .call_with_handler("session/prompt", prompt, allow)
        .await;
    let updated = state.updated_payloads.lock().await.clone();
    assert_eq!(updated.len(), 1, "{updated:?}");
    client.shutdown().await;
    srv.abort();
}

/// The options and folders the mock was sent, once there are so many.
async fn updates_sent(state: &MockRemoteState, count: usize) -> Vec<Value> {
    for _ in 0..1500 {
        let sent = state.updated_payloads.lock().await.clone();
        if sent.len() >= count {
            return sent;
        }
        // discipline-allow: test-fixed-sleep bounded poll for a call the bridge makes
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no {count} updates");
}

/// A bridge on the mock's Remote Control.
async fn remote_client(
    dir: &std::path::Path,
    state: &Arc<MockRemoteState>,
) -> (TestClient, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route("/remote/hosts", get(mock_hosts))
        .route("/billing/v2/subscription", get(mock_subscription))
        .route("/remote/hosts/{host_id}/trpc/{proc}", post(mock_trpc))
        .route(
            "/remote/hosts/{host_id}/bayside/sessions/{session_id}",
            get(mock_bayside_ws),
        )
        .with_state(Arc::clone(state));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let client = TestClient::start(AsideAcpConfig {
        aside_bin: PathBuf::from("nonexistent-aside-cli"),
        api_token: Some("test-rc-token".to_owned()),
        api_url: format!("http://{addr}"),
        account: None,
        profile: None,
        host: None,
        caller_agent: "other".to_owned(),
        state_dir: dir.join("state"),
        models_config_path: dir.join("missing-models.toml"),
        aside_home: None,
    });
    (client, srv)
}
