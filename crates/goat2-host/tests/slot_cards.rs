//! Lane D, Part 1 demo criterion 2 through the real server with a fixed run cap
//! (GOAT2_MAX_RUNS). Its own test binary: the cap is set in this process's environment, which
//! no other test shares.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// A UI WebSocket client: frames in, and pongs out ([next_json]).
trait Client:
    StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + SinkExt<Message> + Unpin
{
}
impl<T> Client for T where
    T: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + SinkExt<Message>
        + Unpin
{
}

/// The next text frame. The host's heartbeat ping is answered with the pong the app sends
/// (apps/web/src/host/store.ts) and skipped: a run past the 30 s ping interval would otherwise
/// read it among the frames it asserts on, and a client silent for three intervals is dropped.
async fn next_json(ws: &mut impl Client) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "ping" {
                let pong = json!({"type": "pong", "at": frame["at"]}).to_string();
                let _ = ws.send(Message::text(pong)).await;
                continue;
            }
            return frame;
        }
    }
}

async fn until(ws: &mut impl Client, pred: impl Fn(&Value) -> bool) -> (Value, Vec<Value>) {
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
/// the app does, the one waiting for a slot reads queued while the others run, and the cap
/// really holds it back (exactly four engine turns). Cards published out of cardSeq order across
/// threads (16dccb5) are guarded by the ws unit tests
/// a_card_published_after_another_threads_newer_card_still_goes_out and
/// cards_seen_judges_each_thread_by_its_own_last_card; this test does not catch that bug.
#[tokio::test]
async fn a_thread_waiting_for_a_run_slot_reads_queued_on_the_cards_stream() {
    // SAFETY: the only test in this binary; set before the server reads it.
    unsafe { std::env::set_var("GOAT2_MAX_RUNS", "4") };
    const ROUNDS: usize = 15;
    const THREADS: usize = 5; // one more than GOAT2_MAX_RUNS
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript {
        // Turns finish only after the round saw 4 running + 1 queued: self-finishing turns could
        // all end before the fifth thread queued on a loaded machine, so the state never showed
        // and the frame wait timed out (admission2 review, 2 of 14 runs at load 29-41).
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
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            assert!(
                tokio::time::Instant::now() < deadline,
                "round {round}: no 4 running + 1 queued; cards {:?}",
                ids.iter()
                    .map(|id: &String| cards.get(id).cloned())
                    .collect::<Vec<_>>()
            );
            // The frame wait ends at the round deadline, so a state that never shows fails with
            // the cards above instead of a bare frame timeout.
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let frame = match tokio::time::timeout(left, next_json(&mut ws)).await {
                Ok(frame) => frame,
                Err(_) => continue,
            };
            if frame["type"] == "command_result" {
                assert_eq!(frame["ok"], true, "{frame}");
                ids.push(frame["value"]["threadId"].as_str().unwrap().to_owned());
                // Checked below too: the last thread's card can arrive before its command result,
                // and with held turns no later frame would come to trigger the check.
            } else {
                merge(&mut cards, &frame);
            }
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
        // The queued thread is really held back by the cap: four engine turns, none for it, and
        // still so a moment later (turns are held, so nothing finishes meanwhile).
        let queued = ids
            .iter()
            .find(|id| cards.get(*id).is_some_and(|(_, st)| st == "queued"))
            .unwrap()
            .clone();
        let active = || {
            ids.iter()
                .filter(|id| {
                    fake.active_turn(&goat2_contracts::ThreadId::new((*id).clone()))
                        .is_some()
                })
                .count()
        };
        // Exits as soon as four turns are seen; the long limit only matters on a loaded machine.
        let settle = tokio::time::Instant::now() + Duration::from_secs(10);
        while active() < THREADS - 1 && tokio::time::Instant::now() < settle {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            active(),
            THREADS - 1,
            "round {round}: the cap holds one back"
        );
        assert!(
            fake.active_turn(&goat2_contracts::ThreadId::new(queued.clone()))
                .is_none(),
            "round {round}: the queued thread has no engine turn"
        );
        // Finish every turn before the next round: the four running first, then the one that
        // waited, once it got its slot (finish_turn is a no-op for a thread with no active turn).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !ids
            .iter()
            .all(|id| cards.get(id).is_some_and(|(_, st)| st == "idle"))
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "round {round}: turns did not finish"
            );
            for id in &ids {
                fake.finish_turn(&goat2_contracts::ThreadId::new(id.clone()), "done");
            }
            // Poll briefly: the waiting thread's turn may be accepted with no card frame after
            // this round's finish_turn calls, so the next pass must not wait for a frame.
            match tokio::time::timeout(Duration::from_millis(100), ws.next()).await {
                Ok(Some(Ok(Message::Text(text)))) => {
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    if frame["type"] == "ping" {
                        // Answered as next_json does.
                        let pong = json!({"type": "pong", "at": frame["at"]}).to_string();
                        let _ = ws.send(Message::text(pong)).await;
                    } else {
                        merge(&mut cards, &frame)
                    }
                }
                Ok(Some(Ok(_))) | Err(_) => {}
                Ok(None) | Ok(Some(Err(_))) => panic!("round {round}: the connection closed"),
            }
        }
    }
    drop(running);
}
