//! goat-si/goat#4257 through the real server: the provider order is a host setting the local UI saves with
//! update_settings; it is stored in settings.json and broadcast on subscribe_settings, and a malformed list (a repeat,
//! a bad id, null, more than 128) is refused without changing it.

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
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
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

async fn send(ws: &mut Ws, frame: Value) {
    ws.send(Message::text(frame.to_string())).await.unwrap();
}

#[tokio::test]
async fn provider_order_saves_broadcasts_and_refuses_bad_lists() {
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
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();

    send(
        &mut ws,
        json!({"type": "subscribe_settings", "subId": "s1"}),
    )
    .await;
    let initial = until(&mut ws, |f| f["type"] == "settings").await;
    assert_eq!(initial["settings"]["providerOrder"], json!([]));

    let order = json!(["omo", "pi", "claudeAgent-2", "codex"]);
    send(
        &mut ws,
        json!({"type": "update_settings", "reqId": "r-order", "clientRequestId": "c-order", "providerOrder": order}),
    )
    .await;
    let saved = until(&mut ws, |f| f["reqId"] == "r-order").await;
    assert_eq!(saved["ok"], true, "{saved}");
    let broadcast = until(&mut ws, |f| f["type"] == "settings").await;
    assert_eq!(broadcast["settings"]["providerOrder"], order);
    let on_disk = || -> Value {
        serde_json::from_slice(&std::fs::read(dir.path().join("settings.json")).unwrap()).unwrap()
    };
    assert_eq!(on_disk()["settings"]["providerOrder"], order);

    for (idx, bad) in [
        json!(["omo", "omo"]),
        json!(["../etc"]),
        json!(null),
        json!((0..129).map(|i| format!("p{i}")).collect::<Vec<_>>()),
    ]
    .into_iter()
    .enumerate()
    {
        send(
            &mut ws,
            json!({"type": "update_settings", "reqId": format!("r-bad-{idx}"), "clientRequestId": format!("c-bad-{idx}"), "providerOrder": bad}),
        )
        .await;
        let refused = next_frame(&mut ws).await;
        assert_ne!(refused["type"], "settings", "{refused}");
        assert_ne!(refused["ok"], true, "{refused}");
    }
    assert_eq!(on_disk()["settings"]["providerOrder"], order);
}
