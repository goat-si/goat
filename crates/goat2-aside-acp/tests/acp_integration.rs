//! End-to-end integration tests for `aside-acp` over a mock Remote Control.

mod support;

use std::sync::Arc;

use axum::extract::ws::{Message as AxumWsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use support::{TestClient, serve_remote};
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

fn hosts(id: &str) -> Value {
    json!({ "hosts": [{ "id": id, "deviceName": "Test-Mac", "online": true, "remoteControlEnabled": true }] })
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
    (StatusCode::OK, Json(hosts("host-mac-1")))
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

async fn send(socket: &mut WebSocket, frame: Value) {
    let _ = socket
        .send(AxumWsMessage::Text(frame.to_string().into()))
        .await;
}

async fn send_event(socket: &mut WebSocket, event: Value) {
    send(socket, json!({ "t": "event", "event": event })).await;
}

async fn handle_mock_ws(mut socket: WebSocket, st: Arc<MockRemoteState>) {
    while let Some(Ok(AxumWsMessage::Text(raw))) = socket.recv().await {
        let Ok(frame) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if frame.get("op").and_then(Value::as_str) == Some("submit") {
            let draft = |channel: &str| json!({ "t": "draft", "key": "m1", "channel": channel });
            send(
                &mut socket,
                json!({ "t": "ack", "requestId": frame["requestId"] }),
            )
            .await;
            let mut thinking = draft("block:0:thinking");
            (thinking["op"], thinking["chunk"]) = (json!("append"), json!("Inspecting project"));
            send(&mut socket, thinking).await;
            let mut call = draft("block:1:toolCall");
            (call["op"], call["value"]) = (
                json!("replace"),
                json!({ "id": "tc_perm_1", "name": "bash" }),
            );
            send(&mut socket, call).await;
            // Trigger an interactive approval suspension and await resolveSuspension before finishing.
            send_event(&mut socket, json!({ "kind": "park" })).await;
            let resolved = st.suspension_resolved_notify.notified();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(10), resolved).await;
            let result = json!({ "role": "toolResult", "toolCallId": "tc_perm_1", "content": [{ "text": "ok" }], "isError": false });
            send_event(&mut socket, json!({ "kind": "message", "message": result })).await;
            let mut text = draft("block:2:text");
            (text["op"], text["chunk"]) = (
                json!("append"),
                json!("Remote Control streaming succeeded!"),
            );
            send(&mut socket, text).await;
            send_event(
                &mut socket,
                json!({ "kind": "turnEnd", "status": "completed" }),
            )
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
    let (mut client, srv) = remote_client(dir.path(), &state).await;
    let _ = client
        .call("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let (sid, model_opt) = client.open_session(&proj_dir).await;
    assert_eq!(model_opt["_meta"]["transport"], "remote_control");
    let sources = &model_opt["_meta"]["providerSources"];
    assert_eq!(sources[0]["label"], "Opencodex");
    assert_eq!(sources[1]["label"], "Aside Pro");
    assert_eq!(sources[1]["remainingPercent"], 84);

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
    let normal = json!({ "sessionId": sid, "configId": "model", "value": "aside/normal" });
    let (upd_resp, _) = client.call("session/set_config_option", normal).await;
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
    let (mut client, srv) = client_for_app(dir.path(), app).await;
    let _ = client
        .call("initialize", json!({ "protocolVersion": 1 }))
        .await;
    let (_, model_opt) = client.open_session("".as_ref()).await;
    assert_eq!(model_opt["_meta"]["transport"], "cli_fallback");

    // Unknown session/resume must error instead of silently creating an empty session.
    let (unknown_resume, _) = client
        .call("session/resume", json!({ "sessionId": "acp_nonexistent" }))
        .await;
    assert!(unknown_resume["error"].is_object(), "{unknown_resume}");

    // Invalid modeId must error instead of silently mapping to full-access.
    let valid_sid = client.new_session().await;
    let bogus = json!({ "sessionId": valid_sid, "modeId": "unknown-bogus-mode" });
    let (bad_mode, _) = client.call("session/set_mode", bogus).await;
    assert!(bad_mode["error"].is_object(), "{bad_mode}");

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
            get(|| async { Json(hosts("host-cancel-1")) }),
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
                                send_event(&mut socket, json!({ "kind": "park" })).await;
                                // Keep socket open until cancelled.
                                while socket.recv().await.is_some() {}
                                return;
                            }
                        }
                    })
                }
            }),
        );

    let (mut client, srv) = client_for_app(dir.path(), app).await;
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
    let mut asked = client.read_msg().await;
    while asked["method"] != "session/request_permission" {
        asked = client.read_msg().await;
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

    let mut waiting = vec![p1, dup_id, mode_id, cancel_id];
    while !waiting.is_empty() {
        let msg = client.read_msg().await;
        let Some(at) = waiting.iter().position(|id| msg["id"] == json!(id)) else {
            continue;
        };
        let prompt = [p1, dup_id].contains(&waiting.remove(at));
        assert!(msg.get("error").is_none(), "{msg}");
        assert!(
            !prompt || msg["result"]["stopReason"] == "cancelled",
            "{msg}"
        );
    }
    assert!(*interrupted.lock().await >= 1);
    let cancelled = json!({ "outcome": { "outcome": "cancelled" } });
    client
        .send_raw(json!({ "jsonrpc": "2.0", "id": asked["id"], "result": cancelled }))
        .await;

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
    assert!(premature_resp["error"].is_object(), "{premature_resp}");

    client.shutdown().await;
    srv.abort();
}

/// Remote Control takes `/proactive` as the session's proactive mode, never as a message.
#[tokio::test]
async fn proactive_sets_the_remote_control_sessions_mode() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state = Arc::new(MockRemoteState::default());
    let (mut client, srv) = remote_client(dir.path(), &state).await;
    let sid = client.new_session().await;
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
    let sid = client.new_session().await;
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
    client_for_app(dir, app).await
}

async fn client_for_app(
    dir: &std::path::Path,
    app: Router,
) -> (TestClient, tokio::task::JoinHandle<()>) {
    let (config, srv) = serve_remote(dir, app).await;
    (TestClient::start(config), srv)
}
