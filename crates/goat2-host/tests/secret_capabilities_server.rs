//! What a started host says about secrets. The flags come from the services that the start path installs, so this runs
//! the real start.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn a_started_host_announces_sealed_answers_checks_and_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-token".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    })
    .await
    .unwrap();
    let url = format!("ws://127.0.0.1:{}/ws?token=ui-token", running.ready.port);
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let subscribe = json!({"type": "subscribe_host_status", "subId": "s"});
    ws.send(Message::text(subscribe.to_string())).await.unwrap();
    let status = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let Message::Text(text) = ws.next().await.unwrap().unwrap() else {
                continue;
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "host_status" {
                return frame;
            }
        }
    })
    .await
    .unwrap();
    for flag in ["secretIntake", "machineCheck", "secretProviders"] {
        assert_eq!(status[flag], true, "{flag}");
    }
    running.shutdown().await;
}
