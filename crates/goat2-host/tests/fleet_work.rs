//! R-E slice F: the fleet feed carries this machine's work counters (lane C's FleetMachineWork, R-C3), kept by the
//! host from card changes: zero once seeded, then a running thread counts as running for its provider instance.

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
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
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

#[tokio::test]
async fn the_fleet_feed_counts_a_running_thread_for_its_provider_instance() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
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
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_fleet","subId":"fleet"}).to_string(),
    ))
    .await
    .unwrap();
    // Seeded from the store: counts are known and zero (not absent = unknown).
    let first = until(&mut ws, |f| {
        f["type"] == "fleet" && f["snapshot"]["machines"][0]["work"].is_object()
    })
    .await;
    assert_eq!(
        first["snapshot"]["machines"][0]["work"],
        json!({"running":0,"attention":0,"agents":[]}),
        "{first}"
    );

    ws.send(Message::text(json!({
        "type":"start_thread","reqId":"r1","clientRequestId":"c1","kind":"user","title":"busy",
        "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":"/tmp","text":"work"
    }).to_string())).await.unwrap();
    let busy = until(&mut ws, |f| {
        f["type"] == "fleet" && f["snapshot"]["machines"][0]["work"]["running"] == 1
    })
    .await;
    let work = &busy["snapshot"]["machines"][0]["work"];
    assert_eq!(work["attention"], 0, "{busy}");
    assert_eq!(
        work["agents"],
        json!([{"instanceId":"codex","running":1,"attention":0}]),
        "{busy}"
    );
    // The frame is lane C's strict HostFrame.
    let parsed: goat2_contracts::HostFrame = serde_json::from_value(busy.clone()).unwrap();
    assert!(matches!(parsed, goat2_contracts::HostFrame::Fleet { .. }));
}
