use super::*;

fn attention_event(sequence: u64, pad: &str) -> goat2_contracts::ChannelAttentionEvent {
    goat2_contracts::ChannelAttentionEvent {
        bot_id: "bot".into(),
        thread_id: ThreadId::from("t"),
        request_id: None,
        request: None,
        event_id: format!("t:1:finished:{sequence}"),
        sequence,
        kind: goat2_contracts::ChannelAttentionKind::Finished,
        generation: 1,
        occurred_at: "2026-11-30T00:00:00Z".into(),
        bot_name: format!("GOAT{pad}"),
    }
}

/// Adds events `from..=to` to the fake's attention log and wakes the feed.
pub(super) fn add_attention(host: &Fake, from: u64, to: u64, pad: &str) {
    let mut events = host.attention.lock().unwrap();
    events.extend((from..=to).map(|s| attention_event(s, pad)));
    host.attention_seq.send_replace(to);
}

pub(super) fn sequences(frame: &Value) -> Vec<u64> {
    frame["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["sequence"].as_u64().unwrap())
        .collect()
}

/// Attention frames until the answer to a stop_thread sent now (after giving the feed time
/// to send what it would).
async fn attention_frames_before_a_command(ws: &mut Socket, req: &str) -> Vec<Value> {
    tokio::time::sleep(Duration::from_millis(100)).await;
    write(
        ws,
        json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
    )
    .await;
    let mut frames = Vec::new();
    loop {
        let v = read(ws).await;
        if v["type"] == "command_result" && v["reqId"] == req {
            return frames;
        }
        if v["type"] == "attention" || v["subId"] == "att" {
            frames.push(v);
        }
    }
}

/// subscribe_attention (docs/structure/71 I-2): every stored event in pages, oldest first; from
/// afterSequence when given; then each new event once; nothing for a wake without new
/// events; a second subscribe with the same subId replaces the first; nothing after
/// unsubscribe.
#[tokio::test]
async fn attention_pages_then_live_events_without_repeats() {
    let (_dir, host, url) = setup().await;
    host.serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 1, 120, "");
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
    let pages: Vec<Vec<u64>> = [
        read(&mut ws).await,
        read(&mut ws).await,
        read(&mut ws).await,
    ]
    .iter()
    .inspect(|f| {
        assert_eq!(
            (&f["type"], &f["subId"]),
            (&json!("attention"), &json!("att"))
        )
    })
    .map(sequences)
    .collect();
    assert_eq!(pages.iter().map(Vec::len).collect::<Vec<_>>(), [50, 50, 20]);
    assert_eq!(pages.concat(), (1..=120).collect::<Vec<u64>>());
    assert!(
        attention_frames_before_a_command(&mut ws, "q1")
            .await
            .is_empty()
    );

    add_attention(&host, 121, 121, "");
    assert_eq!(sequences(&read(&mut ws).await), [121]);
    // A wake with nothing new sends nothing.
    host.attention_seq.send_replace(121);
    assert!(
        attention_frames_before_a_command(&mut ws, "q2")
            .await
            .is_empty()
    );

    // From afterSequence, on a second subscription id.
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"att2","afterSequence":110}),
    )
    .await;
    let from = read(&mut ws).await;
    assert_eq!(from["subId"], "att2");
    assert_eq!(sequences(&from), (111..=121).collect::<Vec<u64>>());
    write(&mut ws, json!({"type":"unsubscribe","subId":"att2"})).await;

    // Replacing "att" (after 121): the old one ends, the new one sends each event once.
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"att","afterSequence":121}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    add_attention(&host, 122, 122, "");
    let frames = attention_frames_before_a_command(&mut ws, "q3").await;
    assert_eq!(
        frames.iter().map(sequences).collect::<Vec<_>>(),
        [vec![122]]
    );

    write(&mut ws, json!({"type":"unsubscribe","subId":"att"})).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    add_attention(&host, 123, 123, "");
    assert!(
        attention_frames_before_a_command(&mut ws, "q4")
            .await
            .is_empty()
    );
}

/// A host that serves no attention feed (watch_attention None) refuses with the subId.
#[tokio::test]
async fn attention_without_a_feed_is_refused_with_its_sub_id() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"att","afterSequence":3}),
    )
    .await;
    let err = read(&mut ws).await;
    assert_eq!(err["type"], "error", "{err}");
    assert_eq!(err["code"], "not_available", "{err}");
    assert_eq!(err["subId"], "att", "{err}");
}

/// A client that stops reading while 2,000 events (about 1 KB each) are written: the feed
/// stops reading pages once the queue is half full (no backlog), and once the client reads
/// again it gets every event exactly once, in order, resuming after the last one it was sent.
#[tokio::test]
async fn a_slow_attention_client_catches_up_without_gaps_or_repeats() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    host.serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect_slow_reader(&url).await;
    write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
    let pad = "x".repeat(1000);
    const EVENTS: u64 = 2000;
    for s in (1..=EVENTS).step_by(10) {
        add_attention(&host, s, s + 9, &pad);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let served = host
        .attention_served
        .load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        served < EVENTS / 2,
        "events up to {served} of {EVENTS} were read for a client that does not read"
    );
    let mut seen = Vec::new();
    while seen.last() != Some(&EVENTS) {
        let frame = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("the feed never caught up")
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        if frame["type"] == "attention" {
            seen.extend(sequences(&frame));
        }
    }
    assert_eq!(seen, (1..=EVENTS).collect::<Vec<u64>>());
}

/// Attention review r1 P2: a page read that fails (a panic in the store read) ends the
/// subscription with a store_error for its subId instead of leaving it silent; the
/// connection goes on.
#[tokio::test]
async fn a_failed_attention_read_ends_the_subscription_with_an_error() {
    let (_dir, host, url) = setup().await;
    host.serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 1, 3, "");
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
    assert_eq!(sequences(&read(&mut ws).await), [1, 2, 3]);
    host.attention_fails
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 4, 4, "");
    let err = read(&mut ws).await;
    assert_eq!(err["type"], "error", "{err}");
    assert_eq!(err["subId"], "att", "{err}");
    assert_eq!(err["code"], "store_error", "{err}");
    host.attention_fails
        .store(false, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 5, 5, "");
    assert!(
        attention_frames_before_a_command(&mut ws, "q")
            .await
            .is_empty()
    );
}

/// C5-22: events the host pruned before a subscription got them arrive as `gap {from, to}`
/// on the next frame, measured from the client's position (its afterSequence, 0 included, or
/// the last sent event): once for a live subscription that fell behind, for a cursor below
/// the retention floor, and with no events when every later event aged out; never without a
/// position, never when nothing was lost.
#[tokio::test]
async fn attention_gaps_report_pruned_events() {
    let (_dir, host, url) = setup().await;
    host.serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 1, 3, "");
    let mut ws = connect(&url).await;
    let gap_of = |frame: &Value| -> Option<(u64, u64)> {
        frame
            .get("gap")
            .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
    };
    // No afterSequence: every kept event, no gap.
    write(&mut ws, json!({"type":"subscribe_attention","subId":"att"})).await;
    let first = read(&mut ws).await;
    assert_eq!((sequences(&first), gap_of(&first)), (vec![1, 2, 3], None));
    // Nothing pruned: contiguous events, no gap.
    add_attention(&host, 4, 4, "");
    let next = read(&mut ws).await;
    assert_eq!((sequences(&next), gap_of(&next)), (vec![4], None));
    // 5..=9 pruned (retention drops the oldest first, so 1..=9 go) before this live
    // subscription got them: exactly one gap, then the kept events, then contiguous events
    // without a gap.
    add_attention(&host, 5, 12, "");
    host.attention.lock().unwrap().retain(|e| e.sequence >= 10);
    host.attention_lost.lock().unwrap().push((1, 9));
    host.attention_seq.send_replace(12);
    let frames = attention_frames_before_a_command(&mut ws, "q1").await;
    let gaps: Vec<_> = frames.iter().filter_map(gap_of).collect();
    assert_eq!(gaps, [(5, 9)], "{frames:?}");
    let sent: Vec<u64> = frames.iter().flat_map(sequences).collect();
    assert_eq!(sent, [10, 11, 12]);
    add_attention(&host, 13, 13, "");
    let next = read(&mut ws).await;
    assert_eq!((sequences(&next), gap_of(&next)), (vec![13], None));
    // Sequences skipped without pruning (a block lost to a failed append or a restart: 14
    // and 15 were never events) are no gap: the store's oldest kept is the measure.
    add_attention(&host, 16, 16, "");
    let next = read(&mut ws).await;
    assert_eq!((sequences(&next), gap_of(&next)), (vec![16], None));
    // An explicit cursor below the retention floor (0 included) gets a gap to the oldest kept.
    host.attention.lock().unwrap().retain(|e| e.sequence >= 10);
    for (sub, after) in [("two", 2u64), ("zero", 0)] {
        write(
            &mut ws,
            json!({"type":"subscribe_attention","subId":sub,"afterSequence":after}),
        )
        .await;
        let frame = read(&mut ws).await;
        assert_eq!(frame["subId"], sub);
        assert_eq!(
            (sequences(&frame), gap_of(&frame)),
            (vec![10, 11, 12, 13, 16], Some((after + 1, 9)))
        );
    }
    // Every event after the cursor aged out: a gap with no events (up to the newest sequence
    // ever handed out), and nothing more until a new event.
    host.attention.lock().unwrap().clear();
    host.attention_lost.lock().unwrap().push((10, 16));
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"aged","afterSequence":12}),
    )
    .await;
    let aged = read(&mut ws).await;
    assert_eq!(aged["subId"], "aged");
    assert_eq!((sequences(&aged), gap_of(&aged)), (vec![], Some((13, 16))));
    // Without a cursor an emptied store sends nothing at all.
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"none"}),
    )
    .await;
    let quiet = attention_frames_before_a_command(&mut ws, "q2").await;
    assert!(
        !quiet
            .iter()
            .any(|f| f["subId"] == "none" || f["subId"] == "aged"),
        "{quiet:?}"
    );
}

/// Lane E decision on C5-22: a gap covers only lost events (removed by retention or dropped
/// from the store's queue), never numbers a lost reservation block skipped. A client at 1
/// whose event 1 aged out while a restart skipped 2..=128 gets no gap, then event 129; a
/// client at 1 whose event 2 was dropped from the queue gets gap {2, 2}, then event 3.
#[tokio::test]
async fn attention_gaps_follow_lost_events_not_skipped_numbers() {
    let gap_of = |frame: &Value| -> Option<(u64, u64)> {
        frame
            .get("gap")
            .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
    };
    let (_dir, host, url) = setup().await;
    host.serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 1, 1, "");
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"skip"}),
    )
    .await;
    assert_eq!(sequences(&read(&mut ws).await), [1]);
    // A restart skipped 2..=128 (never events); event 1 aged out; 129 is kept.
    host.attention.lock().unwrap().clear();
    host.attention_lost.lock().unwrap().push((1, 1));
    add_attention(&host, 129, 129, "");
    let next = read(&mut ws).await;
    assert_eq!((sequences(&next), gap_of(&next)), (vec![129], None));

    let (_dir2, host2, url2) = setup().await;
    host2
        .serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host2, 1, 3, "");
    // Event 2 was dropped from the store's queue.
    host2.attention.lock().unwrap().retain(|e| e.sequence != 2);
    host2.attention_lost.lock().unwrap().push((2, 2));
    let mut ws2 = connect(&url2).await;
    write(
        &mut ws2,
        json!({"type":"subscribe_attention","subId":"drop","afterSequence":1}),
    )
    .await;
    let frame = read(&mut ws2).await;
    assert_eq!((sequences(&frame), gap_of(&frame)), (vec![3], Some((2, 2))));
}

/// Review r1 (C5-22): a loss inside what would be one page is reported where it is (the page
/// stops before it: events 1, then gap {2, 2} with 3), and a drop after skipped numbers is a
/// gap only for the dropped number (1, then 129 with no gap for the skipped 2..=128, then gap
/// {130, 130} with 131).
#[tokio::test]
async fn attention_gaps_sit_where_events_were_lost() {
    let gap_of = |frame: &Value| -> Option<(u64, u64)> {
        frame
            .get("gap")
            .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
    };
    let (_dir, host, url) = setup().await;
    host.serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 1, 3, "");
    host.attention.lock().unwrap().retain(|e| e.sequence != 2);
    host.attention_lost.lock().unwrap().push((2, 2));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"in","afterSequence":0}),
    )
    .await;
    let first = read(&mut ws).await;
    assert_eq!((sequences(&first), gap_of(&first)), (vec![1], None));
    let second = read(&mut ws).await;
    assert_eq!(
        (sequences(&second), gap_of(&second)),
        (vec![3], Some((2, 2)))
    );

    let (_dir2, host2, url2) = setup().await;
    host2
        .serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host2, 1, 1, "");
    add_attention(&host2, 129, 131, "");
    host2
        .attention
        .lock()
        .unwrap()
        .retain(|e| e.sequence != 130);
    host2.attention_lost.lock().unwrap().push((130, 130));
    let mut ws2 = connect(&url2).await;
    write(
        &mut ws2,
        json!({"type":"subscribe_attention","subId":"skip","afterSequence":1}),
    )
    .await;
    let first = read(&mut ws2).await;
    assert_eq!((sequences(&first), gap_of(&first)), (vec![129], None));
    let second = read(&mut ws2).await;
    assert_eq!(
        (sequences(&second), gap_of(&second)),
        (vec![131], Some((130, 130)))
    );
}

/// P2-E's page_after (goat2 020a96eccc0): the next lost range is the gap even when only
/// never-used numbers lie between (position 5, range 1001..=1002, kept 1003: gap (1001, 1002)
/// with [1003]); a page can be a gap with no events, and the feed moves past it (ranges
/// 2..=3 and 10..=11, kept 12: gap (2, 3) alone, then gap (10, 11) with [12], each page
/// read once).
#[tokio::test]
async fn attention_gap_only_pages_move_the_position() {
    let gap_of = |frame: &Value| -> Option<(u64, u64)> {
        frame
            .get("gap")
            .map(|g| (g["from"].as_u64().unwrap(), g["to"].as_u64().unwrap()))
    };
    let (_dir, host, url) = setup().await;
    host.serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 1003, 1003, "");
    host.attention_lost.lock().unwrap().push((1001, 1002));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_attention","subId":"far","afterSequence":5}),
    )
    .await;
    let far = read(&mut ws).await;
    assert_eq!(
        (sequences(&far), gap_of(&far)),
        (vec![1003], Some((1001, 1002)))
    );

    let (_dir2, host2, url2) = setup().await;
    host2
        .serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host2, 12, 12, "");
    host2
        .attention_lost
        .lock()
        .unwrap()
        .extend([(2, 3), (10, 11)]);
    let mut ws2 = connect(&url2).await;
    write(
        &mut ws2,
        json!({"type":"subscribe_attention","subId":"two","afterSequence":1}),
    )
    .await;
    let frames = attention_frames_before_a_command(&mut ws2, "q").await;
    let seen: Vec<_> = frames.iter().map(|f| (sequences(f), gap_of(f))).collect();
    assert_eq!(
        seen,
        [(vec![], Some((2, 3))), (vec![12], Some((10, 11)))],
        "{frames:?}"
    );
    // Positions 1, 3 and 11 are each read once (the last read finds nothing new).
    assert_eq!(
        host2
            .attention_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        3
    );
}

/// Review (C5-22): a subscription without afterSequence drops the store's gap but still
/// moves past it: lost 1, skipped 2..=128, lost 129, kept 130 -> one frame [130], no gap
/// (the gap-only first page is skipped, never repeated).
#[tokio::test]
async fn attention_without_a_cursor_moves_past_a_gap_only_page() {
    let (_dir, host, url) = setup().await;
    host.serves_attention
        .store(true, std::sync::atomic::Ordering::SeqCst);
    add_attention(&host, 130, 130, "");
    host.attention_lost
        .lock()
        .unwrap()
        .extend([(1, 1), (129, 129)]);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_attention","subId":"all"})).await;
    let frames = attention_frames_before_a_command(&mut ws, "q").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(sequences(&frames[0]), [130]);
    assert!(frames[0].get("gap").is_none(), "{}", frames[0]);
}
