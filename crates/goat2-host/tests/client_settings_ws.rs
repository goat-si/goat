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
    assert_eq!(got["value"]["mainBotModelChosenByPerson"], false);
    assert!(got["value"].get("onboardingCompletedAt").is_none());
    assert!(got["value"].get("defaultModelSelection").is_none());
    let patch = json!({"onboardingCompletedAt":"2026-12-05T00:00:00Z","defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}});
    send(
        &mut a,
        json!({"type":"client_settings_update","reqId":"s","clientRequestId":"s","patch":patch}),
    )
    .await;
    let saved = until(&mut a, |f| f["reqId"] == "s").await;
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(
        saved["value"]["onboardingCompletedAt"],
        "2026-12-05T00:00:00Z"
    );
    assert_eq!(
        saved["value"]["defaultModelSelection"],
        patch["defaultModelSelection"]
    );
    send(&mut a, json!({"type":"client_settings_update","reqId":"bad","clientRequestId":"bad","patch":{"onboardingCompletedAt":"now"}})).await;
    let bad = until(&mut a, |f| f["reqId"] == "bad").await;
    assert_eq!(bad["ok"], false, "{bad}");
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

#[tokio::test]
async fn client_settings_refuse_corrupt_file_at_host_boundary() {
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
    let file = dir.path().join("settings/client.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "broken").unwrap();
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
    assert_eq!(got["ok"], false, "{got}");
    send(&mut a, json!({"type":"client_settings_update","reqId":"u","clientRequestId":"u","patch":{"onboardingCompletedAt":"2026-12-05T00:00:00Z"}})).await;
    let reply = until(&mut a, |f| f["reqId"] == "u").await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "broken");
}

#[test]
fn client_settings_commands_are_local_only() {
    for frame in [
        json!({"type":"client_settings_get","reqId":"g","clientRequestId":"g"}),
        json!({"type":"client_settings_update","reqId":"u","clientRequestId":"u","patch":{}}),
    ] {
        let frame = serde_json::from_value(frame).unwrap();
        assert!(!goat2_host::ws::phone::phone_frame_allowed(&frame));
    }
}

#[tokio::test]
async fn retry_of_old_request_never_overwrites_newer_settings() {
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
    let first = json!({"onboardingCompletedAt":"2026-12-05T00:00:00Z"});
    send(
        &mut a,
        json!({"type":"client_settings_update","reqId":"a","clientRequestId":"old","patch":first}),
    )
    .await;
    assert_eq!(until(&mut a, |f| f["reqId"] == "a").await["ok"], true);
    send(&mut b, json!({"type":"client_settings_update","reqId":"b","clientRequestId":"new","patch":{"onboardingCompletedAt":"2026-12-06T00:00:00Z"}})).await;
    assert_eq!(until(&mut b, |f| f["reqId"] == "b").await["ok"], true);
    send(&mut a, json!({"type":"client_settings_update","reqId":"retry","clientRequestId":"old","patch":first})).await;
    let retry = until(&mut a, |f| f["reqId"] == "retry").await;
    assert_eq!(retry["ok"], true, "{retry}");
    assert_eq!(
        retry["value"]["onboardingCompletedAt"],
        "2026-12-06T00:00:00Z"
    );
    let disk: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("settings/client.json")).unwrap())
            .unwrap();
    assert_eq!(
        disk["settings"]["onboardingCompletedAt"],
        "2026-12-06T00:00:00Z"
    );
    send(&mut a, json!({"type":"client_settings_update","reqId":"conflict","clientRequestId":"old","patch":{"onboardingCompletedAt":"2026-12-07T00:00:00Z"}})).await;
    let conflict = until(&mut a, |f| f["reqId"] == "conflict").await;
    assert_eq!(conflict["ok"], false, "{conflict}");

    drop(a);
    drop(b);
    running.shutdown().await;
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
    let restarted = goat2_host::server::start_with_engine(
        cfg,
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let url = format!("{}?token=ui-secret", restarted.ready.ws_url);
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    send(&mut ws, json!({"type":"client_settings_update","reqId":"after-restart","clientRequestId":"old","patch":first})).await;
    let replay = until(&mut ws, |f| f["reqId"] == "after-restart").await;
    assert_eq!(replay["ok"], true, "{replay}");
    let path = dir.path().join("settings/client.json");
    let disk: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        disk["settings"]["onboardingCompletedAt"],
        "2026-12-06T00:00:00Z"
    );
    std::fs::remove_file(path).unwrap();
    send(&mut ws, json!({"type":"client_settings_update","reqId":"missing","clientRequestId":"old","patch":first})).await;
    assert_eq!(
        until(&mut ws, |f| f["reqId"] == "missing").await["ok"],
        false
    );
    drop(ws);
    restarted.shutdown().await;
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
    let restarted = goat2_host::server::start_with_engine(
        cfg,
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap();
    let url = format!("{}?token=ui-secret", restarted.ready.ws_url);
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    send(&mut ws, json!({"type":"client_settings_get","reqId":"missing-get-after-restart","clientRequestId":"missing-get-after-restart"})).await;
    let got = until(&mut ws, |f| f["reqId"] == "missing-get-after-restart").await;
    assert_eq!(got["ok"], false, "{got}");
    send(&mut ws, json!({"type":"client_settings_update","reqId":"missing-after-restart","clientRequestId":"old","patch":first})).await;
    let reply = until(&mut ws, |f| f["reqId"] == "missing-after-restart").await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(!dir.path().join("settings/client.json").exists());
}

#[tokio::test]
async fn identical_update_refuses_deleted_or_corrupted_settings_file() {
    for corrupt in [false, true] {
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
        let patch = json!({"onboardingCompletedAt":"2026-12-05T00:00:00Z"});
        send(&mut ws, json!({"type":"client_settings_update","reqId":"first","clientRequestId":"same","patch":patch})).await;
        assert_eq!(until(&mut ws, |f| f["reqId"] == "first").await["ok"], true);
        let path = dir.path().join("settings/client.json");
        if corrupt {
            std::fs::write(&path, "broken").unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
        send(&mut ws, json!({"type":"client_settings_get","reqId":"damaged-get","clientRequestId":"damaged-get"})).await;
        let got = until(&mut ws, |f| f["reqId"] == "damaged-get").await;
        assert_eq!(got["ok"], false, "damaged file GET: {got}");
        send(&mut ws, json!({"type":"client_settings_update","reqId":"retry","clientRequestId":"same","patch":patch})).await;
        let retry = until(&mut ws, |f| f["reqId"] == "retry").await;
        assert_eq!(retry["ok"], false, "{retry}");
        if corrupt {
            assert_eq!(std::fs::read_to_string(path).unwrap(), "broken");
        } else {
            assert!(!path.exists());
        }
    }
}
