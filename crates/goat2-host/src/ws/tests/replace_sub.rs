use super::*;

/// A replaced inbox subscription's queued list is never written: one list for "s".
#[tokio::test]
async fn a_replaced_inbox_subscription_sends_nothing_it_had_queued() {
    let (_dir, host, url, pause) = setup_paused().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let mut ws = connect(&url).await;
    let frames = frames_of_a_replaced_subscription(
        &mut ws,
        &pause,
        json!({"type":"subscribe_inbox","subId":"s"}),
    )
    .await;
    assert_eq!(types(&frames), ["inbox"], "{frames:?}");
}

/// A replaced cards subscription's queued answer is never written: one answer for "s".
#[tokio::test]
async fn a_replaced_cards_subscription_sends_nothing_it_had_queued() {
    let (_dir, _host, url, pause) = setup_paused().await;
    let mut ws = connect(&url).await;
    let frames = frames_of_a_replaced_subscription(
        &mut ws,
        &pause,
        json!({"type":"subscribe_cards","subId":"s"}),
    )
    .await;
    assert_eq!(
        types(&frames),
        ["card_changed", "cards_caught_up"],
        "{frames:?}"
    );
}

/// A replaced attention subscription's queued page is never written: one page for "s".
#[tokio::test]
async fn a_replaced_attention_subscription_sends_nothing_it_had_queued() {
    let (_dir, host, url, pause) = setup_paused().await;
    host.serves_attention.store(true, Ordering::SeqCst);
    add_attention(&host, 1, 3, "");
    let mut ws = connect(&url).await;
    let frames = frames_of_a_replaced_subscription(
        &mut ws,
        &pause,
        json!({"type":"subscribe_attention","subId":"s"}),
    )
    .await;
    assert_eq!(types(&frames), ["attention"], "{frames:?}");
    assert_eq!(sequences(&frames[0]), [1, 2, 3]);
}

/// A replaced thread subscription's queued frames are never written: the frames of "s" are
/// one subscription's, its opening frame once.
#[tokio::test]
async fn a_replaced_thread_subscription_sends_nothing_it_had_queued() {
    let (_dir, _host, url, pause) = setup_paused().await;
    let mut ws = connect(&url).await;
    let frames = frames_of_a_replaced_subscription(
        &mut ws,
        &pause,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let opening = frames.first().expect("the subscription's frames")["type"].clone();
    let openings = frames.iter().filter(|f| f["type"] == opening).count();
    assert_eq!(openings, 1, "{:?}", types(&frames));
}

/// Until a held writer counts more than `frames` on its terminal and workspace channels.
async fn side_past(pause: &WriterPause, frames: usize) -> usize {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let held = pause.side();
        if held > frames {
            return held;
        }
        assert!(Instant::now() < deadline, "nothing was held");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// The frames of "s" until `done` says every barrier frame arrived. Each outgoing channel
/// keeps its own order but the writer interleaves them, so a test sends one barrier through
/// each channel whose frames it checks.
async fn frames_of_s_until(ws: &mut Socket, mut done: impl FnMut(&Value) -> bool) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut frames = Vec::new();
    loop {
        let v = read_by(ws, deadline, || format!("no barrier after {frames:?}")).await;
        let last = done(&v);
        if v["subId"] == "s" {
            frames.push(v);
        }
        if last {
            return frames;
        }
    }
}

/// A replaced terminal subscription's queued output (on the connection's terminal channel) is
/// never written: the terminal's first screen reaches "s" once, from the new subscription.
#[tokio::test]
async fn a_replaced_terminal_subscription_sends_nothing_it_had_queued() {
    use crate::terminal::fake_core::{FakeCore, record};
    let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        },
    ));
    let pause = Arc::new(WriterPause::default());
    let (_dir, _host, url) = setup_with_pause(Some(terminals), Some(pause.clone())).await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
    let opened = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "o1"
    })
    .await;
    let id = opened["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let subscribe =
        json!({"type":"subscribe_terminal","subId":"s","terminalId":id,"cols":80,"rows":24});
    pause.hold(true);
    write(&mut ws, subscribe.clone()).await;
    let first = side_past(&pause, 0).await;
    write(&mut ws, subscribe).await;
    side_past(&pause, first).await;
    pause.hold(false);
    // The barrier on the terminal channel: a third view, subscribed after both, whose first
    // screen comes after everything the two had queued.
    write(
        &mut ws,
        json!({"type":"subscribe_terminal","subId":"z","terminalId":id,"cols":80,"rows":24}),
    )
    .await;
    let mut barrier = String::new();
    let frames = frames_of_s_until(&mut ws, |v| {
        if v["subId"] == "z" && v["type"] == "terminal_output" {
            barrier.push_str(v["data"].as_str().unwrap());
        }
        barrier.contains("PAINT")
    })
    .await;
    let shown: String = frames
        .iter()
        .filter(|f| f["type"] == "terminal_output")
        .map(|f| f["data"].as_str().unwrap())
        .collect();
    assert_eq!(shown.matches("PAINT").count(), 1, "{frames:?}");
}

/// A workspace subscription whose subId a cards subscription takes over (another feed):
/// the workspace frame it had queued (on the connection's workspace channel) is never
/// written, and "s" gets the cards answer alone.
#[tokio::test]
async fn a_workspace_subscription_taken_over_by_another_feed_sends_nothing_it_had_queued() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let cwd = std::fs::canonicalize(work.path()).unwrap();
    let cwd = cwd.to_str().unwrap().to_owned();
    let pause = Arc::new(WriterPause::default());
    let (_dir, _host, url) = setup_with_pause(None, Some(pause.clone())).await;
    let mut ws = connect(&url).await;
    pause.hold(true);
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"s","cwd":cwd,"directories":[""]}),
    )
    .await;
    side_past(&pause, 0).await;
    let before = pause.queued();
    write(&mut ws, json!({"type":"subscribe_cards","subId":"s"})).await;
    queued_past(&pause, before).await;
    pause.hold(false);
    // One barrier per channel: a command answer on the main queue (after the cards answer),
    // and a terminal command's answer on the terminal/workspace channel (this host has no
    // terminals, so it is refused there, after the workspace frame).
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"q","clientRequestId":"q","threadId":"t"}),
    )
    .await;
    write(
        &mut ws,
        json!({"type":"terminal_list","reqId":"b","clientRequestId":"b","threadId":"t"}),
    )
    .await;
    let mut answered = HashSet::new();
    let frames = frames_of_s_until(&mut ws, |v| {
        if v["type"] == "command_result" {
            answered.insert(v["reqId"].as_str().unwrap_or_default().to_owned());
        }
        answered.contains("q") && answered.contains("b")
    })
    .await;
    assert_eq!(
        types(&frames),
        ["card_changed", "cards_caught_up"],
        "{frames:?}"
    );
}

/// A repeated subscribe_workspace with the same subId is the same subscription with a new
/// folder set (contract: "Sending it again with the same subId replaces the set"), and the host
/// confirms only the folders new to the set. So the frames it queued for the first set are
/// still owed: the client gets the first set's confirmation, then the added folder's.
#[tokio::test]
async fn a_repeated_workspace_subscribe_keeps_the_frames_it_owes() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("x")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let pause = Arc::new(WriterPause::default());
    let (_dir, _host, url) = setup_with_pause(None, Some(pause.clone())).await;
    let mut ws = connect(&url).await;
    pause.hold(true);
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"s","cwd":cwd,"directories":[""]}),
    )
    .await;
    let first = side_past(&pause, 0).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"s","cwd":cwd,"directories":["","x"]}),
    )
    .await;
    side_past(&pause, first).await;
    pause.hold(false);
    let mut confirmed: Vec<Value> = Vec::new();
    let frames = frames_of_s_until(&mut ws, |v| {
        if v["subId"] == "s" && v["type"] == "workspace_watching" {
            confirmed.push(v["directories"].clone());
        }
        confirmed.len() == 2
    })
    .await;
    assert_eq!(confirmed, [json!([""]), json!(["x"])], "{frames:?}");
}

/// An unsubscribed subscription's queued frames are never written either.
#[tokio::test]
async fn an_unsubscribed_subscription_sends_nothing_it_had_queued() {
    let (_dir, host, url, pause) = setup_paused().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let mut ws = connect(&url).await;
    pause.hold(true);
    let before = pause.queued();
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"s"})).await;
    let subscribed = queued_past(&pause, before).await;
    write(&mut ws, json!({"type":"unsubscribe","subId":"s"})).await;
    // The unsubscribe is read while the writer is held: a command's answer is queued after it.
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"q0","clientRequestId":"q0","threadId":"t"}),
    )
    .await;
    queued_past(&pause, subscribed).await;
    pause.hold(false);
    let frames = inbox_frames_before_a_command(&mut ws, "q1").await;
    assert!(frames.is_empty(), "{frames:?}");
}
