#![cfg(any(target_os = "linux", target_vendor = "apple"))]
use futures_util::{SinkExt, StreamExt};
use goat2_host::{
    config::{EngineChoice, HostConfig},
    engine::fake::{FakeEngine, FakeScript},
};
use goat2_host_testkit as _;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn storage_measurement_requires_auth_and_uses_live_host() {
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
    std::fs::create_dir_all(dir.path().join("threads/fixture/blobs")).unwrap();
    std::fs::write(dir.path().join("threads/fixture/blobs/item"), b"12345").unwrap();
    assert!(
        tokio_tungstenite::connect_async(&running.ready.ws_url)
            .await
            .is_err()
    );
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_host_status","subId":"storage"}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["type"] == "host_status" {
                assert_eq!(v["storageMeasure"], true, "{v}");
                break;
            }
        }
    }
    ws.send(Message::text(
        json!({"type":"measure_storage","reqId":"r","clientRequestId":"c"}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["reqId"] == "r" {
                assert_eq!(v["ok"], true, "{v}");
                let m = &v["value"]["storageMeasurement"];
                assert_eq!(m["status"], "complete");
                assert_eq!(m["categories"]["assets"], 5);
                assert_eq!(m["threads"]["fixture"], 5);
                assert!(m["recoverableBytes"].is_null());
                break;
            }
        }
    }
    running.shutdown().await;
}
