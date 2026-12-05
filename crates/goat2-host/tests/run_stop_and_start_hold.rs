//! End-to-end host + WS overlay tests for `ThreadCard.startHold` and `ThreadCard.runStop`.

use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{RunId, RunStartHold, RunStartHoldReason, ThreadId};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::EngineEvent;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const WAIT: Duration = Duration::from_secs(10);

fn test_config(dir: &std::path::Path) -> HostConfig {
    HostConfig {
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
    }
}

async fn connect_ws(ws_url: &str) -> Ws {
    let (ws, _) = tokio_tungstenite::connect_async(format!("{ws_url}?token=ui-secret"))
        .await
        .expect("connect ws");
    ws
}

async fn recv_frame(ws: &mut Ws, seen: &[Value], label: &str) -> Value {
    loop {
        let frame = tokio::time::timeout(WAIT, ws.next())
            .await
            .unwrap_or_else(|e| panic!("ws frame timeout waiting for {label}: {e}; seen={seen:?}"))
            .expect("ws open")
            .expect("valid ws frame");
        match frame {
            Message::Text(text) => return serde_json::from_str(&text).expect("json frame"),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected ws message: {other:?}"),
        }
    }
}

async fn until(ws: &mut Ws, label: &str, mut pred: impl FnMut(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + WAIT;
    let mut seen = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for {label}; seen={seen:?}"
        );
        let frame = recv_frame(ws, &seen, label).await;
        if pred(&frame) {
            return frame;
        }
        seen.push(frame);
    }
}

async fn eventually(what: &str, mut pred: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !pred() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn start_hold_and_run_stop_overlay_live_replay_reconnect_and_clear() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(workspace.path())
        .unwrap()
        .display()
        .to_string();
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let running =
        goat2_host::server::start_with_engine(test_config(dir.path()), Some(fake.clone()))
            .await
            .unwrap();
    let ws_url = running.ready.ws_url.clone();

    let mut ws = connect_ws(&ws_url).await;
    ws.send(Message::text(
        json!({ "type": "subscribe_cards", "subId": "cards-1" }).to_string(),
    ))
    .await
    .unwrap();
    let snap = until(&mut ws, "cards-1 caught_up", |f| {
        f["type"] == "cards_caught_up" && f["subId"] == "cards-1"
    })
    .await;
    let initial_card_seq = snap["cursor"]["cardSeq"].as_u64().unwrap_or(0);

    // Hold fake turn start BEFORE `start_turn` decides its answer so `begin_run` awaits `start_turn`.
    let hold_guard = fake.hold_all_turn_starts();

    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start",
            "clientRequestId": "cid-start",
            "kind": "user",
            "title": "Held thread",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access",
            "cwd": cwd,
            "text": "hello"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let start_res = until(&mut ws, "req-start result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start"
    })
    .await;
    assert_eq!(start_res["ok"], true, "{start_res}");
    let thread_id_str = start_res["value"]["threadId"].as_str().unwrap().to_owned();
    let thread_id = ThreadId::new(&thread_id_str);

    // Wait for initial CardChanged at created/running state before start_hold emits.
    let initial_card_frame = until(&mut ws, "initial running card", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["activeRunId"].is_string()
    })
    .await;
    let run_id_str = initial_card_frame["card"]["activeRunId"]
        .as_str()
        .unwrap()
        .to_owned();
    let run_id = RunId::new(&run_id_str);
    let run_started_card_seq = initial_card_frame["card"]["cardSeq"].as_u64().unwrap();
    assert!(initial_card_frame["card"].get("startHold").is_none());
    assert!(initial_card_frame["card"].get("runStop").is_none());

    eventually("start_turn waiting in fake engine", || {
        fake.turn_starts_held_by_all() == 1
    })
    .await;

    // Emit StartHoldChanged while start_turn is held: concurrent forwarder must publish live CardChanged.
    assert!(fake.emit(
        &thread_id,
        EngineEvent::StartHoldChanged {
            run_id: run_id.clone(),
            hold: Some(RunStartHold {
                run_id: run_id.clone(),
                reason: RunStartHoldReason::UnownedTurn,
                native_turn_id: Some("native-turn-7".into()),
            }),
        },
    ));
    let held_card = until(&mut ws, "held card_changed", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"].get("startHold").is_some()
    })
    .await;
    assert_eq!(
        held_card["card"]["startHold"],
        json!({
            "runId": run_id_str,
            "reason": "unowned_turn",
            "nativeTurnId": "native-turn-7"
        })
    );
    assert_eq!(
        held_card["card"]["cardSeq"].as_u64().unwrap(),
        run_started_card_seq
    );

    // Fresh WS subscriber: ThreadCaughtUp populates card with startHold, and resumed subscribe_cards
    // at `run_started_card_seq` replays CardChanged with startHold even though cardSeq did not move.
    let mut ws2 = connect_ws(&ws_url).await;
    ws2.send(Message::text(
        json!({
            "type": "subscribe_thread",
            "subId": "thread-sub-1",
            "threadId": thread_id_str,
            "after": null
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let caught_up_hold = until(&mut ws2, "thread-sub-1 caught_up hold", |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "thread-sub-1"
    })
    .await;
    assert_eq!(
        caught_up_hold["card"]["startHold"],
        held_card["card"]["startHold"]
    );

    ws2.send(Message::text(
        json!({
            "type": "subscribe_cards",
            "subId": "cards-resume-1",
            "after": { "epoch": snap["cursor"]["epoch"], "cardSeq": run_started_card_seq }
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let resumed_hold_card = until(&mut ws2, "cards-resume-1 card_changed", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-resume-1"
            && f["card"]["id"] == thread_id_str
    })
    .await;
    assert_eq!(
        resumed_hold_card["card"]["startHold"],
        held_card["card"]["startHold"]
    );
    let _ = ws2.close(None).await;

    // Clear hold and release start_turn so the run transitions to active running.
    assert!(fake.emit(
        &thread_id,
        EngineEvent::StartHoldChanged {
            run_id: run_id.clone(),
            hold: None,
        },
    ));
    let cleared_hold = until(&mut ws, "cleared startHold card_changed", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"].get("startHold").is_none()
    })
    .await;
    assert!(cleared_hold["card"].get("startHold").is_none());

    drop(hold_guard);
    eventually("turn accepted in fake engine", || {
        fake.active_turn(&thread_id).is_some()
    })
    .await;

    // Subscribe to the live thread now so we hold its cursor across a stop reconnect.
    ws.send(Message::text(
        json!({
            "type": "subscribe_thread",
            "subId": "thread-live",
            "threadId": thread_id_str,
            "after": null
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let live_caught_up = until(&mut ws, "thread-live caught_up", |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "thread-live"
    })
    .await;
    let cursor_before_stop = live_caught_up["cursor"].clone();

    // Hold interrupts so `stop_thread` stays in the async Stopping phase (`card.runStop` overlaid).
    fake.hold_interrupts(true);
    ws.send(Message::text(
        json!({
            "type": "stop_thread",
            "reqId": "req-stop-1",
            "clientRequestId": "cid-stop-1",
            "threadId": thread_id_str
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let stop_card = until(&mut ws, "runStop card_changed", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"].get("runStop").is_some()
    })
    .await;
    let first_requested_at = stop_card["card"]["runStop"]["requestedAt"]
        .as_str()
        .expect("requestedAt string")
        .to_owned();
    assert_eq!(stop_card["card"]["runStop"]["runId"], run_id_str);
    assert_eq!(stop_card["card"]["runStop"]["background"], false);
    assert!(stop_card["card"]["runStop"].get("unresponsiveAt").is_none());

    eventually("interrupt sent to fake engine", || {
        fake.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Interrupt { thread_id: t, .. } if t == &thread_id))
    })
    .await;

    // Reconnect while Stopping (resuming `subscribe_thread` from cursor_before_stop AND `subscribe_cards`).
    let mut ws3 = connect_ws(&ws_url).await;
    ws3.send(Message::text(
        json!({
            "type": "subscribe_thread",
            "subId": "thread-reconnect",
            "threadId": thread_id_str,
            "after": cursor_before_stop
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let reconnected = until(&mut ws3, "thread-reconnect caught_up runStop", |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "thread-reconnect"
    })
    .await;
    assert_eq!(reconnected["card"]["runStop"]["runId"], run_id_str);
    assert_eq!(
        reconnected["card"]["runStop"]["requestedAt"],
        first_requested_at
    );

    ws3.send(Message::text(
        json!({
            "type": "subscribe_cards",
            "subId": "cards-resume-stop",
            "after": { "epoch": snap["cursor"]["epoch"], "cardSeq": initial_card_seq }
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let resumed_stop_card = until(&mut ws3, "cards-resume-stop card_changed", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-resume-stop"
            && f["card"]["id"] == thread_id_str
            && f["card"].get("runStop").is_some()
    })
    .await;
    assert_eq!(
        resumed_stop_card["card"]["runStop"]["requestedAt"],
        first_requested_at
    );
    let _ = ws3.close(None).await;

    // Release the engine interrupt: turn finishes Interrupted and `card.runStop` clears.
    assert_eq!(fake.release_interrupts(&thread_id), 1);
    let cleared_stop = until(&mut ws, "idle cleared runStop card_changed", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["status"] == "idle"
    })
    .await;
    assert!(cleared_stop["card"].get("runStop").is_none());
    assert!(cleared_stop["card"].get("startHold").is_none());

    // Replay after settlement has no runStop/startHold.
    let mut ws4 = connect_ws(&ws_url).await;
    ws4.send(Message::text(
        json!({
            "type": "subscribe_thread",
            "subId": "thread-settled",
            "threadId": thread_id_str,
            "after": null
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let settled = until(&mut ws4, "thread-settled caught_up", |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "thread-settled"
    })
    .await;
    assert!(settled["card"].is_null() || settled["card"].get("runStop").is_none());
}

#[tokio::test]
async fn stop_held_turn_and_stop_thread_do_not_block_during_start_hold() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(workspace.path())
        .unwrap()
        .display()
        .to_string();
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let running =
        goat2_host::server::start_with_engine(test_config(dir.path()), Some(fake.clone()))
            .await
            .unwrap();
    let ws_url = running.ready.ws_url.clone();

    let mut ws = connect_ws(&ws_url).await;
    ws.send(Message::text(
        json!({ "type": "subscribe_cards", "subId": "cards-1" }).to_string(),
    ))
    .await
    .unwrap();
    let _ = until(&mut ws, "cards-1 caught_up", |f| {
        f["type"] == "cards_caught_up" && f["subId"] == "cards-1"
    })
    .await;

    // 1. Targeted `stop_held_turn` reaches the live session while `begin_run` awaits `start_turn`
    //    (never blocked behind the actor), ignores mismatched native turn ids, and leaves the
    //    pending start intact so it starts as soon as the hold releases.
    let hold_guard = fake.hold_all_turn_starts();
    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start-1",
            "clientRequestId": "cid-start-1",
            "kind": "user",
            "title": "Held thread 1",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access",
            "cwd": cwd,
            "text": "hello held 1"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let start_res = until(&mut ws, "req-start-1 result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start-1"
    })
    .await;
    assert_eq!(start_res["ok"], true, "{start_res}");
    let thread_id_str = start_res["value"]["threadId"].as_str().unwrap().to_owned();
    let thread_id = ThreadId::new(&thread_id_str);

    let initial_card = until(&mut ws, "initial running card 1", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["activeRunId"].is_string()
    })
    .await;
    let run_id_str = initial_card["card"]["activeRunId"]
        .as_str()
        .unwrap()
        .to_owned();
    let run_id = RunId::new(&run_id_str);
    eventually("start_turn 1 waiting", || {
        fake.turn_starts_held_by_all() == 1
    })
    .await;

    assert!(fake.emit(
        &thread_id,
        EngineEvent::StartHoldChanged {
            run_id: run_id.clone(),
            hold: Some(RunStartHold {
                run_id: run_id.clone(),
                reason: RunStartHoldReason::UnownedTurn,
                native_turn_id: Some("native-held-1".into()),
            }),
        },
    ));
    let _ = until(&mut ws, "held card 1", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"].get("startHold").is_some()
    })
    .await;

    // Wrong nativeTurnId returns outcome "none" without calling engine session.
    ws.send(Message::text(
        json!({
            "type": "stop_held_turn",
            "reqId": "req-stop-held-wrong",
            "clientRequestId": "cid-stop-held-wrong",
            "threadId": thread_id_str,
            "nativeTurnId": "native-other"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let wrong_res = until(&mut ws, "stop_held_turn wrong result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-stop-held-wrong"
    })
    .await;
    assert_eq!(wrong_res["ok"], true, "{wrong_res}");
    assert_eq!(wrong_res["value"]["stopHeldTurnOutcome"], "none");
    assert!(
        !fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::StopHeldTurn { .. }))
    );

    // Matching nativeTurnId returns "stopping" immediately while start_turn is still blocked.
    ws.send(Message::text(
        json!({
            "type": "stop_held_turn",
            "reqId": "req-stop-held-ok",
            "clientRequestId": "cid-stop-held-ok",
            "threadId": thread_id_str,
            "nativeTurnId": "native-held-1"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let ok_res = until(&mut ws, "stop_held_turn ok result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-stop-held-ok"
    })
    .await;
    assert_eq!(ok_res["ok"], true, "{ok_res}");
    assert_eq!(ok_res["value"]["stopHeldTurnOutcome"], "stopping");
    assert!(fake.calls().iter().any(|c| matches!(
        c,
        FakeCall::StopHeldTurn { thread_id: t, native_turn_id }
            if t == &thread_id && native_turn_id == "native-held-1"
    )));

    // Release hold -> held message proceeds and starts cleanly.
    drop(hold_guard);
    eventually("thread 1 turn accepted", || {
        fake.active_turn(&thread_id).is_some()
    })
    .await;

    // 2. Ordinary `stop_thread` while `begin_run` awaits `start_turn` does not deadlock:
    //    it returns immediately, publishes `runStop`, sends interrupt to the session, and
    //    when the engine declines the held start, settles as Interrupted (Person) without resend.
    let hold_guard_2 = fake.hold_all_turn_starts();
    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start-2",
            "clientRequestId": "cid-start-2",
            "kind": "user",
            "title": "Held thread 2",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access",
            "cwd": cwd,
            "text": "hello held 2"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let start_res_2 = until(&mut ws, "req-start-2 result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start-2"
    })
    .await;
    assert_eq!(start_res_2["ok"], true, "{start_res_2}");
    let thread2_str = start_res_2["value"]["threadId"]
        .as_str()
        .unwrap()
        .to_owned();
    let thread2 = ThreadId::new(&thread2_str);
    let card2 = until(&mut ws, "initial running card 2", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread2_str
            && f["card"]["activeRunId"].is_string()
    })
    .await;
    let run2_str = card2["card"]["activeRunId"].as_str().unwrap().to_owned();
    let run2 = RunId::new(&run2_str);
    eventually("start_turn 2 waiting", || {
        fake.turn_starts_held_by_all() == 1
    })
    .await;
    assert!(fake.emit(
        &thread2,
        EngineEvent::StartHoldChanged {
            run_id: run2.clone(),
            hold: Some(RunStartHold {
                run_id: run2.clone(),
                reason: RunStartHoldReason::UnownedTurn,
                native_turn_id: Some("native-held-2".into()),
            }),
        },
    ));
    let _ = until(&mut ws, "held card 2", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread2_str
            && f["card"].get("startHold").is_some()
    })
    .await;

    ws.send(Message::text(
        json!({
            "type": "stop_thread",
            "reqId": "req-stop-2",
            "clientRequestId": "cid-stop-2",
            "threadId": thread2_str
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let stop_res_2 = until(&mut ws, "req-stop-2 non-blocking result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-stop-2"
    })
    .await;
    assert_eq!(stop_res_2["ok"], true, "{stop_res_2}");
    assert_eq!(stop_res_2["value"]["runId"], run2_str);
    assert!(
        fake.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Interrupt { thread_id: t, .. } if t == &thread2))
    );

    // Simulate Codex cancelling the guarded dispatch on interrupt.
    fake.push_turn_result(
        &thread2,
        goat2_host::engine::TurnStartResult::Declined {
            reason: "GOAT stopped this before it was sent to Codex".into(),
        },
    );
    drop(hold_guard_2);

    let settled2 = until(&mut ws, "thread 2 settled with held queued input", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread2_str
            && f["card"]["activeRunId"].is_null()
            && f["card"]["latestRunOutcome"] == "stopped_by_person"
    })
    .await;
    assert_eq!(settled2["card"]["status"], "queued");
    assert!(settled2["card"].get("runStop").is_none());
    assert!(settled2["card"].get("startHold").is_none());
    assert!(settled2["card"].get("openAsks").is_none());

    // Confirm no bogus `resend:` request was opened on the thread log.
    ws.send(Message::text(
        json!({
            "type": "subscribe_thread",
            "subId": "thread-2-check",
            "threadId": thread2_str,
            "after": null
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let mut opened_requests = Vec::new();
    let _ = until(&mut ws, "thread-2-check caught_up", |f| {
        if f["type"] == "thread_event"
            && f["subId"] == "thread-2-check"
            && f["line"]["type"] == "request.opened"
        {
            opened_requests.push(f["line"].clone());
        }
        f["type"] == "thread_caught_up" && f["subId"] == "thread-2-check"
    })
    .await;
    assert!(
        opened_requests.is_empty(),
        "expected no resend/open requests after person Stop during start hold: {opened_requests:?}"
    );
}

#[tokio::test]
async fn same_cursor_thread_caught_up_clears_start_hold_and_run_stop_escalates_unresponsive() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(workspace.path())
        .unwrap()
        .display()
        .to_string();
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let (store, _) = goat2_host::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let mut opts = goat2_host::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-secret".into(),
        cwd.clone(),
    );
    opts.stop_unresponsive_after = Duration::from_millis(80);
    let stall = goat2_host::stall::StallRecorder::open(dir.path()).unwrap();
    let host =
        Arc::new(goat2_host::core::Host::open(opts, Arc::new(store), fake.clone(), stall).unwrap());
    host.start(&[]).await.unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = goat2_host::ws::router(host.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let ws_url = format!("ws://{addr}/ws");

    let mut ws = connect_ws(&ws_url).await;
    ws.send(Message::text(
        json!({ "type": "subscribe_cards", "subId": "cards-1" }).to_string(),
    ))
    .await
    .unwrap();
    let _ = until(&mut ws, "cards-1 caught_up", |f| {
        f["type"] == "cards_caught_up" && f["subId"] == "cards-1"
    })
    .await;

    let hold_guard = fake.hold_all_turn_starts();
    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start",
            "clientRequestId": "cid-start",
            "kind": "user",
            "title": "Unresponsive + replay clear",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access",
            "cwd": cwd,
            "text": "hello"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let start_res = until(&mut ws, "req-start result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start"
    })
    .await;
    let thread_id_str = start_res["value"]["threadId"].as_str().unwrap().to_owned();
    let thread_id = ThreadId::new(&thread_id_str);
    let card = until(&mut ws, "running card", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["activeRunId"].is_string()
    })
    .await;
    let run_id_str = card["card"]["activeRunId"].as_str().unwrap().to_owned();
    let run_id = RunId::new(&run_id_str);
    eventually("start_turn held", || fake.turn_starts_held_by_all() == 1).await;

    // Emit startHold, subscribe to thread at cursor C, then clear startHold with NO new log line.
    assert!(fake.emit(
        &thread_id,
        EngineEvent::StartHoldChanged {
            run_id: run_id.clone(),
            hold: Some(RunStartHold {
                run_id: run_id.clone(),
                reason: RunStartHoldReason::UnownedTurn,
                native_turn_id: Some("native-clear-1".into()),
            }),
        },
    ));
    let _ = until(&mut ws, "startHold card", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"].get("startHold").is_some()
    })
    .await;

    ws.send(Message::text(
        json!({
            "type": "subscribe_thread",
            "subId": "sub-hold",
            "threadId": thread_id_str,
            "after": null
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let held_caught_up = until(&mut ws, "sub-hold caught_up", |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "sub-hold"
    })
    .await;
    assert!(held_caught_up["card"].get("startHold").is_some());
    let same_cursor = held_caught_up["cursor"].clone();

    assert!(fake.emit(
        &thread_id,
        EngineEvent::StartHoldChanged {
            run_id: run_id.clone(),
            hold: None,
        },
    ));
    let _ = until(&mut ws, "cleared startHold card", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"].get("startHold").is_none()
    })
    .await;

    // Reconnecting at the exact same cursor MUST deliver `card` with `startHold` absent so the
    // client replaces its cached checkpoint card instead of resurrecting the cleared hold.
    let mut ws2 = connect_ws(&ws_url).await;
    ws2.send(Message::text(
        json!({
            "type": "subscribe_thread",
            "subId": "sub-cleared",
            "threadId": thread_id_str,
            "after": same_cursor
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let cleared_caught_up = until(&mut ws2, "sub-cleared caught_up", |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "sub-cleared"
    })
    .await;
    assert!(
        cleared_caught_up["card"].is_object(),
        "expected fresh card on same-cursor catch-up after overlay clear: {cleared_caught_up}"
    );
    assert!(cleared_caught_up["card"].get("startHold").is_none());
    let _ = ws2.close(None).await;

    // Release start_turn, hold interrupts, and verify `runStop` automatically escalates to
    // `unresponsiveAt` after `stop_unresponsive_after` (80ms) and survives reconnect.
    drop(hold_guard);
    eventually("turn accepted", || fake.active_turn(&thread_id).is_some()).await;
    fake.hold_interrupts(true);
    ws.send(Message::text(
        json!({
            "type": "stop_thread",
            "reqId": "req-stop",
            "clientRequestId": "cid-stop",
            "threadId": thread_id_str
        })
        .to_string(),
    ))
    .await
    .unwrap();

    let unresponsive_card = until(&mut ws, "unresponsive runStop card_changed", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["runStop"].get("unresponsiveAt").is_some()
    })
    .await;
    let unresponsive_at = unresponsive_card["card"]["runStop"]["unresponsiveAt"]
        .as_str()
        .expect("unresponsiveAt timestamp")
        .to_owned();
    assert_eq!(unresponsive_card["card"]["runStop"]["runId"], run_id_str);

    // Fresh reconnect sees unresponsiveAt on ThreadCaughtUp.card.
    let mut ws3 = connect_ws(&ws_url).await;
    ws3.send(Message::text(
        json!({
            "type": "subscribe_thread",
            "subId": "sub-unresponsive",
            "threadId": thread_id_str,
            "after": null
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let caught_up_unresponsive = until(&mut ws3, "sub-unresponsive caught_up", |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "sub-unresponsive"
    })
    .await;
    assert_eq!(
        caught_up_unresponsive["card"]["runStop"]["unresponsiveAt"],
        unresponsive_at
    );
    let _ = ws3.close(None).await;

    // Releasing interrupt settles thread and clears runStop.
    assert_eq!(fake.release_interrupts(&thread_id), 1);
    let settled = until(&mut ws, "settled after unresponsive", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["status"] == "idle"
    })
    .await;
    assert!(settled["card"].get("runStop").is_none());

    host.shutdown().await;
    server_task.abort();
}

#[tokio::test]
async fn stop_during_pre_start_prepare_skips_engine_start_turn_completely() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(workspace.path())
        .unwrap()
        .display()
        .to_string();
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let entered_tx = Arc::new(std::sync::Mutex::new(Some(entered_tx)));
    let release_rx = Arc::new(tokio::sync::Mutex::new(Some(release_rx)));

    let (store, _) = goat2_host::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let mut opts = goat2_host::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-secret".into(),
        cwd.clone(),
    );
    opts.before_start_dispatch_hook = Some(Arc::new(move |_tid, _rid| {
        let entered_tx = entered_tx.clone();
        let release_rx = release_rx.clone();
        Box::pin(async move {
            if let Some(tx) = entered_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = release_rx.lock().await.take() {
                let _ = rx.await;
            }
        })
    }));
    let stall = goat2_host::stall::StallRecorder::open(dir.path()).unwrap();
    let host =
        Arc::new(goat2_host::core::Host::open(opts, Arc::new(store), fake.clone(), stall).unwrap());
    host.start(&[]).await.unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = goat2_host::ws::router(host.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let ws_url = format!("ws://{addr}/ws");

    let mut ws = connect_ws(&ws_url).await;
    ws.send(Message::text(
        json!({ "type": "subscribe_cards", "subId": "cards-1" }).to_string(),
    ))
    .await
    .unwrap();
    let _ = until(&mut ws, "cards-1 caught_up", |f| {
        f["type"] == "cards_caught_up" && f["subId"] == "cards-1"
    })
    .await;

    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start",
            "clientRequestId": "cid-start",
            "kind": "user",
            "title": "Stop before dispatch",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access",
            "cwd": cwd,
            "text": "must never reach engine"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let start_res = until(&mut ws, "req-start result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start"
    })
    .await;
    let thread_id_str = start_res["value"]["threadId"].as_str().unwrap().to_owned();
    let running_card = until(&mut ws, "running card", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["activeRunId"].is_string()
    })
    .await;
    let run_id_str = running_card["card"]["activeRunId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Deterministic barrier: actor is paused inside `begin_run` AFTER `set_start_hold_pending`
    // and BEFORE `begin_start_dispatch` / `session.start_turn`.
    tokio::time::timeout(WAIT, entered_rx)
        .await
        .expect("barrier entered in time")
        .expect("barrier sender alive");

    ws.send(Message::text(
        json!({
            "type": "stop_thread",
            "reqId": "req-stop",
            "clientRequestId": "cid-stop",
            "threadId": thread_id_str
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let stop_res = until(&mut ws, "req-stop result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-stop"
    })
    .await;
    assert_eq!(stop_res["ok"], true, "{stop_res}");
    assert_eq!(stop_res["value"]["runId"], run_id_str);

    // Release the barrier: actor must observe CancelledBeforeStart and NEVER call start_turn.
    let _ = release_tx.send(());

    let settled = until(&mut ws, "settled after pre-start stop", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["activeRunId"].is_null()
            && f["card"]["latestRunOutcome"] == "stopped_by_person"
    })
    .await;
    assert_eq!(settled["card"]["status"], "queued");
    assert!(settled["card"].get("runStop").is_none());
    assert!(settled["card"].get("startHold").is_none());
    assert!(settled["card"].get("openAsks").is_none());
    assert!(
        fake.turn_attempts().is_empty(),
        "input reached engine after Stop was acknowledged during pre-start prep: {:?}",
        fake.turn_attempts()
    );

    host.shutdown().await;
    server_task.abort();
}

/// Engine double matching Codex's `Actor::interrupt` semantics: an `interrupt("")` arriving
/// BEFORE `start_turn` has been entered sees no active dispatch and is ignored; an `interrupt("")`
/// arriving AFTER `start_turn` has been polled cancels the pending guarded start cleanly.
struct CodexLikeGuardedEngine {
    inner: Arc<FakeEngine>,
    state: Arc<std::sync::Mutex<GuardedEngineState>>,
}

#[derive(Default)]
struct GuardedEngineState {
    pending_cancel: Option<tokio::sync::oneshot::Sender<goat2_host::engine::TurnStartResult>>,
    early_ignored_interrupts: usize,
    cancelled_in_start: usize,
}

struct CodexLikeGuardedSession {
    inner: Box<dyn goat2_host::engine::EngineSession>,
    state: Arc<std::sync::Mutex<GuardedEngineState>>,
}

#[async_trait::async_trait]
impl goat2_host::engine::EngineFactory for CodexLikeGuardedEngine {
    async fn start(
        &self,
        spec: goat2_host::engine::SessionSpec,
    ) -> Result<goat2_host::engine::EngineHandle, goat2_host::engine::EngineError> {
        let mut handle = self.inner.start(spec).await?;
        handle.session = Box::new(CodexLikeGuardedSession {
            inner: handle.session,
            state: self.state.clone(),
        });
        Ok(handle)
    }

    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        self.inner.capabilities()
    }
}

#[async_trait::async_trait]
impl goat2_host::engine::EngineSession for CodexLikeGuardedSession {
    async fn start_turn(
        &self,
        _inputs: Vec<goat2_host::engine::EngineInput>,
        _settings: &goat2_host::engine::TurnSettings,
    ) -> goat2_host::engine::TurnStartResult {
        // Synchronously register dispatch on first poll, then wait indefinitely until a
        // post-submission interrupt cancels it (matching Codex `DispatchPhase::Guarding`).
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.state.lock().unwrap().pending_cancel = Some(tx);
        rx.await
            .unwrap_or_else(|_| goat2_host::engine::TurnStartResult::Declined {
                reason: "cancelled".into(),
            })
    }

    async fn steer(
        &self,
        turn_id: &str,
        inputs: Vec<goat2_host::engine::EngineInput>,
    ) -> goat2_host::engine::SteerResult {
        self.inner.steer(turn_id, inputs).await
    }

    async fn interrupt(&self, _turn_id: &str) -> Result<(), goat2_host::engine::EngineError> {
        let mut guard = self.state.lock().unwrap();
        if let Some(tx) = guard.pending_cancel.take() {
            guard.cancelled_in_start += 1;
            let _ = tx.send(goat2_host::engine::TurnStartResult::Declined {
                reason: "GOAT stopped this before it was sent to Codex".into(),
            });
        } else {
            // Exact Codex behavior when `self.dispatch.is_none()`: early interrupt is a no-op.
            guard.early_ignored_interrupts += 1;
        }
        Ok(())
    }

    async fn answer_request(
        &self,
        key: &str,
        answer: goat2_host::engine::RequestAnswer,
    ) -> Result<(), goat2_host::engine::EngineError> {
        self.inner.answer_request(key, answer).await
    }

    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
}

#[tokio::test]
async fn stop_between_dispatch_arm_and_engine_first_poll_reinterrupts_and_unblocks() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(workspace.path())
        .unwrap()
        .display()
        .to_string();
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let guard_state = Arc::new(std::sync::Mutex::new(GuardedEngineState::default()));
    let engine = Arc::new(CodexLikeGuardedEngine {
        inner: fake,
        state: guard_state.clone(),
    });

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let entered_tx = Arc::new(std::sync::Mutex::new(Some(entered_tx)));
    let release_rx = Arc::new(tokio::sync::Mutex::new(Some(release_rx)));

    let (store, _) = goat2_host::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let mut opts = goat2_host::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-secret".into(),
        cwd.clone(),
    );
    // Pause AFTER `begin_start_dispatch` succeeded and BEFORE `session.start_turn` is first polled.
    opts.after_start_dispatch_arm_hook = Some(Arc::new(move |_tid, _rid| {
        let entered_tx = entered_tx.clone();
        let release_rx = release_rx.clone();
        Box::pin(async move {
            if let Some(tx) = entered_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = release_rx.lock().await.take() {
                let _ = rx.await;
            }
        })
    }));
    let stall = goat2_host::stall::StallRecorder::open(dir.path()).unwrap();
    let host =
        Arc::new(goat2_host::core::Host::open(opts, Arc::new(store), engine, stall).unwrap());
    host.start(&[]).await.unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = goat2_host::ws::router(host.clone());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let ws_url = format!("ws://{addr}/ws");

    let mut ws = connect_ws(&ws_url).await;
    ws.send(Message::text(
        json!({ "type": "subscribe_cards", "subId": "cards-1" }).to_string(),
    ))
    .await
    .unwrap();
    let _ = until(&mut ws, "cards-1 caught_up", |f| {
        f["type"] == "cards_caught_up" && f["subId"] == "cards-1"
    })
    .await;

    ws.send(Message::text(
        json!({
            "type": "start_thread",
            "reqId": "req-start",
            "clientRequestId": "cid-start",
            "kind": "user",
            "title": "Race after arm",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access",
            "cwd": cwd,
            "text": "race between arm and first poll"
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let start_res = until(&mut ws, "req-start result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-start"
    })
    .await;
    let thread_id_str = start_res["value"]["threadId"].as_str().unwrap().to_owned();
    let running_card = until(&mut ws, "running card", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["activeRunId"].is_string()
    })
    .await;
    let run_id_str = running_card["card"]["activeRunId"]
        .as_str()
        .unwrap()
        .to_owned();

    tokio::time::timeout(WAIT, entered_rx)
        .await
        .expect("post-arm barrier entered in time")
        .expect("post-arm barrier sender alive");

    // Stop arrives while actor is between `begin_start_dispatch` and `start_turn` first poll.
    ws.send(Message::text(
        json!({
            "type": "stop_thread",
            "reqId": "req-stop",
            "clientRequestId": "cid-stop",
            "threadId": thread_id_str
        })
        .to_string(),
    ))
    .await
    .unwrap();
    let stop_res = until(&mut ws, "req-stop result", |f| {
        f["type"] == "command_result" && f["reqId"] == "req-stop"
    })
    .await;
    assert_eq!(stop_res["ok"], true, "{stop_res}");
    assert_eq!(stop_res["value"]["runId"], run_id_str);
    // Confirm the early interrupt truly hit before `start_turn` was polled (no-op in Codex).
    assert_eq!(guard_state.lock().unwrap().early_ignored_interrupts, 1);

    // Release barrier: actor polls `start_turn` once, immediately re-interrupts after submission,
    // engine cancels `start_turn`, and the thread settles without hanging.
    let _ = release_tx.send(());

    let settled = until(&mut ws, "settled after post-arm race stop", |f| {
        f["type"] == "card_changed"
            && f["subId"] == "cards-1"
            && f["card"]["id"] == thread_id_str
            && f["card"]["activeRunId"].is_null()
            && f["card"]["latestRunOutcome"] == "stopped_by_person"
    })
    .await;
    assert_eq!(settled["card"]["status"], "queued");
    assert!(settled["card"].get("runStop").is_none());
    assert!(settled["card"].get("startHold").is_none());
    assert!(settled["card"].get("openAsks").is_none());
    assert_eq!(guard_state.lock().unwrap().cancelled_in_start, 1);

    host.shutdown().await;
    server_task.abort();
}
