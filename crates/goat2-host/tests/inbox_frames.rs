//! Step 3h-2 frames through the real server before lanes E and P2-E implement them: the three
//! feeds answer not_available with their subId, update_settings and answer_secret_request answer
//! a not_available command_result, and a secret answer never appears in any frame (refused
//! before the dedupe cache, generic bad_frame when malformed).

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const SENTINEL: &str = "SENTINEL-3h2-do-not-echo";

async fn next_text(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
) -> String {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            return text.to_string();
        }
    }
}

/// Frames until one matches; every frame text is kept for the sentinel check.
async fn until(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    all: &mut Vec<String>,
    pred: impl Fn(&Value) -> bool,
) -> Value {
    loop {
        let text = next_text(ws).await;
        all.push(text.clone());
        let frame: Value = serde_json::from_str(&text).unwrap();
        if pred(&frame) {
            return frame;
        }
    }
}

#[tokio::test]
async fn inbox_frames_are_refused_until_implemented_and_never_echo_a_secret() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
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
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake)))
        .await
        .unwrap();
    let ready = running.ready.clone();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}?token=ui-secret", ready.ws_url))
        .await
        .unwrap();
    let mut all = Vec::new();

    for (frame, sub) in [
        (json!({"type":"subscribe_fleet","subId":"fleet"}), "fleet"),
        (json!({"type":"subscribe_inbox","subId":"inbox"}), "inbox"),
        (
            json!({"type":"subscribe_attention","subId":"att","afterSequence":3}),
            "att",
        ),
    ] {
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let err = until(&mut ws, &mut all, |f| {
            f["type"] == "error" && f["subId"] == sub
        })
        .await;
        assert_eq!(err["code"], "not_available", "{err}");
    }

    // Lane E's host status feed: the whole value at once (no fixed run cap on the real host).
    ws.send(Message::text(
        json!({"type":"subscribe_host_status","subId":"host"}).to_string(),
    ))
    .await
    .unwrap();
    let status = until(&mut ws, &mut all, |f| {
        f["type"] == "host_status" && f["subId"] == "host"
    })
    .await;
    assert!(status["pressure"]["level"].is_string(), "{status}");
    assert!(status["disk"]["totalBytes"].as_u64().is_some(), "{status}");
    assert!(status["admission"]["maxRuns"].is_null(), "{status}");
    assert_eq!(status["admission"]["running"], 0, "{status}");

    // Host settings are served (lane E): the default at once, a change pushed after it.
    ws.send(Message::text(
        json!({"type":"subscribe_settings","subId":"set"}).to_string(),
    ))
    .await
    .unwrap();
    let first = until(&mut ws, &mut all, |f| {
        f["type"] == "settings" && f["subId"] == "set"
    })
    .await;
    assert_eq!(first["settings"]["goatBotAlerts"], "needs_you", "{first}");
    ws.send(Message::text(
        json!({"type":"update_settings","reqId":"u1","clientRequestId":"cu1","goatBotAlerts":"off"})
            .to_string(),
    ))
    .await
    .unwrap();
    let res = until(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "u1"
    })
    .await;
    assert_eq!(res["ok"], true, "{res}");
    let changed = until(&mut ws, &mut all, |f| {
        f["type"] == "settings" && f["subId"] == "set" && f["settings"]["goatBotAlerts"] == "off"
    })
    .await;
    assert_eq!(changed["settings"]["goatBotAlerts"], "off");
    let saved = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    assert!(saved.contains("\"off\""), "{saved}");

    // A real answer, twice with the same clientRequestId: refused both times, so nothing was
    // cached under that id (a cached reply would come back deduped).
    for req in ["a1", "a2"] {
        ws.send(Message::text(
            json!({"type":"answer_secret_request","reqId":req,"clientRequestId":"ca","threadId":"t1",
                "requestId":"rq1","answer":{"type":"save","secret":SENTINEL}})
            .to_string(),
        ))
        .await
        .unwrap();
        let res = until(&mut ws, &mut all, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["reason"], "not_available", "{res}");
        assert!(
            res.get("value").is_none_or(|v| v.get("deduped").is_none()),
            "{res}"
        );
    }
    // Malformed: the answer type is wrong, and the sentinel sits in a field serde rejects.
    ws.send(Message::text(
        json!({"type":"answer_secret_request","reqId":"a3","clientRequestId":"cb","threadId":"t1",
            "requestId":"rq1","answer":{"type":"save","secret":SENTINEL,"extra":SENTINEL}})
        .to_string(),
    ))
    .await
    .unwrap();
    let bad = until(&mut ws, &mut all, |f| {
        f["type"] == "error" && f["code"] == "bad_frame"
    })
    .await;
    assert_eq!(
        bad["message"], "not a valid answer_secret_request frame",
        "{bad}"
    );

    for text in &all {
        assert!(
            !text.contains(SENTINEL),
            "a frame echoed the secret: {text}"
        );
    }
}
