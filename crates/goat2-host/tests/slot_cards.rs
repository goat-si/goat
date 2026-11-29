//! Lane D, Part 1 demo criterion 2 through the real server with a fixed run cap
//! (GOAT2_MAX_RUNS). Its own test binary: the cap is set in this process's environment, which
//! no other test shares.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn next_json(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

async fn until(
    ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    pred: impl Fn(&Value) -> bool,
) -> (Value, Vec<Value>) {
    let mut seen = Vec::new();
    loop {
        let frame = next_json(ws).await;
        if pred(&frame) {
            return (frame, seen);
        }
        seen.push(frame);
    }
}

/// Lane D, Part 1 demo criterion 2 (owner: "a queued thread must always read as waiting"): more
/// threads start at once than runs may run; on the cards stream, merged per thread by cardSeq as
/// the app does, the one waiting for a slot reads queued while the others run. Cards are
/// published outside the store lock, so they can arrive out of cardSeq order across threads;
/// repeated rounds catch a subscription that drops one.
#[tokio::test]
async fn a_thread_waiting_for_a_run_slot_reads_queued_on_the_cards_stream() {
    // SAFETY: the only test in this binary; set before the server reads it.
    unsafe { std::env::set_var("GOAT2_MAX_RUNS", "4") };
    const ROUNDS: usize = 15;
    const THREADS: usize = 5; // one more than GOAT2_MAX_RUNS
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: true,
        turn_ms: 400,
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
        json!({"type":"subscribe_cards","subId":"cards"}).to_string(),
    ))
    .await
    .unwrap();
    until(&mut ws, |f| f["type"] == "cards_caught_up").await;
    // thread id -> (cardSeq, status), merged like apps/web/src/host/store.ts.
    let mut cards: std::collections::HashMap<String, (u64, String)> = Default::default();
    fn merge(cards: &mut std::collections::HashMap<String, (u64, String)>, f: &Value) {
        if f["type"] == "card_changed" {
            let id = f["card"]["id"].as_str().unwrap().to_owned();
            let seq = f["card"]["cardSeq"].as_u64().unwrap();
            let status = f["card"]["status"].as_str().unwrap().to_owned();
            let entry = cards.entry(id).or_insert((0, String::new()));
            if seq >= entry.0 {
                *entry = (seq, status);
            }
        }
    }
    for round in 0..ROUNDS {
        for i in 0..THREADS {
            ws.send(Message::text(json!({
                "type":"start_thread","reqId":format!("r{round}-{i}"),"clientRequestId":format!("c{round}-{i}"),
                "kind":"user","title":format!("slot {round}-{i}"),
                "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":"/tmp","text":"go"
            }).to_string())).await.unwrap();
        }
        let mut ids = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            assert!(
                tokio::time::Instant::now() < deadline,
                "round {round}: no 4 running + 1 queued; cards {:?}",
                ids.iter()
                    .map(|id: &String| cards.get(id).cloned())
                    .collect::<Vec<_>>()
            );
            let frame = next_json(&mut ws).await;
            if frame["type"] == "command_result" {
                assert_eq!(frame["ok"], true, "{frame}");
                ids.push(frame["value"]["threadId"].as_str().unwrap().to_owned());
                continue;
            }
            merge(&mut cards, &frame);
            if ids.len() < THREADS {
                continue;
            }
            let status = |s: &str| {
                ids.iter()
                    .filter(|id| cards.get(*id).is_some_and(|(_, st)| st == s))
                    .count()
            };
            if status("running") == THREADS - 1 && status("queued") == 1 {
                break;
            }
        }
        // Let every turn finish (auto_finish) before the next round.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !ids
            .iter()
            .all(|id| cards.get(id).is_some_and(|(_, st)| st == "idle"))
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "round {round}: turns did not finish"
            );
            let frame = next_json(&mut ws).await;
            merge(&mut cards, &frame);
        }
    }
    drop(running);
}
