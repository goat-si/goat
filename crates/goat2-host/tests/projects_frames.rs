//! The `projects` feed (C5-2c, lane P5-P) through the real server: `subscribe_projects` answers with the live
//! projects of `<dataDir>/projects.json` in stored order (deleted ones left out), and a second
//! subscription on another connection gets the same list.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn until(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    pred: impl Fn(&Value) -> bool,
) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if pred(&frame) {
                return frame;
            }
        }
    }
}

fn project(id: &str, root: &str, created: &str, deleted: Option<&str>) -> Value {
    json!({
        "id": id, "title": id, "workspaceRoot": root, "defaultModelSelection": null,
        "scripts": [], "createdAt": created, "updatedAt": created, "deletedAt": deleted
    })
}

#[tokio::test]
async fn subscribe_projects_sends_the_live_projects() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("projects.json"),
        json!({"version": 1, "projects": [
            project("p-old", "/repos/old", "2026-11-01T00:00:00.000Z", None),
            project("p-gone", "/repos/gone", "2026-11-02T00:00:00.000Z", Some("2026-11-28T00:00:00.000Z")),
            project("p-new", "/repos/new", "2026-11-03T00:00:00.000Z", None),
        ]})
        .to_string(),
    )
    .unwrap();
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
    let fake = FakeEngine::new(FakeScript::default());
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake)))
        .await
        .unwrap();
    let url = format!("{}?token=ui-secret", running.ready.ws_url);
    for sub in ["a", "b"] {
        let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        ws.send(Message::text(
            json!({"type": "subscribe_projects", "subId": sub}).to_string(),
        ))
        .await
        .unwrap();
        let frame = until(&mut ws, |f| f["subId"] == sub).await;
        assert_eq!(frame["type"], "projects", "{frame}");
        let ids: Vec<_> = frame["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids, vec!["p-old", "p-new"], "{frame}");
    }
}
