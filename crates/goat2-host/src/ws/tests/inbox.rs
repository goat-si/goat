use super::*;

pub(super) fn inbox_ids(frame: &Value) -> Vec<String> {
    frame["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_owned())
        .collect()
}

/// Frames until the answer to a stop_thread sent now, after giving the inbox task time to
/// send anything it would: the inbox frames among them.
pub(super) async fn inbox_frames_before_a_command(ws: &mut Socket, req: &str) -> Vec<Value> {
    tokio::time::sleep(Duration::from_millis(100)).await;
    write(
        ws,
        json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
    )
    .await;
    let mut inbox = Vec::new();
    loop {
        let v = read(ws).await;
        if v["type"] == "command_result" && v["reqId"] == req {
            return inbox;
        }
        if v["type"] == "inbox" {
            inbox.push(v);
        }
    }
}

/// subscribe_inbox (docs/structure/71 I-1): the current list at once, one frame per published
/// change, nothing for a list equal to the one sent, one subscription per subId (a repeat
/// replaces it) and nothing after unsubscribe.
#[tokio::test]
async fn inbox_sends_the_list_then_each_change_once_per_subscription() {
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    let first = read(&mut ws).await;
    assert_eq!(
        (&first["type"], &first["subId"]),
        (&json!("inbox"), &json!("in"))
    );
    assert_eq!(inbox_ids(&first), ["d1"]);
    let parsed: HostFrame = serde_json::from_value(first.clone()).unwrap();
    assert!(
        matches!(parsed, HostFrame::Inbox { ref items, .. } if items.len() == 1),
        "{first}"
    );

    let _ = host.inbox.send_replace(Ok(Arc::new(
        vec![decision("d2", ""), decision("d1", "")].into(),
    )));
    let changed = read(&mut ws).await;
    assert_eq!(inbox_ids(&changed), ["d2", "d1"]);
    assert!(
        inbox_frames_before_a_command(&mut ws, "q1")
            .await
            .is_empty()
    );

    // An equal list (a new value with the same items) sends nothing.
    let _ = host.inbox.send_replace(Ok(Arc::new(
        vec![decision("d2", ""), decision("d1", "")].into(),
    )));
    assert!(
        inbox_frames_before_a_command(&mut ws, "q2")
            .await
            .is_empty(),
        "an unchanged list was sent again"
    );

    // A second subscribe_inbox with the same subId replaces the first: one current list,
    // then one frame per change.
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    let again = read(&mut ws).await;
    assert_eq!(inbox_ids(&again), ["d2", "d1"]);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d2", "")].into())));
    let frames = inbox_frames_before_a_command(&mut ws, "q3").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(inbox_ids(&frames[0]), ["d2"]);

    write(&mut ws, json!({"type":"unsubscribe","subId":"in"})).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = host.inbox.send_replace(Ok(Arc::new(Vec::new().into())));
    assert!(
        inbox_frames_before_a_command(&mut ws, "q4")
            .await
            .is_empty(),
        "an inbox frame after unsubscribe"
    );
}

/// A host that serves no inbox (watch_inbox None) refuses subscribe_inbox with its subId, as
/// before the feed; subscribe_attention stays refused (lane P2-E's slice 5).
#[tokio::test]
async fn inbox_without_a_feed_is_refused_with_its_sub_id() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    for (frame, sub) in [
        (json!({"type":"subscribe_inbox","subId":"in"}), "in"),
        (json!({"type":"subscribe_attention","subId":"att"}), "att"),
    ] {
        write(&mut ws, frame).await;
        let err = read(&mut ws).await;
        assert_eq!(err["type"], "error", "{err}");
        assert_eq!(err["code"], "not_available", "{err}");
        assert_eq!(err["subId"], sub, "{err}");
    }
}

/// A client that stops reading while the inbox changes 300 times gets the newest list once
/// it reads again, never the backlog: each frame is a whole list, so the feed waits for the
/// queue to drain and skips the lists published meanwhile.
#[tokio::test]
async fn a_slow_inbox_client_gets_the_latest_list_not_a_backlog() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect_slow_reader(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert!(inbox_ids(&read(&mut ws).await).is_empty());
    // About 16 KB per list, 4.8 MB in all while the client does not read.
    let pad = "x".repeat(16 * 1024);
    const VERSIONS: usize = 300;
    for v in 0..VERSIONS {
        let _ = host.inbox.send_replace(Ok(Arc::new(
            vec![decision(&format!("v{v:03}"), &pad)].into(),
        )));
        // Time for the subscription task to see each list: without its drain wait it would
        // queue every one.
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let last = format!("v{:03}", VERSIONS - 1);
    let mut seen = Vec::new();
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("the newest list never arrived")
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        if frame["type"] != "inbox" {
            continue;
        }
        let ids = inbox_ids(&frame);
        assert_eq!(ids.len(), 1, "{ids:?}");
        seen.push(ids[0].clone());
        if ids[0] == last {
            break;
        }
    }
    assert!(
        seen.windows(2).all(|w| w[0] < w[1]),
        "lists out of order: {seen:?}"
    );
    assert!(
        seen.len() < VERSIONS / 4,
        "{} of {VERSIONS} lists were queued for a client that did not read",
        seen.len()
    );
    assert!(inbox_frames_before_a_command(&mut ws, "q").await.is_empty());
}

/// Lane E decision (until lane C's chunked inbox contract): a list whose frame is larger than
/// a WebSocket message is never sent and never cut; the subscription is told once with
/// not_available, and the next list that fits goes out as usual.
#[tokio::test]
async fn an_inbox_too_large_for_one_frame_is_refused_not_sent() {
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert!(inbox_ids(&read(&mut ws).await).is_empty());
    // 600 items of 16 KB: about 9.6 MB, over the 8 MiB message cap.
    let pad = "x".repeat(16 * 1024);
    let huge: Vec<_> = (0..600).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let _ = host.inbox.send_replace(Ok(Arc::new(huge.clone().into())));
    let refused = read(&mut ws).await;
    assert_eq!(
        refused["type"],
        "error",
        "{}",
        &refused.to_string()[..200.min(refused.to_string().len())]
    );
    assert_eq!(refused["subId"], "in");
    assert_eq!(refused["code"], "not_available");
    assert_eq!(
        refused["message"],
        "the inbox is too large to send in one frame"
    );
    // Still too large (another change): no second refusal, no frame.
    let mut bigger = huge;
    bigger.push(decision("h600", &pad));
    let _ = host.inbox.send_replace(Ok(Arc::new(bigger.into())));
    let frames = inbox_frames_before_a_command(&mut ws, "q1").await;
    assert!(frames.is_empty(), "{} inbox frames", frames.len());
    // A list that fits goes out again.
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("small", "")].into())));
    let back = read(&mut ws).await;
    assert_eq!(back["type"], "inbox");
    assert_eq!(inbox_ids(&back), ["small"]);
}

/// C5-20: `subscribe_inbox` with `acceptParts: true` splits snapshots exceeding 1 MiB into
/// back-to-back `part` frames at `INBOX_PART_MAX_BYTES`, preserves exact item order across
/// snapshots with distinct `snapshotId`s, and never cuts a single oversized item.
#[tokio::test]
async fn subscribe_inbox_with_accept_parts_chunks_large_snapshots_at_one_mib() {
    // One deadline per phase, never per frame: a loaded machine serializes the whole
    // snapshot before its first part goes out.
    const PHASE: Duration = Duration::from_secs(30);
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    let phase = tokio::time::Instant::now() + PHASE;
    let first = read_by(&mut ws, phase, || "no first list".into()).await;
    assert_eq!(first["type"], "inbox");
    assert!(first.get("part").is_none());
    assert!(inbox_ids(&first).is_empty());

    // 1. 600 items of 16 KB (~9.6 MB, over the 8 MiB single-frame limit) chunked at 1 MiB.
    let pad = "x".repeat(16 * 1024);
    let huge: Vec<_> = (0..600).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let _ = host.inbox.send_replace(Ok(Arc::new(huge.into())));

    let mut parts = Vec::new();
    let phase = tokio::time::Instant::now() + PHASE;
    loop {
        let frame = read_by(&mut ws, phase, || {
            "the 600-item snapshot did not finish".into()
        })
        .await;
        assert_eq!(frame["type"], "inbox", "{frame}");
        assert_eq!(frame["subId"], "in");
        let last = frame["part"]["last"].as_bool().expect("part.last");
        parts.push(frame);
        if last {
            break;
        }
    }
    assert!(parts.len() >= 9, "expected >= 9 parts, got {}", parts.len());
    let snap1 = parts[0]["part"]["snapshotId"].as_str().unwrap().to_owned();
    let mut collected = Vec::new();
    for (idx, frame) in parts.iter().enumerate() {
        assert_eq!(frame["part"]["snapshotId"], snap1);
        assert_eq!(frame["part"]["index"].as_u64(), Some(idx as u64));
        assert_eq!(
            frame["part"]["last"].as_bool(),
            Some(idx + 1 == parts.len())
        );
        let items_bytes = serde_json::to_string(&frame["items"]).unwrap().len();
        assert!(
            items_bytes <= limits::INBOX_PART_MAX_BYTES,
            "part {idx} items exceeded 1 MiB: {items_bytes}"
        );
        let ids = inbox_ids(frame);
        assert!(!ids.is_empty(), "non-empty list must not emit empty part");
        collected.extend(ids);
    }
    let expected: Vec<String> = (0..600).map(|n| format!("h{n}")).collect();
    assert_eq!(collected, expected);

    // 2. A single item larger than 1 MiB travels alone in its own part (never cut), with a
    // fresh snapshotId never reused from snapshot 1.
    let giant_pad = "z".repeat(limits::INBOX_PART_MAX_BYTES + 1024);
    let _ = host.inbox.send_replace(Ok(Arc::new(
        vec![
            decision("before", "a"),
            decision("giant", &giant_pad),
            decision("after", "b"),
        ]
        .into(),
    )));
    let mut giant_parts = Vec::new();
    let phase = tokio::time::Instant::now() + PHASE;
    loop {
        let frame = read_by(&mut ws, phase, || {
            "the giant-item snapshot did not finish".into()
        })
        .await;
        assert_eq!(frame["type"], "inbox");
        let last = frame["part"]["last"].as_bool().expect("part.last");
        giant_parts.push(frame);
        if last {
            break;
        }
    }
    assert_eq!(giant_parts.len(), 3);
    let snap2 = giant_parts[0]["part"]["snapshotId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(snap1, snap2, "snapshotId must never repeat");
    assert_eq!(inbox_ids(&giant_parts[0]), ["before"]);
    assert_eq!(inbox_ids(&giant_parts[1]), ["giant"]);
    assert_eq!(inbox_ids(&giant_parts[2]), ["after"]);

    // 3. A part over the host frame cap ends the snapshot and the subscription (C5-28 rule 4):
    // an_inbox_part_over_the_cap_ends_the_snapshot_and_the_subscription.
}

/// An inbox frame joined from shared items JSON ([inbox_frame]) is the frame serde writes,
/// whole or as a part, with and without C5-31 `unreadable`, for ids that hold quotes,
/// backslashes, the `"items":[]` key itself and control characters.
#[test]
fn an_inbox_frame_joined_from_shared_items_is_the_serialized_frame() {
    let items = vec![decision("d1", ""), decision("d2", "\"items\":[]\\")];
    let shared: Arc<str> = serde_json::to_string(&items).unwrap().into();
    let part = goat2_contracts::InboxPart {
        snapshot_id: "s-1".into(),
        index: 2,
        last: true,
    };
    for sub_id in ["in", "\"items\":[]", "a\\", "x\"y", "\u{fc}\u{1}\n", ""] {
        let damaged = crate::core::inbox_feed::unreadable_of(vec![ThreadId::new(r#"t"items":[]"#)]);
        for (part, unreadable) in [
            (None, None),
            (Some(part.clone()), None),
            (None, damaged.clone()),
            (Some(part.clone()), damaged),
        ] {
            let expected = serde_json::to_string(&HostFrame::Inbox {
                sub_id: sub_id.into(),
                items: items.clone(),
                part: part.clone(),
                unreadable: unreadable.clone(),
            })
            .unwrap();
            let frame = inbox_frame(sub_id, part, unreadable, &shared).expect("an inbox frame");
            assert!(matches!(frame.body, Body::Inbox { .. }));
            assert_eq!(frame.len(), expected.len());
            assert_eq!(frame.into_text(), expected, "subId {sub_id:?}");
        }
    }
}

/// Eight subscriptions (half with acceptParts) to a 3 MB inbox, each on its own connection
/// queue that nobody reads: the list is serialized once, every queued frame shares that one
/// copy of its items, and the bytes held stay at one list plus its parts however many
/// subscriptions there are; the frames still read as the list in order.
#[tokio::test]
async fn many_subscriptions_to_a_large_inbox_share_one_copy_of_it() {
    const SUBSCRIPTIONS: usize = 8;
    let pad = "x".repeat(16 * 1024);
    let items: Vec<_> = (0..200).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let list_bytes = serde_json::to_string(&items).unwrap().len();
    assert!(list_bytes > 3 * limits::INBOX_PART_MAX_BYTES && list_bytes < INBOX_FRAME_MAX_BYTES);
    let (feed, _) = tokio::sync::watch::channel(Ok(Arc::new(items.into())));
    let wires = Arc::new(InboxWires::default());
    let mut queues = Vec::new();
    let mut tasks = Vec::new();
    for n in 0..SUBSCRIPTIONS {
        let (raw, rx) = mpsc::unbounded_channel();
        let tx = Tx::new(raw, 64 << 20).for_subscription();
        let sub = inbox(
            feed.subscribe(),
            tx,
            format!("s{n}"),
            n % 2 == 0,
            wires.clone(),
        );
        tasks.push(tokio::spawn(sub));
        queues.push(rx);
    }
    // (items JSON pointer, bytes) of every frame by its place in the snapshot, and the bytes
    // each frame holds of its own (ids and part fields).
    let mut shared: HashMap<(bool, usize), (*const u8, usize)> = HashMap::new();
    let (mut own_bytes, mut wire_bytes) = (0, 0);
    for (n, rx) in queues.iter_mut().enumerate() {
        let parts = n % 2 == 0;
        let mut ids = Vec::new();
        for index in 0.. {
            let out = tokio::time::timeout(Duration::from_secs(30), rx.recv())
                .await
                .expect("a frame")
                .expect("open");
            let Body::Inbox { head, items, tail } = &out.body else {
                panic!("subscription {n} queued its own copy of the list: {out:?}");
            };
            let at = shared
                .entry((parts, index))
                .or_insert((items.as_ptr(), items.len()));
            assert_eq!(
                *at,
                (items.as_ptr(), items.len()),
                "subscription {n}, frame {index}"
            );
            own_bytes += head.len() + tail.len();
            wire_bytes += out.len();
            let frame: Value = serde_json::from_str(&out.into_text()).unwrap();
            assert_eq!(frame["subId"], format!("s{n}"));
            ids.extend(inbox_ids(&frame));
            if !parts || frame["part"]["last"] == true {
                assert_eq!(parts, frame.get("part").is_some(), "{n}");
                break;
            }
        }
        let expected: Vec<String> = (0..200).map(|n| format!("h{n}")).collect();
        assert_eq!(ids, expected, "subscription {n}");
    }
    assert_eq!(
        wires.built.load(Ordering::SeqCst),
        1,
        "the list is serialized once"
    );
    assert!(
        shared.len() > 3,
        "the parts subscriptions got parts: {}",
        shared.len()
    );
    let held = shared.values().map(|(_, bytes)| bytes).sum::<usize>() + own_bytes;
    assert!(wire_bytes >= SUBSCRIPTIONS * list_bytes);
    assert!(
        held <= 2 * list_bytes + 64 * 1024,
        "{held} bytes held for {SUBSCRIPTIONS} subscriptions to a {list_bytes}-byte list"
    );
    for task in tasks {
        task.abort();
    }
}

/// C5-30: a failed inbox read is one store_error for the subscription, which stays open; a
/// failure that changes kind in the same episode sends nothing more; the next list read goes
/// out; a later failure is a new episode with its own store_error.
#[tokio::test]
async fn an_unreadable_inbox_is_one_store_error_and_the_subscription_stays_open() {
    use crate::bot::decisions::InboxError;
    use crate::core::inbox_feed::InboxReadFailed;
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert_eq!(inbox_ids(&read(&mut ws).await), ["d1"]);

    let _ = host
        .inbox
        .send_replace(Err(InboxReadFailed::Read(InboxError::Log)));
    let failed = read(&mut ws).await;
    assert_eq!(
        (&failed["type"], &failed["subId"], &failed["code"]),
        (&json!("error"), &json!("in"), &json!("store_error")),
        "{failed}"
    );
    let _ = host
        .inbox
        .send_replace(Err(InboxReadFailed::Read(InboxError::Fold)));
    let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
    assert!(
        frames_of_in_before_a_command(&mut ws, "q1")
            .await
            .is_empty()
    );

    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d2", "")].into())));
    let frames = frames_of_in_before_a_command(&mut ws, "q2").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(inbox_ids(&frames[0]), ["d2"]);

    let _ = host
        .inbox
        .send_replace(Err(InboxReadFailed::Read(InboxError::Log)));
    let frames = frames_of_in_before_a_command(&mut ws, "q3").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(frames[0]["code"], "store_error");
}

/// C5-31: the threads a list leaves out ride on every whole list; absent when every thread
/// was read.
#[tokio::test]
async fn inbox_unreadable_rides_on_the_whole_list_and_is_absent_when_every_thread_reads() {
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert!(read(&mut ws).await.get("unreadable").is_none());
    let damaged =
        crate::core::inbox_feed::unreadable_of(vec![ThreadId::new("b"), ThreadId::new("a")]);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(crate::core::inbox_feed::InboxList {
            items: vec![decision("d1", "")],
            unreadable: damaged,
        })));
    let frame = read(&mut ws).await;
    assert_eq!(inbox_ids(&frame), ["d1"]);
    assert_eq!(
        frame["unreadable"],
        json!({"threadIds":["a","b"],"total":2})
    );
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let frame = read(&mut ws).await;
    assert_eq!(inbox_ids(&frame), ["d1"]);
    assert!(frame.get("unreadable").is_none(), "{frame}");
}

/// C5-31 with C5-20: a split snapshot carries unreadable on its last part only.
#[tokio::test]
async fn inbox_unreadable_rides_only_on_the_last_part() {
    const PHASE: Duration = Duration::from_secs(30);
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    let phase = tokio::time::Instant::now() + PHASE;
    read_by(&mut ws, phase, || "no first list".into()).await;
    let pad = "x".repeat(16 * 1024);
    let items: Vec<_> = (0..200).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(crate::core::inbox_feed::InboxList {
            items,
            unreadable: crate::core::inbox_feed::unreadable_of(vec![ThreadId::new("a")]),
        })));
    let phase = tokio::time::Instant::now() + PHASE;
    let mut parts = Vec::new();
    loop {
        let frame = read_by(&mut ws, phase, || "the snapshot did not finish".into()).await;
        let last = frame["part"]["last"].as_bool().expect("a part");
        parts.push(frame);
        if last {
            break;
        }
    }
    assert!(parts.len() > 1, "split into parts");
    let (last, rest) = parts.split_last().unwrap();
    assert_eq!(last["unreadable"], json!({"threadIds":["a"],"total":1}));
    assert!(rest.iter().all(|p| p.get("unreadable").is_none()));
}

/// C5-30 (lane F clears its "couldn't refresh" state on it): after a failure, the list read
/// next is sent even when it equals the one sent before the failure.
#[tokio::test]
async fn a_recovered_list_equal_to_the_last_one_is_sent_again() {
    use crate::core::inbox_feed::InboxReadFailed;
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    assert_eq!(inbox_ids(&read(&mut ws).await), ["d1"]);
    let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
    assert_eq!(read(&mut ws).await["code"], "store_error");
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    let frames = frames_of_in_before_a_command(&mut ws, "q1").await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(inbox_ids(&frames[0]), ["d1"]);
}

/// The same for a list sent in parts: the recovered list goes out again whole, as a new
/// snapshot.
#[tokio::test]
async fn a_recovered_split_list_equal_to_the_last_one_is_sent_again_as_a_new_snapshot() {
    use crate::core::inbox_feed::InboxReadFailed;
    const PHASE: Duration = Duration::from_secs(30);
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let pad = "x".repeat(16 * 1024);
    let list: Vec<_> = (0..200).map(|n| decision(&format!("h{n}"), &pad)).collect();
    let _ = host.inbox.send_replace(Ok(Arc::new(list.clone().into())));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    async fn snapshot(ws: &mut Socket) -> (String, Vec<String>) {
        let phase = tokio::time::Instant::now() + PHASE;
        let mut ids = Vec::new();
        loop {
            let frame = read_by(ws, phase, || "the snapshot did not finish".into()).await;
            let id = frame["part"]["snapshotId"]
                .as_str()
                .expect("a part")
                .to_owned();
            ids.extend(inbox_ids(&frame));
            if frame["part"]["last"] == true {
                return (id, ids);
            }
        }
    }
    let (first, ids) = snapshot(&mut ws).await;
    assert_eq!(ids.len(), 200);
    let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
    assert_eq!(read(&mut ws).await["code"], "store_error");
    let _ = host.inbox.send_replace(Ok(Arc::new(list.into())));
    let (again, ids_again) = snapshot(&mut ws).await;
    assert_ne!(first, again, "a new snapshot");
    assert_eq!(ids_again, ids);
}

/// A snapshot's wire form lives only while a subscription holds it: once the subscription
/// has moved on to a newer list, and once it has ended, the earlier wire is freed without
/// waiting for another lookup.
#[tokio::test]
async fn a_snapshots_wire_is_freed_once_no_subscription_holds_it() {
    let a: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("a", "")].into());
    let (feed, _) = tokio::sync::watch::channel(Ok(a.clone()));
    let wires = Arc::new(InboxWires::default());
    let (raw, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw, 1 << 20).for_subscription();
    let task = tokio::spawn(inbox(
        feed.subscribe(),
        tx,
        "in".into(),
        false,
        wires.clone(),
    ));
    let next = |rx: &mut mpsc::UnboundedReceiver<Outgoing>| {
        let frame = rx.try_recv().map(|out| out.into_text());
        frame.ok()
    };
    async fn freed(wire: &std::sync::Weak<InboxWireCell>) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while wire.strong_count() > 0 {
            assert!(Instant::now() < deadline, "the wire was kept");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while next(&mut rx).is_none() {
        assert!(Instant::now() < deadline, "no first list");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let wire_a = Arc::downgrade(&wires.wire(&a).expect("a's wire"));
    drop(a);
    let b: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("b", "")].into());
    let _ = feed.send_replace(Ok(b.clone()));
    freed(&wire_a).await;
    let wire_b = Arc::downgrade(&wires.wire(&b).expect("b's wire"));
    task.abort();
    let _ = task.await;
    freed(&wire_b).await;
}

/// A client that subscribes while the inbox cannot be read gets store_error, never an empty
/// list, then the list once it is read.
#[tokio::test]
async fn a_subscriber_during_a_failure_gets_store_error_then_the_list() {
    use crate::core::inbox_feed::InboxReadFailed;
    let (_dir, host, url) = setup().await;
    host.serves_inbox.store(true, Ordering::SeqCst);
    let _ = host.inbox.send_replace(Err(InboxReadFailed::Failed));
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_inbox","subId":"in"})).await;
    let frames = frames_of_in_before_a_command(&mut ws, "q1").await;
    assert_eq!(types(&frames), ["error"], "{frames:?}");
    assert_eq!(frames[0]["code"], "store_error");
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("d1", "")].into())));
    assert_eq!(inbox_ids(&read(&mut ws).await), ["d1"]);
}

/// [InboxWires] keeps a snapshot's wire only while something holds the snapshot.
#[test]
fn an_inbox_wire_is_released_with_its_snapshot() {
    let wires = InboxWires::default();
    let first: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("d1", "")].into());
    let wire = wires.wire(&first).expect("a wire");
    assert!(Arc::ptr_eq(
        &wire,
        &wires.wire(&first).expect("the same wire")
    ));
    drop(first);
    let second: crate::core::inbox_feed::InboxItems = Arc::new(vec![decision("d2", "")].into());
    wires.wire(&second).expect("a wire");
    assert_eq!(
        wires.wires.lock().unwrap().len(),
        1,
        "the first snapshot's entry is gone"
    );
    assert_eq!(wires.built.load(Ordering::SeqCst), 2);
}

/// C5-20: a snapshot in parts is never abandoned: a list published while one is on its way
/// comes after that snapshot's last part, with no other inbox frame of the subscription in
/// between. One deadline per phase (no per-frame timeout).
#[tokio::test]
async fn an_inbox_snapshot_in_parts_is_finished_before_the_next_list() {
    const PHASE: Duration = Duration::from_secs(30);
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    let phase = tokio::time::Instant::now() + PHASE;
    let first = read_by(&mut ws, phase, || "no first list".into()).await;
    assert!(inbox_ids(&first).is_empty());
    let pad = "x".repeat(16 * 1024);
    let _ = host.inbox.send_replace(Ok(Arc::new(
        (0..300)
            .map(|n| decision(&format!("a{n:03}"), &pad))
            .collect::<Vec<_>>()
            .into(),
    )));
    let phase = tokio::time::Instant::now() + PHASE;
    let part0 = read_by(&mut ws, phase, || "no first part".into()).await;
    assert_eq!(part0["part"]["index"], 0, "{}", part0["part"]);
    assert_eq!(part0["part"]["last"], false);
    let snapshot = part0["part"]["snapshotId"].clone();
    // B is published while A's other parts are on their way.
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("b", "")].into())));
    let mut a_ids = inbox_ids(&part0);
    let mut next = 1;
    loop {
        let frame = read_by(&mut ws, phase, || "A never finished".into()).await;
        assert_eq!(frame["type"], "inbox", "{frame}");
        assert_eq!(frame["part"]["snapshotId"], snapshot, "A was interrupted");
        assert_eq!(frame["part"]["index"], next, "A's parts out of order");
        a_ids.extend(inbox_ids(&frame));
        next += 1;
        if frame["part"]["last"] == true {
            break;
        }
    }
    assert_eq!(a_ids.len(), 300);
    let b = read_by(&mut ws, phase, || "B never came".into()).await;
    assert_eq!(b["type"], "inbox", "{b}");
    assert_ne!(b["part"]["snapshotId"], snapshot);
    assert_eq!(inbox_ids(&b), ["b"]);
}
