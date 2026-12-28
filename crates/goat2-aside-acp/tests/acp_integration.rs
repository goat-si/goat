//! End-to-end integration tests for `aside-acp` across fake CLI and mock Remote Control transports.

use std::collections::HashMap;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::ws::{Message as AxumWsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use goat2_aside_acp::config::AsideAcpConfig;
use goat2_aside_acp::server::run_server;
#[cfg(unix)]
use goat2_aside_acp::state::{ActiveSessionJournalEntry, StateStore};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, Notify};

struct TestClient {
    writer: tokio::io::DuplexStream,
    reader: tokio::io::Lines<BufReader<tokio::io::DuplexStream>>,
    server_task: tokio::task::JoinHandle<std::io::Result<()>>,
    next_id: u64,
}

impl TestClient {
    fn start(config: AsideAcpConfig) -> Self {
        let (client_to_srv, srv_from_client) = tokio::io::duplex(128 * 1024);
        let (srv_to_client, client_from_srv) = tokio::io::duplex(128 * 1024);
        let server_task = tokio::spawn(async move {
            run_server(config, BufReader::new(srv_from_client), srv_to_client).await
        });
        Self {
            writer: client_to_srv,
            reader: BufReader::new(client_from_srv).lines(),
            server_task,
            next_id: 1,
        }
    }

    async fn send_raw(&mut self, msg: Value) {
        let mut line = serde_json::to_string(&msg).expect("serialize");
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .await
            .expect("write rpc");
        self.writer.flush().await.expect("flush rpc");
    }

    async fn send_request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send_raw(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
        .await;
        id
    }

    async fn read_msg(&mut self) -> Value {
        let line =
            tokio::time::timeout(std::time::Duration::from_secs(15), self.reader.next_line())
                .await
                .expect("rpc read timeout")
                .expect("rpc io")
                .expect("rpc eof");
        serde_json::from_str(&line).expect("parse rpc json")
    }

    /// Wait for response matching `expected_id`, collecting notifications and auto-answering
    /// inbound permission/elicitation requests via `on_request`.
    async fn call_with_handler<F>(
        &mut self,
        method: &str,
        params: Value,
        mut on_request: F,
    ) -> (Value, Vec<Value>)
    where
        F: FnMut(&str, &Value) -> Value,
    {
        let id = self.send_request(method, params).await;
        let mut notifications = Vec::new();
        loop {
            let msg = self.read_msg().await;
            if msg.get("method").is_none() && msg.get("id") == Some(&json!(id)) {
                return (msg, notifications);
            }
            if let Some(m) = msg.get("method").and_then(Value::as_str) {
                if let Some(req_id) = msg.get("id").cloned() {
                    let result = on_request(m, msg.get("params").unwrap_or(&Value::Null));
                    self.send_raw(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": result
                    }))
                    .await;
                } else {
                    notifications.push(msg);
                }
            }
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> (Value, Vec<Value>) {
        self.call_with_handler(method, params, |_, _| json!({}))
            .await
    }

    async fn shutdown(self) {
        drop(self.writer);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), self.server_task).await;
    }
}

#[cfg(unix)]
fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    let mut perms = std::fs::metadata(&path).expect("meta").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).expect("chmod");
    path
}

#[cfg(unix)]
#[tokio::test]
async fn fake_cli_full_lifecycle_streaming_handoff_cancel_delete_and_orphan_sweep() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log_path = dir.path().join("cli.log");
    let started_flag = dir.path().join("hang-started");
    let fake_cli = write_executable_script(
        dir.path(),
        "fake-aside",
        &format!(
            r#"#!/bin/sh
echo "ARGV: $*" >> "{log}"
case "$1" in
  usage)
    echo '{{"plan":{{"slug":"free","name":"Free"}},"weekly":{{"remainingPercent":92}}}}'
    exit 0
    ;;
  exec)
    echo "created new session: ses_cli_001" >&2
    case "$*" in
      *HANG_PLEASE*)
        echo "started" > "{started}"
        trap 'exit 143' TERM
        while :; do :; done
        ;;
      *)
        echo "Thinking: checking workspace" >&2
        echo "browser_open(url: 'https://example.com') [tc_9]" >&2
        echo " > page loaded" >&2
        printf "Hello from fake aside!"
        exit 0
        ;;
    esac
    ;;
  session)
    sub="$2"
    case "$sub" in
      resume)
        echo "continuing existing session: $3" >&2
        printf "Resumed reply!"
        exit 0
        ;;
      stop|delete)
        echo '{{"outcome":"ok"}}'
        exit 0
        ;;
    esac
    ;;
esac
exit 0
"#,
            log = log_path.display(),
            started = started_flag.display()
        ),
    );

    let state_dir = dir.path().join("state");
    let models_path = dir.path().join("models.toml");
    std::fs::write(
        &models_path,
        r#"
[[sources]]
id = "opencodex"
label = "Opencodex"

[[models]]
id = "opencodex/gpt-6.1-terra"
name = "gpt-6.1-terra (native)"
short_name = "gpt-6.1-terra"
provider = "opencodex"
source_label = "Opencodex"
context_window_tokens = 400000
efforts = ["low", "medium", "high", "xhigh", "ultrabrowse"]
speeds = ["standard", "fast", "ultrafast"]
"#,
    )
    .expect("write models.toml");

    // Pre-seed a dead PID in the zombie recovery journal to verify startup sweep.
    let store = StateStore::new(state_dir.clone());
    store
        .record_active_session(ActiveSessionJournalEntry {
            acp_session_id: "acp_orphan".to_owned(),
            aside_session_id: "ses_orphan_999".to_owned(),
            transport: "cli_fallback".to_owned(),
            remote_host_id: None,
            pid: 999_999,
            profile_key: "u0".to_owned(),
            started_at_ms: 1,
        })
        .expect("seed orphan");

    let cfg = AsideAcpConfig {
        aside_bin: fake_cli,
        api_token: None,
        api_url: "https://api.aside.com".to_owned(),
        account: Some("u0".to_owned()),
        profile: None,
        host: None,
        caller_agent: "other".to_owned(),
        state_dir: state_dir.clone(),
        models_config_path: models_path,
        aside_home: None,
    };

    let mut client = TestClient::start(cfg);

    let (init_resp, _) = client
        .call("initialize", json!({ "protocolVersion": 1 }))
        .await;
    assert_eq!(init_resp["result"]["agentInfo"]["name"], "aside-acp");
    assert_eq!(
        init_resp["result"]["agentCapabilities"]["loadSession"],
        false
    );
    assert!(
        init_resp["result"]["agentCapabilities"]["sessionCapabilities"]
            .get("resume")
            .is_some()
    );

    let work_dir = dir.path().join("project-alpha");
    std::fs::create_dir_all(&work_dir).expect("mkdir");
    let (new_resp, _) = client
        .call(
            "session/new",
            json!({ "cwd": work_dir.to_string_lossy(), "mcpServers": [] }),
        )
        .await;
    let sid = new_resp["result"]["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_owned();
    let cfg_opts = new_resp["result"]["configOptions"]
        .as_array()
        .expect("configOptions");
    let model_opt = cfg_opts
        .iter()
        .find(|o| o["id"] == "model")
        .expect("model opt");
    assert_eq!(
        model_opt["_meta"]["providerSources"][0]["label"],
        "Opencodex"
    );
    assert_eq!(
        model_opt["_meta"]["providerSources"][1]["label"],
        "Aside Free"
    );
    assert_eq!(
        model_opt["_meta"]["providerSources"][1]["remainingPercent"],
        92
    );

    // Update options before turn 1.
    let (set_resp, _) = client
        .call(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "thought_level", "value": "ultrabrowse" }),
        )
        .await;
    assert!(set_resp.get("error").is_none());
    let (set_speed, _) = client
        .call(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "serviceTier", "value": "fast" }),
        )
        .await;
    assert!(set_speed.get("error").is_none());

    // Turn 1: exec with explicit permission, model, effort, speed, cwd context, streaming chunks.
    let (prompt_resp, updates) = client
        .call(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "Check status" }]
            }),
        )
        .await;
    assert_eq!(prompt_resp["result"]["stopReason"], "end_turn");
    assert!(
        updates
            .iter()
            .any(|u| { u["params"]["update"]["sessionUpdate"] == "agent_thought_chunk" })
    );
    assert!(updates.iter().any(|u| {
        u["params"]["update"]["sessionUpdate"] == "tool_call"
            && u["params"]["update"]["toolCallId"] == "tc_9"
    }));
    assert!(updates.iter().any(|u| {
        u["params"]["update"]["sessionUpdate"] == "tool_call_update"
            && u["params"]["update"]["status"] == "completed"
    }));
    assert!(updates.iter().any(|u| {
        u["params"]["update"]["sessionUpdate"] == "agent_message_chunk"
            && u["params"]["update"]["content"]["text"] == "Hello from fake aside!"
    }));
    assert!(store.load_active_journal().is_empty());

    // Turn 2 (same selection): resumes existing session.
    let (resume_resp, resume_updates) = client
        .call(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "Follow up" }]
            }),
        )
        .await;
    assert_eq!(resume_resp["result"]["stopReason"], "end_turn");
    assert!(
        resume_updates
            .iter()
            .any(|u| { u["params"]["update"]["content"]["text"] == "Resumed reply!" })
    );

    // Turn 3 (mid-thread model switch): transparently starts fresh exec with handoff summary.
    let (switch_resp, _) = client
        .call(
            "session/set_config_option",
            json!({ "sessionId": sid, "configId": "model", "value": "aside/normal" }),
        )
        .await;
    assert!(switch_resp.get("error").is_none());
    let (post_switch, _) = client
        .call(
            "session/prompt",
            json!({
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": "Continue on Aside Normal" }]
            }),
        )
        .await;
    assert_eq!(post_switch["result"]["stopReason"], "end_turn");

    // Turn 4: cancellation (wait for started marker file, then send session/cancel).
    let (new_cancel_resp, _) = client
        .call("session/new", json!({ "cwd": work_dir.to_string_lossy() }))
        .await;
    let cancel_sid = new_cancel_resp["result"]["sessionId"]
        .as_str()
        .expect("cancel sid")
        .to_owned();
    let prompt_id = client
        .send_request(
            "session/prompt",
            json!({
                "sessionId": cancel_sid,
                "prompt": [{ "type": "text", "text": "HANG_PLEASE" }]
            }),
        )
        .await;
    // Wait until fake child proves startup via marker file (bounded polling, no fixed sleep).
    let mut waited = 0u32;
    while !started_flag.exists() && waited < 400 {
        tokio::task::yield_now().await;
        waited += 1;
        if !started_flag.exists() {
            // discipline-allow: test-fixed-sleep bounded readiness poll waiting on fake child start marker
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
    assert!(started_flag.exists(), "fake child never wrote start marker");

    let cancel_req_id = client
        .send_request("session/cancel", json!({ "sessionId": cancel_sid }))
        .await;
    let mut saw_prompt_cancelled = false;
    let mut saw_cancel_ack = false;
    while !(saw_prompt_cancelled && saw_cancel_ack) {
        let msg = client.read_msg().await;
        if msg.get("id") == Some(&json!(cancel_req_id)) {
            saw_cancel_ack = true;
        } else if msg.get("id") == Some(&json!(prompt_id)) {
            assert_eq!(msg["result"]["stopReason"], "cancelled");
            saw_prompt_cancelled = true;
        }
    }

    // Delete session.
    let (del_resp, _) = client
        .call("session/delete", json!({ "sessionId": sid }))
        .await;
    assert!(del_resp.get("error").is_none());

    client.shutdown().await;

    let log_text = std::fs::read_to_string(&log_path).expect("read cli.log");
    assert!(
        log_text.contains("session stop --account u0 --json ses_orphan_999"),
        "expected startup zombie sweep in log:\n{log_text}"
    );
    assert!(
        log_text.contains("--permission full-access"),
        "expected explicit permission in log:\n{log_text}"
    );
    assert!(
        log_text.contains("session resume --account u0 ses_cli_001"),
        "expected session resume on turn 2:\n{log_text}"
    );
    assert!(
        log_text.contains("Continuing conversation after model/option change"),
        "expected mid-thread handoff summary after model change:\n{log_text}"
    );
    assert!(
        log_text.contains("session delete --account u0 --yes --json ses_cli_001"),
        "expected session delete:\n{log_text}"
    );
}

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
    let updated = state.updated_payloads.lock().await;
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
    //    verify duplicate prompt is rejected, then send `session/cancel` and verify immediate cancel!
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

    // Duplicate concurrent prompt must be rejected without clobbering active turn.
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

    let (mut got_dup_err, mut got_mode_ok, mut got_cancel_ok, mut got_p1_cancelled) =
        (false, false, false, false);
    while !(got_dup_err && got_mode_ok && got_cancel_ok && got_p1_cancelled) {
        let msg = client.read_msg().await;
        if msg.get("id") == Some(&json!(dup_id)) {
            assert!(msg.get("error").is_some(), "duplicate prompt must error");
            got_dup_err = true;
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
