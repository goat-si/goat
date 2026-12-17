//! C5-32 snooze settings (and C5-35 keep-awake) through the real host (review P2 on 6d20e8a7108): update_settings applies
//! the snooze presets and the two usage-limit flags, the settings feed carries them, an omitted
//! field keeps its value, an empty list stays empty, everything survives reopening the data
//! folder, and a stored day from a newer build reads back and survives an unrelated update.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn start(dir: &Path) -> (goat2_host::server::Running, Ws) {
    let cfg = HostConfig {
        data_dir: dir.to_path_buf(),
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
    // After a stop, connection tasks wind down once the client closed and take the store lock
    // with them (as end_to_end.rs restarts): retry a bounded while.
    let started = std::time::Instant::now();
    let running = loop {
        match goat2_host::server::start_with_engine(
            cfg.clone(),
            Some(Arc::new(FakeEngine::new(FakeScript::default()))),
        )
        .await
        {
            Ok(running) => break running,
            Err(goat2_host::server::StartError::AlreadyRunning { .. })
                if started.elapsed() < Duration::from_secs(30) =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(err) => panic!("{err}"),
        }
    };
    let (ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    (running, ws)
}

async fn until(ws: &mut Ws, pred: impl Fn(&Value) -> bool) -> Value {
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

async fn subscribe(ws: &mut Ws, sub: &str) -> Value {
    ws.send(Message::text(
        json!({"type":"subscribe_settings","subId":sub}).to_string(),
    ))
    .await
    .unwrap();
    until(ws, |f| f["type"] == "settings" && f["subId"] == sub).await["settings"].clone()
}

/// Sends one update, expects ok, and returns the settings frame that follows it.
async fn update(ws: &mut Ws, sub: &str, req: &str, fields: Value) -> Value {
    let mut frame = json!({"type":"update_settings","reqId":req,"clientRequestId":req});
    for (k, v) in fields.as_object().unwrap() {
        frame[k] = v.clone();
    }
    ws.send(Message::text(frame.to_string())).await.unwrap();
    let res = until(ws, |f| f["type"] == "command_result" && f["reqId"] == req).await;
    assert_eq!(res["ok"], true, "{res}");
    // The change is saved before it is published, so the next settings frame carries it.
    until(ws, |f| f["type"] == "settings" && f["subId"] == sub).await["settings"].clone()
}

async fn stop(running: goat2_host::server::Running, mut ws: Ws) {
    ws.close(None).await.unwrap();
    drop(ws);
    running.shutdown().await;
}

fn saved(dir: &Path) -> Value {
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
    assert_eq!(file["version"], 1, "{file}");
    file["settings"].clone()
}

#[tokio::test]
async fn snooze_settings_update_reach_the_feed_and_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let (running, mut ws) = start(dir.path()).await;

    // Defaults: v1's five presets, both usage-limit flags off.
    let first = subscribe(&mut ws, "set").await;
    assert_eq!(
        first["snoozePresets"],
        json!([
            {"kind":"after","minutes":60},
            {"kind":"after","minutes":180},
            {"kind":"at","day":"today","time":"18:00"},
            {"kind":"at","day":"tomorrow","time":"09:00"},
            {"kind":"at","day":"monday","time":"09:00"}
        ]),
        "{first}"
    );
    assert_eq!(first["defaultExecutionMachine"], "last");
    assert_eq!(first["snoozeLimitedThreads"], false, "{first}");
    assert_eq!(first["autoResumeLimitedThreads"], false, "{first}");
    // C5-35: v1's default keeps the machine awake.
    assert_eq!(first["keepAwakeWhileAgentsWork"], true, "{first}");

    // All three fields at once.
    let mine = json!([
        {"kind":"after","minutes":43200},
        {"kind":"at","day":"friday","time":"23:59"}
    ]);
    let changed = update(
        &mut ws,
        "set",
        "u1",
        json!({"snoozePresets":mine,"snoozeLimitedThreads":true,"autoResumeLimitedThreads":true,
            "keepAwakeWhileAgentsWork":false,"defaultExecutionMachine":"desk-2"}),
    )
    .await;
    assert_eq!(changed["defaultExecutionMachine"], "desk-2");
    assert_eq!(changed["snoozePresets"], mine, "{changed}");
    assert_eq!(changed["snoozeLimitedThreads"], true, "{changed}");
    assert_eq!(changed["autoResumeLimitedThreads"], true, "{changed}");
    assert_eq!(changed["keepAwakeWhileAgentsWork"], false, "{changed}");

    // Omitted fields keep their values: only one flag changes.
    let one = update(&mut ws, "set", "u2", json!({"snoozeLimitedThreads":false})).await;
    assert_eq!(one["snoozePresets"], mine, "{one}");
    assert_eq!(one["snoozeLimitedThreads"], false, "{one}");
    assert_eq!(one["autoResumeLimitedThreads"], true, "{one}");

    // An update that names none of the snooze fields leaves all three alone.
    let other = update(&mut ws, "set", "u3", json!({"goatBotAlerts":"off"})).await;
    assert_eq!(other["snoozePresets"], mine, "{other}");
    assert_eq!(other["autoResumeLimitedThreads"], true, "{other}");

    stop(running, ws).await;

    // Reopening reads the saved values back.
    let (running, mut ws) = start(dir.path()).await;
    let reopened = subscribe(&mut ws, "again").await;
    assert_eq!(reopened["defaultExecutionMachine"], "desk-2");
    assert_eq!(reopened["snoozePresets"], mine, "{reopened}");
    assert_eq!(reopened["snoozeLimitedThreads"], false, "{reopened}");
    assert_eq!(reopened["autoResumeLimitedThreads"], true, "{reopened}");
    assert_eq!(reopened["keepAwakeWhileAgentsWork"], false, "{reopened}");

    // An empty list is kept empty (v1 allows it), never replaced by the defaults.
    let empty = update(&mut ws, "again", "u4", json!({"snoozePresets":[]})).await;
    assert_eq!(empty["snoozePresets"], json!([]), "{empty}");
    stop(running, ws).await;
    assert_eq!(saved(dir.path())["snoozePresets"], json!([]));
    let (running, mut ws) = start(dir.path()).await;
    let reopened = subscribe(&mut ws, "third").await;
    assert_eq!(reopened["defaultExecutionMachine"], "desk-2");
    assert_eq!(reopened["snoozePresets"], json!([]), "{reopened}");
    stop(running, ws).await;
}

#[tokio::test]
async fn a_stored_day_from_a_newer_build_reads_back_and_survives_another_update() {
    let dir = tempfile::tempdir().unwrap();
    let (running, mut ws) = start(dir.path()).await;
    subscribe(&mut ws, "set").await;
    update(&mut ws, "set", "u1", json!({"snoozeLimitedThreads":true})).await;
    stop(running, ws).await;

    // A newer build stored a day this build does not know.
    let newer = json!([
        {"kind":"at","day":"next_holiday","time":"10:00"},
        {"kind":"after","minutes":30}
    ]);
    let mut file: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("settings.json")).unwrap())
            .unwrap();
    file["settings"]["snoozePresets"] = newer.clone();
    std::fs::write(
        dir.path().join("settings.json"),
        serde_json::to_vec_pretty(&file).unwrap(),
    )
    .unwrap();

    let (running, mut ws) = start(dir.path()).await;
    let read = subscribe(&mut ws, "set").await;
    assert_eq!(read["snoozePresets"], newer, "{read}");
    assert_eq!(read["snoozeLimitedThreads"], true, "{read}");
    // An update that leaves the presets out keeps the unknown day, in the feed and on disk.
    let after = update(
        &mut ws,
        "set",
        "u2",
        json!({"autoResumeLimitedThreads":true}),
    )
    .await;
    assert_eq!(after["snoozePresets"], newer, "{after}");
    stop(running, ws).await;
    assert_eq!(saved(dir.path())["snoozePresets"], newer);
}

#[tokio::test]
async fn lazy_mcp_server_selection_is_applied_and_persisted() {
    let dir = tempfile::tempdir().unwrap();
    let (running, mut ws) = start(dir.path()).await;
    assert_eq!(
        subscribe(&mut ws, "lazy").await["mcpLazyStartServers"],
        json!([])
    );
    let changed = update(
        &mut ws,
        "lazy",
        "lazy-1",
        json!({"mcpLazyStartServers": ["files", "search"]}),
    )
    .await;
    assert_eq!(changed["mcpLazyStartServers"], json!(["files", "search"]));
    assert_eq!(
        saved(dir.path())["mcpLazyStartServers"],
        json!(["files", "search"])
    );
    let changed = update(
        &mut ws,
        "lazy",
        "lazy-2",
        json!({"mcpLazyStartServers": []}),
    )
    .await;
    assert_eq!(changed["mcpLazyStartServers"], json!([]));
    stop(running, ws).await;
}
