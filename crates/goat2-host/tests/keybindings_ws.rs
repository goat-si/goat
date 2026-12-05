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
async fn keybindings_are_read_saved_to_the_data_dir_file_and_pushed_to_every_window() {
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
    let file = dir.path().join("keybindings.json");

    send(
        &mut a,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let status = until(&mut a, |f| f["type"] == "host_status").await;
    assert_eq!(status["keybindings"], true, "{status}");
    assert_eq!(status["routineMissed"], true, "{status}");

    // Nothing saved yet: no rules, and the path Settings > Shortcuts shows.
    send(
        &mut a,
        json!({"type": "keybindings_get", "reqId": "g1", "clientRequestId": "c1"}),
    )
    .await;
    let got = until(&mut a, |f| f["reqId"] == "g1").await;
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(got["value"]["keybindings"], json!([]));
    assert_eq!(
        got["value"]["keybindingsConfigPath"],
        file.to_string_lossy().as_ref()
    );
    assert!(!file.exists());

    // Window A rebinds; the file holds the rules and window B hears them.
    let rules = json!([
        {"command": "sidebar.toggle", "key": "mod+shift+l"},
        {"command": "commandPalette.toggle", "key": "mod+k", "when": "!terminalFocus"}
    ]);
    send(
        &mut a,
        json!({"type": "keybindings_save", "reqId": "s1", "clientRequestId": "c2", "rules": rules}),
    )
    .await;
    let saved = until(&mut a, |f| f["reqId"] == "s1").await;
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["value"]["keybindings"], rules);
    assert_eq!(
        saved["value"]["keybindingsConfigPath"],
        file.to_string_lossy().as_ref()
    );
    let on_disk: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(on_disk, json!({"version": 1, "bindings": rules}));
    let pushed = until(&mut b, |f| f["type"] == "keybindings_updated").await;
    assert_eq!(pushed["rules"], rules);
    let pushed_a = until(&mut a, |f| f["type"] == "keybindings_updated").await;
    assert_eq!(pushed_a["rules"], rules);

    // Window B reads the same rules.
    send(
        &mut b,
        json!({"type": "keybindings_get", "reqId": "g2", "clientRequestId": "c3"}),
    )
    .await;
    let got_b = until(&mut b, |f| f["reqId"] == "g2").await;
    assert_eq!(got_b["value"]["keybindings"], rules);

    // ifAbsent (a browser profile moving its old shortcuts) never overwrites a file that exists.
    send(&mut b, json!({"type": "keybindings_save", "reqId": "s1b", "clientRequestId": "c2b", "ifAbsent": true,
        "rules": [{"command": "diff.toggle", "key": "mod+shift+y"}]})).await;
    let kept = until(&mut b, |f| f["reqId"] == "s1b").await;
    assert_eq!(kept["ok"], true, "{kept}");
    assert_eq!(kept["value"]["keybindings"], rules);
    let unchanged: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(unchanged, on_disk);

    // A blank key is refused and nothing changes on disk.
    send(
        &mut a,
        json!({"type": "keybindings_save", "reqId": "s2", "clientRequestId": "c4",
        "rules": [{"command": "sidebar.toggle", "key": " "}]}),
    )
    .await;
    let refused = until(&mut a, |f| f["reqId"] == "s2").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["reason"], "invalid_params");
    let still: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(still, on_disk);

    // A frame with a field the contract does not know is malformed and changes nothing.
    send(
        &mut a,
        json!({"type": "keybindings_save", "reqId": "s3", "clientRequestId": "c5",
        "rules": [], "note": "unknown"}),
    )
    .await;
    let bad = until(&mut a, |f| f["type"] == "error").await;
    assert_eq!(bad["code"], "bad_frame", "{bad}");
    let still: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(still, on_disk);

    // Clearing every custom rule saves an empty list.
    send(
        &mut b,
        json!({"type": "keybindings_save", "reqId": "s4", "clientRequestId": "c6", "rules": []}),
    )
    .await;
    let cleared = until(&mut b, |f| f["reqId"] == "s4").await;
    assert_eq!(cleared["value"]["keybindings"], json!([]));
    let empty: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(empty, json!({"version": 1, "bindings": []}));
}
