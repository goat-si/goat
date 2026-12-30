//! A Remote Control whose WebSocket the test plays, and the requests both of its test files send.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::Path as AxumPath;
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use goat2_aside_acp::config::AsideAcpConfig;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::support::TestClient;

pub fn config(dir: &Path, aside_bin: PathBuf, api_url: Option<String>) -> AsideAcpConfig {
    AsideAcpConfig {
        aside_bin,
        api_token: api_url.as_ref().map(|_| "test-rc-token".to_owned()),
        api_url: api_url.unwrap_or_else(|| "https://api.aside.com".to_owned()),
        account: None,
        profile: None,
        host: None,
        caller_agent: "other".to_owned(),
        state_dir: dir.join("state"),
        models_config_path: dir.join("missing-models.toml"),
        aside_home: None,
    }
}

pub async fn open_session(client: &mut TestClient) -> String {
    let (init, _) = client
        .call("initialize", json!({ "protocolVersion": 1 }))
        .await;
    assert_eq!(
        init["result"]["agentCapabilities"]["_meta"]["steerWithPrompt"],
        true
    );
    new_session(client).await
}

pub async fn new_session(client: &mut TestClient) -> String {
    let (new, _) = client.call("session/new", json!({ "cwd": "" })).await;
    new["result"]["sessionId"].as_str().expect("sid").to_owned()
}

pub async fn prompt(client: &mut TestClient, session: &str, text: &str) -> u64 {
    let params = json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] });
    client.send_request("session/prompt", params).await
}

/// Reads until each request is answered. The answers in the order they came, and the text in between.
pub async fn answers(client: &mut TestClient, ids: &[u64]) -> (Vec<(u64, String)>, String) {
    let (mut answers, mut text) = (Vec::new(), String::new());
    while answers.len() < ids.len() {
        let message = client.read_msg().await;
        if let Some(id) = message["id"].as_u64().filter(|id| ids.contains(id)) {
            let answer = match message["result"]["stopReason"].as_str() {
                Some(stop) => stop.to_owned(),
                None => message["error"]["code"].to_string(),
            };
            answers.push((id, answer));
        } else if message["params"]["update"]["sessionUpdate"] == "agent_message_chunk" {
            text += message["params"]["update"]["content"]["text"]
                .as_str()
                .expect("text");
        }
    }
    (answers, text)
}

/// A status the scripted Remote Control has no answer for.
pub const UNKNOWN: &str = "unknown";
/// A status in which the scripted Remote Control opens no session: the account has no plan for it.
pub const NO_PLAN: &str = "no plan";
/// A status in which it takes updates, and no answer to them arrives.
pub const LOSES_ANSWERS: &str = "loses answers";

/// A Remote Control whose WebSocket the test plays.
pub struct Remote {
    received: mpsc::UnboundedReceiver<Value>,
    send: mpsc::UnboundedSender<Value>,
    /// The session that every call about it answers.
    session: Arc<Mutex<Value>>,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    pub sockets: Arc<AtomicUsize>,
    pub url: String,
    pub server: tokio::task::JoinHandle<()>,
    /// While true, sessions.update is received and not answered.
    held: watch::Sender<bool>,
}

impl Remote {
    pub async fn start() -> Self {
        Self::with_models(json!([{
            "id": "normal", "name": "Normal", "provider": "aside", "reasoning": true,
            "contextWindow": 200000
        }]))
        .await
    }

    #[allow(dead_code)]
    pub async fn with_hosts(hosts: Value) -> Self {
        Self::with_models_and_hosts(
            json!([{
                "id": "normal", "name": "Normal", "provider": "aside", "reasoning": true,
                "contextWindow": 200000
            }]),
            hosts,
        )
        .await
    }

    pub async fn with_models(models: Value) -> Self {
        let hosts = json!({ "hosts": [{
            "id": "host-1",
            "deviceName": test_local_hostname(),
            "online": true,
            "remoteControlEnabled": true
        }] });
        Self::with_models_and_hosts(models, hosts).await
    }

    async fn with_models_and_hosts(models: Value, hosts: Value) -> Self {
        let (received_tx, received) = mpsc::unbounded_channel::<Value>();
        let (send, to_send) = mpsc::unbounded_channel::<Value>();
        let to_send = Arc::new(tokio::sync::Mutex::new(to_send));
        let session = Arc::new(Mutex::new(json!({ "id": "ses_rc", "status": "running" })));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let sockets = Arc::new(AtomicUsize::new(0));
        let held = watch::Sender::new(false);
        let call = {
            let (session, calls) = (Arc::clone(&session), Arc::clone(&calls));
            let held = held.subscribe();
            move |AxumPath((_, name)): AxumPath<(String, String)>, Json(body): Json<Value>| {
                let session = session.lock().expect("session").clone();
                calls.lock().expect("calls").push((name.clone(), body));
                let (models, mut held) = (models.clone(), held.clone());
                async move {
                    if name == "sessions.update" {
                        let _ = held.wait_for(|held| !held).await;
                    }
                    let lost = name == "sessions.update" && session["status"] == LOSES_ANSWERS;
                    if lost || name == "sessions.get" && session["status"] == UNKNOWN {
                        return (StatusCode::BAD_GATEWAY, Json(json!({})));
                    }
                    if name == "sessions.create" && session["status"] == NO_PLAN {
                        let refusal = json!({ "code": "PAYMENT_REQUIRED", "error": "No plan." });
                        return (StatusCode::PAYMENT_REQUIRED, Json(refusal));
                    }
                    let reply = match name.as_str() {
                        "models.listAvailable" => json!({ "result": models }),
                        "projects.list" => json!({ "result": [] }),
                        _ => json!({ "result": session }),
                    };
                    (StatusCode::OK, Json(reply))
                }
            }
        };
        let socket = {
            let sockets = Arc::clone(&sockets);
            move |upgrade: WebSocketUpgrade| {
                sockets.fetch_add(1, Ordering::SeqCst);
                let (received, to_send) = (received_tx.clone(), Arc::clone(&to_send));
                async move {
                    upgrade.on_upgrade(move |mut socket| async move {
                        let mut to_send = to_send.lock().await;
                        loop {
                            tokio::select! {
                                frame = to_send.recv() => {
                                    // Null closes the socket.
                                    let Some(frame) = frame.filter(|frame| !frame.is_null()) else {
                                        return;
                                    };
                                    let text = Message::Text(frame.to_string().into());
                                    if socket.send(text).await.is_err() {
                                        return;
                                    }
                                }
                                message = socket.recv() => match message {
                                    Some(Ok(Message::Text(text))) => {
                                        let frame = serde_json::from_str(&text).expect("frame");
                                        let _ = received.send(frame);
                                    }
                                    Some(Ok(_)) => {}
                                    _ => return,
                                }
                            }
                        }
                    })
                }
            }
        };
        let app = Router::new()
            .route("/remote/hosts", get(move || async move { Json(hosts) }))
            .route(
                "/billing/v2/subscription",
                get(|| async { Json(json!({})) }),
            )
            .route("/remote/hosts/{host}/trpc/{name}", post(call))
            .route(
                "/remote/hosts/{host}/bayside/sessions/{session}",
                get(socket),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            received,
            send,
            session,
            calls,
            sockets,
            url,
            server,
            held,
        }
    }

    /// The next message submitted.
    pub async fn submitted(&mut self) -> Value {
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(15), self.received.recv())
                .await
                .expect("a submit")
                .expect("socket");
            if frame["op"] == "submit" {
                return frame;
            }
        }
    }

    pub fn frame(&self, frame: Value) {
        self.send.send(frame).expect("send");
    }

    pub fn ack(&self, submit: &Value) {
        self.frame(json!({ "t": "ack", "requestId": submit["requestId"] }));
    }

    pub fn draft(&self, text: &str) {
        self.frame(
            json!({ "t": "draft", "channel": "block:0:text", "op": "append", "chunk": text }),
        );
    }

    pub fn turn_end(&self, status: &str) {
        self.frame(json!({ "t": "event", "event": { "kind": "turnEnd", "status": status } }));
    }

    pub fn now(&self, status: &'static str) {
        self.set("status", json!(status));
    }

    pub fn set(&self, key: &str, value: Value) {
        self.session.lock().expect("session")[key] = value;
    }

    pub fn hold_updates(&self, hold: bool) {
        self.held.send_replace(hold);
    }

    pub fn called(&self, name: &str) -> usize {
        self.bodies(name).len()
    }

    /// Waits until this procedure was called so many times.
    pub async fn receives(&self, name: &str, count: usize) {
        for _ in 0..1500 {
            if self.called(name) >= count {
                return;
            }
            // discipline-allow: test-fixed-sleep bounded poll for a call the bridge makes
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{name} was called {} times", self.called(name));
    }

    /// What each call of this procedure was sent.
    pub fn bodies(&self, name: &str) -> Vec<Value> {
        let calls = self.calls.lock().expect("calls");
        let named = calls.iter().filter(|(call, _)| call == name);
        named.map(|(_, body)| body.clone()).collect()
    }
}

/// A test that ends early leaves no request waiting.
impl Drop for Remote {
    fn drop(&mut self) {
        self.hold_updates(false);
        self.server.abort();
    }
}

pub fn test_local_hostname() -> String {
    #[cfg(unix)]
    {
        let out = std::process::Command::new("hostname")
            .output()
            .expect("hostname command");
        assert!(out.status.success(), "hostname failed");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME").expect("COMPUTERNAME")
    }
}
