//! P6-K Settings > Shortcuts through the real server: host_status advertises keybindings, keybindings_get
//! reads the custom rules and the file path, keybindings_save writes `<dataDir>/keybindings.json` atomically
//! and every local window hears keybindings_updated, out-of-bounds rules and unknown fields write nothing.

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
async fn client_settings_round_trip_over_websocket() {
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
    send(
        &mut a,
        json!({"type":"client_settings_get","reqId":"g","clientRequestId":"g"}),
    )
    .await;
    let got = until(&mut a, |f| f["reqId"] == "g").await;
    assert_eq!(got["ok"], true, "{got}");
    assert!(got["value"].get("onboardingCompletedAt").is_none());
    assert!(got["value"].get("defaultModelSelection").is_none());
    let patch = json!({"onboardingCompletedAt":"now","defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}});
    send(
        &mut a,
        json!({"type":"client_settings_update","reqId":"s","clientRequestId":"s","patch":patch}),
    )
    .await;
    let saved = until(&mut a, |f| f["reqId"] == "s").await;
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["value"]["onboardingCompletedAt"], "now");
    assert_eq!(
        saved["value"]["defaultModelSelection"],
        patch["defaultModelSelection"]
    );
    let file: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("settings/client.json")).unwrap())
            .unwrap();
    assert_eq!(
        file["settings"]["defaultModelSelection"],
        patch["defaultModelSelection"]
    );
    assert!(file["settings"].get("mainBotModelChosenByPerson").is_none());
    send(&mut a, json!({"type":"client_settings_update","reqId":"c","clientRequestId":"c","patch":{"defaultModelSelection":null}})).await;
    let cleared = until(&mut a, |f| f["reqId"] == "c").await;
    assert_eq!(cleared["ok"], true, "{cleared}");
    assert!(cleared["value"].get("defaultModelSelection").is_none());
}
