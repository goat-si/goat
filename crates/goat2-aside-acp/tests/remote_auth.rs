//! How a turn's WebSocket signs in to Remote Control.

mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use goat2_aside_acp::config::AsideAcpConfig;
use goat2_aside_acp::errors::ERR_AUTH_REQUIRED;
use serde_json::{Value, json};
use support::TestClient;
use tokio::sync::Mutex;

const TOKEN: &str = "opaque-value-99887766";

/// A relay that can refuse the token, and what each upgrade asked it with.
#[derive(Default)]
struct Relay {
    refuses: AtomicBool,
    upgrades: Mutex<Vec<(String, Option<String>)>>,
}

/// The relay's answer to a token it does not take.
fn refusal() -> Response {
    let body = json!({ "error": "Invalid token", "code": "ACCESS_TOKEN_INVALID" });
    (StatusCode::UNAUTHORIZED, Json(body)).into_response()
}

async fn trpc(
    State(relay): State<Arc<Relay>>,
    Path((_, name)): Path<(String, String)>,
) -> Response {
    if relay.refuses.load(Ordering::SeqCst) {
        return refusal();
    }
    let body = match name.as_str() {
        "models.listAvailable" => json!({ "result": [{
            "id": "normal", "name": "Normal", "provider": "aside", "reasoning": true,
            "contextWindow": 200000, "availableThinkingLevels": ["low", "high"]
        }] }),
        "projects.list" => json!({ "result": [] }),
        _ => json!({ "result": { "id": "ses_auth" } }),
    };
    Json(body).into_response()
}

async fn upgrade(
    State(relay): State<Arc<Relay>>,
    uri: Uri,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let authorization = headers
        .get("authorization")
        .map(|value| value.to_str().expect("ascii").to_owned());
    relay
        .upgrades
        .lock()
        .await
        .push((uri.to_string(), authorization));
    if relay.refuses.load(Ordering::SeqCst) {
        return refusal();
    }
    ws.on_upgrade(answer).into_response()
}

async fn answer(mut socket: WebSocket) {
    while let Some(Ok(Message::Text(raw))) = socket.recv().await {
        let frame: Value = serde_json::from_str(&raw).expect("client frame");
        if frame["op"] == "submit" {
            let end =
                json!({ "t": "event", "event": { "kind": "turnEnd", "status": "completed" } });
            let _ = socket.send(Message::Text(end.to_string().into())).await;
        }
    }
}

/// The token goes out in a header, never in the address. A refused one is reported as a sign-in problem,
/// and each turn after it asks the relay again.
#[tokio::test]
async fn each_upgrade_sends_the_token_in_a_header_and_a_refused_one_asks_for_a_sign_in() {
    let relay = Arc::new(Relay::default());
    let hosts = json!({ "hosts": [{
        "id": "host-1", "deviceName": "Mac", "online": true, "remoteControlEnabled": true
    }] });
    let app = Router::new()
        .route("/remote/hosts", get(move || async move { Json(hosts) }))
        .route("/remote/hosts/{host}/trpc/{name}", post(trpc))
        .route(
            "/remote/hosts/{host}/bayside/sessions/{session}",
            get(upgrade),
        )
        .with_state(Arc::clone(&relay));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let mut client = TestClient::start(AsideAcpConfig {
        aside_bin: PathBuf::from("nonexistent-aside-cli"),
        api_token: Some(TOKEN.to_owned()),
        api_url: format!("http://{addr}"),
        account: None,
        profile: None,
        host: None,
        caller_agent: "other".to_owned(),
        state_dir: dir.path().join("state"),
        models_config_path: dir.path().join("missing.toml"),
        aside_home: None,
    });
    let (created, _) = client.call("session/new", json!({ "cwd": "" })).await;
    let session = created["result"]["sessionId"].as_str().expect("session");
    let prompt = json!({ "sessionId": session, "prompt": [{ "type": "text", "text": "go" }] });

    let (first, _) = client.call("session/prompt", prompt.clone()).await;
    relay.refuses.store(true, Ordering::SeqCst);
    let (refused, _) = client.call("session/prompt", prompt.clone()).await;
    let (again, _) = client.call("session/prompt", prompt.clone()).await;
    relay.refuses.store(false, Ordering::SeqCst);
    let (last, _) = client.call("session/prompt", prompt).await;

    for refused in [refused, again] {
        assert_eq!(refused["error"]["code"], ERR_AUTH_REQUIRED, "{refused}");
        let kind = &refused["error"]["data"]["kind"];
        assert_eq!(kind, "auth_required", "{refused}");
        assert!(!refused.to_string().contains(TOKEN), "{refused}");
    }
    for ran in [first, last] {
        assert_eq!(ran["result"]["stopReason"], "end_turn", "{ran}");
    }
    let address = "/remote/hosts/host-1/bayside/sessions/ses_auth".to_owned();
    let expected = (address, Some(format!("Bearer {TOKEN}")));
    assert_eq!(*relay.upgrades.lock().await, vec![expected; 4]);
    client.shutdown().await;
    server.abort();
}
