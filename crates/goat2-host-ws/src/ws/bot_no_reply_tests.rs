use super::*;

fn created_kind(kind: ThreadKind, bot_id: Option<&str>) -> ThreadCreated {
    let mut c = created();
    c.kind = kind;
    c.bot_id = bot_id.map(BotId::from);
    c
}

async fn next_marker_line(host: &Fake, id: &ThreadId, ws: &mut Socket, title: &str) -> Vec<Value> {
    let line = host
        .store
        .append(
            id,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some(title.into()),
                ..ThreadChanged::default()
            }))],
        )
        .unwrap()
        .lines
        .pop()
        .unwrap();
    host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
    let mut frames = Vec::new();
    loop {
        let v = read_until_slow(ws, |_| true).await;
        let done = v["type"] == "thread_event"
            && v["line"]["type"] == "thread.changed"
            && v["line"]["title"] == title;
        frames.push(v);
        if done {
            return frames;
        }
    }
}

#[tokio::test]
async fn bot_thread_suppresses_chunked_no_reply_stream_without_sending_text_append() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("bot-nr");
    host.store
        .create(&id, created_kind(ThreadKind::Bot, Some("main")))
        .unwrap();
    host.ended_streams.lock().unwrap().insert(1);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"bot-nr"}),
    )
    .await;
    read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
    // Advance past_replay with a live line.
    next_marker_line(&host, &id, &mut ws, "live-start").await;

    let chunks = ["  \nNO", "_REP", "LY  "];
    let mut offset = 0u64;
    for chunk in chunks {
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("a1"),
                stream: 20,
                offset,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: chunk.into(),
            })
            .unwrap();
        offset += chunk.encode_utf16().count() as u64;
    }
    host.lines
        .send(ThreadLive::TextDone {
            item_id: ItemId::from("a1"),
        })
        .unwrap();

    let frames = next_marker_line(&host, &id, &mut ws, "live-end").await;
    let appends: Vec<&Value> = frames
        .iter()
        .filter(|v| v["type"] == "text_append")
        .collect();
    assert!(
        appends.is_empty(),
        "expected 0 text_append frames for NO_REPLY, got: {appends:?}"
    );
}

#[tokio::test]
async fn bot_thread_flushes_held_prefix_at_offset_zero_on_divergence() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("bot-div");
    host.store
        .create(&id, created_kind(ThreadKind::Bot, Some("main")))
        .unwrap();
    host.ended_streams.lock().unwrap().insert(1);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"bot-div"}),
    )
    .await;
    read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
    next_marker_line(&host, &id, &mut ws, "live-start").await;

    // First chunk is held; marker line must NOT leak it.
    host.lines
        .send(ThreadLive::Text {
            item_id: ItemId::from("a1"),
            stream: 21,
            offset: 0,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: "NO_REPLY".into(),
        })
        .unwrap();
    let held_frames = next_marker_line(&host, &id, &mut ws, "still-held").await;
    assert!(
        !held_frames.iter().any(|v| v["type"] == "text_append"),
        "held NO_REPLY leaked before divergence: {held_frames:?}"
    );

    // Diverging chunk releases the full buffered text starting at offset 0.
    host.lines
        .send(ThreadLive::Text {
            item_id: ItemId::from("a1"),
            stream: 21,
            offset: 8,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: ": actually here is the answer".into(),
        })
        .unwrap();
    let frames = next_marker_line(&host, &id, &mut ws, "diverged").await;
    let appends: Vec<&Value> = frames
        .iter()
        .filter(|v| v["type"] == "text_append")
        .collect();
    assert_eq!(appends.len(), 1, "{appends:?}");
    assert_eq!(appends[0]["offset"], 0);
    assert_eq!(appends[0]["text"], "NO_REPLY: actually here is the answer");
}

#[tokio::test]
async fn bot_thread_holds_snapshot_and_resync_until_divergence_or_done() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("bot-snap");
    host.store
        .create(&id, created_kind(ThreadKind::Bot, Some("main")))
        .unwrap();
    *host.snapshot_items.lock().unwrap() = Some(vec![StreamingItem {
        item_id: ItemId::from("a-snap"),
        stream: 30,
        stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
        base: 0,
        text: "NO_".into(),
    }]);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"bot-snap"}),
    )
    .await;
    read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
    let after_snap = next_marker_line(&host, &id, &mut ws, "after-snap").await;
    assert!(
        !after_snap.iter().any(|v| v["type"] == "text_append"),
        "snapshot NO_ leaked: {after_snap:?}"
    );

    // resync_item while holding must not leak held prefix.
    write(
        &mut ws,
        json!({"type":"resync_item","subId":"s","itemId":"a-snap"}),
    )
    .await;
    let after_resync = next_marker_line(&host, &id, &mut ws, "after-resync").await;
    assert!(
        !after_resync.iter().any(|v| v["type"] == "text_append"),
        "resync_item leaked held NO_: {after_resync:?}"
    );

    // Completing with REPLY discards silently.
    host.lines
        .send(ThreadLive::Text {
            item_id: ItemId::from("a-snap"),
            stream: 30,
            offset: 3,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: "REPLY".into(),
        })
        .unwrap();
    host.lines
        .send(ThreadLive::TextDone {
            item_id: ItemId::from("a-snap"),
        })
        .unwrap();
    let after_done = next_marker_line(&host, &id, &mut ws, "after-done").await;
    assert!(
        !after_done.iter().any(|v| v["type"] == "text_append"),
        "completed NO_REPLY leaked: {after_done:?}"
    );
}

#[tokio::test]
async fn bot_thread_emits_genuine_short_prefix_reply_on_text_done_and_isolates_concurrent_items() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("bot-short");
    host.store
        .create(&id, created_kind(ThreadKind::Bot, Some("main")))
        .unwrap();
    host.ended_streams.lock().unwrap().insert(1);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"bot-short"}),
    )
    .await;
    read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
    next_marker_line(&host, &id, &mut ws, "live-start").await;

    // Two concurrent held items: item-1 finishes as genuine "No"; item-2 finishes as "NO_REPLY".
    host.lines
        .send(ThreadLive::Text {
            item_id: ItemId::from("item-1"),
            stream: 40,
            offset: 0,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: "No".into(),
        })
        .unwrap();
    host.lines
        .send(ThreadLive::Text {
            item_id: ItemId::from("item-2"),
            stream: 41,
            offset: 0,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: "NO_REPLY".into(),
        })
        .unwrap();
    host.lines
        .send(ThreadLive::TextDone {
            item_id: ItemId::from("item-1"),
        })
        .unwrap();
    let mid = next_marker_line(&host, &id, &mut ws, "after-item-1").await;
    let mid_appends: Vec<&Value> = mid.iter().filter(|v| v["type"] == "text_append").collect();
    assert_eq!(mid_appends.len(), 1, "{mid_appends:?}");
    assert_eq!(mid_appends[0]["itemId"], "item-1");
    assert_eq!(mid_appends[0]["offset"], 0);
    assert_eq!(mid_appends[0]["text"], "No");

    host.lines
        .send(ThreadLive::TextDone {
            item_id: ItemId::from("item-2"),
        })
        .unwrap();
    let end = next_marker_line(&host, &id, &mut ws, "after-item-2").await;
    assert!(
        !end.iter().any(|v| v["type"] == "text_append"),
        "item-2 NO_REPLY leaked: {end:?}"
    );
}

#[tokio::test]
async fn worker_and_user_threads_never_hold_no_reply_streams() {
    let (_dir, host, url) = setup().await;
    for (tid, kind, bot_id, item, stream) in [
        ("worker-nr", ThreadKind::Worker, Some("main"), "w1", 50u64),
        ("user-nr", ThreadKind::User, None, "u1", 51u64),
    ] {
        let thread_id = ThreadId::from(tid);
        host.store
            .create(&thread_id, created_kind(kind, bot_id))
            .unwrap();
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":tid}),
        )
        .await;
        read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
        next_marker_line(&host, &thread_id, &mut ws, "live-start").await;

        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from(item),
                stream,
                offset: 0,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: "NO_REPLY".into(),
            })
            .unwrap();
        let frames = next_marker_line(&host, &thread_id, &mut ws, "live-end").await;
        let appends: Vec<&Value> = frames
            .iter()
            .filter(|v| v["type"] == "text_append")
            .collect();
        assert_eq!(appends.len(), 1, "{tid}: {appends:?}");
        assert_eq!(appends[0]["text"], "NO_REPLY", "{tid}");
    }
}
