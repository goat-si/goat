//! The disconnect routes against a scratch host. Every text is synthetic.

use std::sync::Arc;

use goat2_contracts::{
    GOOGLE_DISCONNECT_PREVIEW_PATH, GOOGLE_DISCONNECT_PURGE_PATH, LogEvent, ThreadId,
};
use goat2_host_core::core::{Host, HostOptions};
use goat2_host_core::engine::fake::{FakeEngine, FakeScript};
use goat2_host_core::stall::StallRecorder;
use goat2_host_core::store::{LaneAStore, ThreadStore};
use reqwest::StatusCode;
use serde_json::{Value, json};

use crate::api::WsHost;
use crate::google_disconnect_http::{phone_router, router};
use crate::http_guard::{HttpGuard, HttpGuardConfig};

const CANARY: &str = "SYNTHETIC-CANARY-dinner";

/// A host with one conversation that used Gmail.
fn host(dir: &std::path::Path) -> (Host, Arc<dyn ThreadStore>) {
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir).unwrap().0);
    let thread = ThreadId::new("mail");
    store
        .create(&thread, goat2_host_core::test_store::created())
        .unwrap();
    let row: LogEvent = serde_json::from_value(json!({"type": "item.completed", "runId": "r1",
        "item": {"id": "tool", "threadId": "mail", "ordinal": 1, "status": "completed",
            "updatedAt": "2026-12-23T00:00:00Z", "type": "dynamic_tool",
            "toolName": "gmail_goat.search", "input": {}}}))
    .unwrap();
    let answer: LogEvent = serde_json::from_value(json!({"type": "item.completed", "runId": "r1",
        "item": {"id": "answer", "threadId": "mail", "ordinal": 2, "status": "completed",
            "updatedAt": "2026-12-23T00:00:00Z", "type": "assistant_message", "messageId": "m",
            "streaming": false, "text": CANARY}}))
    .unwrap();
    store.append(&thread, vec![row, answer]).unwrap();
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
        store.clone(),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    (host, store)
}

async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

async fn post(app: &str, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut request = reqwest::Client::new()
        .post(format!("{app}{path}"))
        .json(&body);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    (status, response.json().await.unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_explicit_confirmation_removes_anything() {
    let dir = tempfile::tempdir().unwrap();
    let (host, store) = host(dir.path());
    let ws: Arc<dyn WsHost> = Arc::new(host.clone());
    let guard = HttpGuard::new(HttpGuardConfig::for_server(None));
    let local = serve(router(ws.clone(), "ui-token".into(), guard)).await;
    let phone = serve(phone_router(ws)).await;
    let text = || {
        let lines = store.read_after(&ThreadId::new("mail"), 0).unwrap();
        lines
            .iter()
            .map(|line| serde_json::to_string(line).unwrap())
            .collect::<String>()
    };
    let before = text();
    let gmail = json!({"connectorId": "gmail"});

    for (token, body) in [
        (None, json!({"connectorId": "gmail", "confirmPurge": true})),
        (
            Some("wrong"),
            json!({"connectorId": "gmail", "confirmPurge": true}),
        ),
    ] {
        let (status, _) = post(&local, GOOGLE_DISCONNECT_PURGE_PATH, token, body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    for (app, token) in [(&local, Some("ui-token")), (&phone, None)] {
        for body in [
            gmail.clone(),
            json!({"connectorId": "gmail", "confirmPurge": false}),
            json!({"connectorId": "gmail", "confirmPurge": "true"}),
            json!({"connectorId": "gmail", "confirmPurge": true, "extra": 1}),
            json!({"connectorId": "github", "confirmPurge": true}),
        ] {
            let (status, answer) =
                post(app, GOOGLE_DISCONNECT_PURGE_PATH, token, body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        }
        let other = format!("{GOOGLE_DISCONNECT_PURGE_PATH}?machine=another-machine");
        let confirmed = json!({"connectorId": "gmail", "confirmPurge": true});
        let (status, answer) = post(app, &other, token, confirmed).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");

        let (status, preview) =
            post(app, GOOGLE_DISCONNECT_PREVIEW_PATH, token, gmail.clone()).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["affectedThreads"], 1);
        assert_eq!(preview["irreversible"], true);
        assert!(
            !preview["nonAutomaticLocations"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(!preview.to_string().contains(CANARY));
    }
    assert_eq!(text(), before);

    let confirmed = json!({"connectorId": "gmail", "confirmPurge": true});
    let (status, result) = post(&phone, GOOGLE_DISCONNECT_PURGE_PATH, None, confirmed).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["purgedThreads"], 1);
    assert!(!text().contains(CANARY));
    host.shutdown().await;
}
