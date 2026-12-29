//! A sign-in this machine runs changes state (here an MCP server sign-out through the local UI
//! route): every local UI socket hears `sign_in_changed` at once, so an open Settings page
//! re-reads the status without polling or a reload. The frame carries no server or token data.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next_frame(ws: &mut Ws) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(15), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

async fn until(ws: &mut Ws, pred: impl Fn(&Value) -> bool) -> Value {
    loop {
        let frame = next_frame(ws).await;
        if pred(&frame) {
            return frame;
        }
    }
}

#[tokio::test]
async fn an_mcp_sign_out_is_pushed_to_every_local_window_as_sign_in_changed() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(
        cfg,
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let url = format!("{}?token=ui-secret", running.ready.ws_url);
    let (mut a, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let (mut b, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    // Both sockets are up (each answers host_status) before the change happens.
    for ws in [&mut a, &mut b] {
        ws.send(Message::text(
            json!({"type": "subscribe_host_status", "subId": "hs"}).to_string(),
        ))
        .await
        .unwrap();
        until(ws, |f| f["type"] == "host_status").await;
    }

    let http = running
        .ready
        .ws_url
        .replacen("ws://", "http://", 1)
        .split("/ws")
        .next()
        .unwrap()
        .to_owned();
    let resp = reqwest::Client::new()
        .post(format!("{http}/api/mcp/oauth/revoke"))
        .bearer_auth("ui-secret")
        .json(&json!({"server": "linear"}))
        .send()
        .await
        .unwrap();
    assert!(
        resp.status().is_success(),
        "revoke answered {}",
        resp.status()
    );

    for ws in [&mut a, &mut b] {
        let pushed = until(ws, |f| f["type"] == "sign_in_changed").await;
        assert_eq!(
            pushed,
            json!({"type": "sign_in_changed", "kind": "mcpOAuth"})
        );
    }
}
