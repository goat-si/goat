use super::*;

/// Subscribes to thread "t" and reads up to the streaming snapshot ("hello").
pub(super) async fn subscribe_to_snapshot(ws: &mut Socket) {
    write(
        ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    loop {
        let v = read(ws).await;
        if v["type"] == "text_append" {
            assert_eq!(v["text"], "hello");
            return;
        }
    }
}

#[tokio::test]
async fn text_deltas_are_coalesced_per_item_with_utf16_offsets() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    // 100 deltas of one emoji (2 UTF-16 units each), sent at once.
    for i in 0..100u64 {
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 5 + 2 * i,
                text: "😀".into(),
            })
            .unwrap();
    }
    let (mut text, mut frames, mut next) = (String::new(), 0, 5u64);
    while text.chars().count() < 100 {
        let v = read(&mut ws).await;
        assert_eq!(v["type"], "text_append");
        assert_eq!(v["offset"], next, "offsets continue in UTF-16 units");
        let chunk = v["text"].as_str().unwrap();
        next += chunk.encode_utf16().count() as u64;
        text.push_str(chunk);
        frames += 1;
    }
    assert_eq!(text, "😀".repeat(100));
    assert!(frames <= 5, "{frames} frames for 100 deltas");
}

/// Item B (v1 CommandOutputHub.ts): the subscription snapshot is a replace append, and a
/// subscriber more than COMMAND_OUTPUT_BEHIND_UTF16 behind on a command's output gets the
/// command's tail (a replace from its base) instead of every append.
#[tokio::test]
async fn a_command_far_behind_gets_its_tail_as_a_replace() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    loop {
        let v = read(&mut ws).await;
        if v["type"] == "text_append" {
            assert_eq!(
                (v["offset"].as_u64(), v["replace"].as_bool()),
                (Some(0), Some(true))
            );
            break;
        }
    }
    let kind = goat2_contracts::ContentStreamKind::CommandOutput;
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("cmd"),
            stream_kind: kind,
            offset: 0,
            text: "start\n".into(),
        })
        .unwrap();
    let v = read(&mut ws).await;
    assert_eq!(
        (v["itemId"].as_str(), v["offset"].as_u64()),
        (Some("cmd"), Some(0))
    );
    assert_eq!(v.get("replace"), None, "an ordinary append");
    // One delta far larger than the far-behind threshold.
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("cmd"),
            stream_kind: kind,
            offset: 6,
            text: "y".repeat(100_000),
        })
        .unwrap();
    let tail = goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64;
    let base = 100_006 - tail;
    let first = read(&mut ws).await;
    assert_eq!(first["replace"], true);
    assert_eq!(first["offset"].as_u64(), Some(base));
    let mut text = first["text"].as_str().unwrap().to_owned();
    let mut next = base + text.encode_utf16().count() as u64;
    while (text.len() as u64) < tail {
        let v = read(&mut ws).await;
        assert_eq!(v["type"], "text_append");
        assert_eq!(v.get("replace"), None);
        assert_eq!(v["offset"].as_u64(), Some(next));
        let chunk = v["text"].as_str().unwrap();
        next += chunk.encode_utf16().count() as u64;
        text.push_str(chunk);
    }
    assert_eq!(text, "y".repeat(tail as usize), "exactly the tail");
    // Appends continue from the whole stream's length.
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("cmd"),
            stream_kind: kind,
            offset: 100_006,
            text: "end".into(),
        })
        .unwrap();
    let v = read(&mut ws).await;
    assert_eq!(
        (v["offset"].as_u64(), v["text"].as_str()),
        (Some(100_006), Some("end"))
    );
    assert_eq!(v.get("replace"), None);
    // resync_item answers with the tail from its base (base > 0), sliced to the limit.
    write(
        &mut ws,
        json!({"type":"resync_item","subId":"s","itemId":"cmd"}),
    )
    .await;
    let resync_base = 100_009 - tail;
    let first = read(&mut ws).await;
    assert_eq!(first["replace"], true);
    assert_eq!(first["offset"].as_u64(), Some(resync_base));
    let mut text = first["text"].as_str().unwrap().to_owned();
    while (text.encode_utf16().count() as u64) < tail {
        let v = read(&mut ws).await;
        assert_eq!(v.get("replace"), None);
        text.push_str(v["text"].as_str().unwrap());
    }
    assert!(text.ends_with("yend") && text.encode_utf16().count() as u64 == tail);
    // A repeated old delta whose overlap with the kept tail differs is a divergence: the
    // subscription resumes, which resends the host's snapshot as replace appends (this
    // fake's snapshot holds only "item").
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("cmd"),
            stream_kind: kind,
            // Starts below the subscription's kept tail (cut at the large delta, base
            // 100_006 - tail) and overlaps it by two units.
            offset: 100_006 - tail - 2,
            text: "zzzz".into(),
        })
        .unwrap();
    let resumed = loop {
        let v = read(&mut ws).await;
        if v["type"] == "text_append" {
            break v;
        }
    };
    assert_eq!(resumed["replace"], true, "{resumed}");
}

#[tokio::test]
async fn a_client_that_stops_reading_resumes_instead_of_an_unbounded_queue() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    // The client stops reading while about 8 MB of text streams.
    let chunk = "y".repeat(4096);
    for i in 0..2000u64 {
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 5 + i * 4096,
                text: chunk.clone(),
            })
            .unwrap();
        if i % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    // Reading again: the subscription resumes from the client's last line instead of
    // delivering everything queued, and without a thread_reset (PRD perf.md #14 invariant 6).
    let mut bytes = 0usize;
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let raw = msg.to_text().unwrap();
        bytes += raw.len();
        let v: Value = serde_json::from_str(raw).unwrap();
        assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
        if v["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(
        bytes < 2 * 1024 * 1024,
        "{bytes} bytes delivered for 8 MB of deltas"
    );
    // The connection itself still answers.
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p","threadId":"t","before":2,"limit":1}),
    )
    .await;
    loop {
        let v = read(&mut ws).await;
        if v["reqId"] == "p" {
            break;
        }
    }
}

#[tokio::test]
async fn a_replay_larger_than_the_cap_still_catches_up() {
    // A thread whose replay alone is over the queue cap: the reset's replay goes out whole
    // instead of dropping its own frames and resetting forever.
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 4 * 1024,
        ..WsOptions::default()
    })
    .await;
    let id = ThreadId::from("t");
    for _ in 0..400 {
        host.store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
    }
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let (mut resets, mut events) = (0, 0);
    // Bounded: on the old behaviour this loops on resets and never catches up.
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let v = read(&mut ws).await;
            match v["type"].as_str() {
                Some("thread_reset") => resets += 1,
                Some("thread_event") => events += 1,
                Some("thread_caught_up") => break,
                _ => {}
            }
        }
    })
    .await
    .expect("caught up");
    assert_eq!(resets, 0);
    assert!(events >= 400, "{events} lines replayed");
}

#[tokio::test]
async fn live_frames_after_a_replay_larger_than_the_cap_do_not_reset_it() {
    // The replay is far over the cap and the thread keeps streaming: the first live frames
    // after it must not count the unread replay against the cap (review: 47 resets in 5 s).
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 32 * 1024,
        ..WsOptions::default()
    })
    .await;
    let id = ThreadId::from("t");
    for _ in 0..1000 {
        host.store
            .append(
                &id,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title: Some("t".repeat(150)),
                    ..Default::default()
                }))],
            )
            .unwrap();
    }
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let producer = {
        let host = host.clone();
        tokio::spawn(async move {
            for i in 0..600u64 {
                // A new item each time (offset 0): the fake host's snapshot never holds it.
                let _ = host.lines.send(ThreadLive::Text {
                    stream: 1,
                    item_id: ItemId::new(format!("live{i}")),
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    offset: 0,
                    text: "z".into(),
                });
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
    };
    let (mut resets, mut caught_up) = (0, 0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline {
        let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_millis(500), ws.next()).await
        else {
            continue;
        };
        let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        match v["type"].as_str() {
            Some("thread_reset") => resets += 1,
            Some("thread_caught_up") => caught_up += 1,
            _ => {}
        }
    }
    producer.abort();
    assert_eq!((resets, caught_up), (0, 1));
}

/// Jun's Dev report ("The host did not send its provider list for the refresh."): the web
/// port reads the refresh answer as "the refreshed list is here". The fake publishes the list
/// and answers at once; on this single-threaded runtime the command task would send its answer
/// before the subscription task runs, unless the answer waits for every providers subscription
/// to send the current list first (each subscription's task is the only sender of its frames,
/// so a list never arrives after a newer one: item 3 review r2 P1).
#[tokio::test]
async fn a_refresh_answer_comes_after_the_refreshed_list() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_providers","subId":"p"})).await;
    for round in 0..3 {
        let req = format!("rf{round}");
        write(
            &mut ws,
            json!({"type":"refresh_providers","reqId":req,"clientRequestId":req}),
        )
        .await;
        let mut before = Vec::new();
        let answer = loop {
            let v = read(&mut ws).await;
            if v["type"] == "command_result" && v["reqId"] == req {
                break v;
            }
            before.push(v);
        };
        assert_eq!(answer["ok"], true, "{answer}");
        assert!(
            before.iter().any(|f| f["type"] == "providers"
                && f["subId"] == "p"
                && f["providers"] == json!([])),
            "round {round}: no providers frame before the answer: {before:?}"
        );
    }
}

/// Review round 4 P1: deltas larger than a flush piece went out as bursts without any
/// bound, so a client that stopped reading queued everything (41 MB at a 64 KB cap).
#[tokio::test]
async fn a_client_that_stops_reading_large_deltas_resumes_too() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let chunk = "y".repeat(20 * 1024);
    for i in 0..400u64 {
        host.lines
            .send(ThreadLive::Text {
                stream: 1,
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 5 + i * 20 * 1024,
                text: chunk.clone(),
            })
            .unwrap();
        // Past the 25 ms coalescing window, so every flush is one large item.
        if i % 4 == 0 {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
    let mut bytes = 0usize;
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let raw = msg.to_text().unwrap();
        bytes += raw.len();
        let v: Value = serde_json::from_str(raw).unwrap();
        assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
        if v["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(
        bytes < 2 * 1024 * 1024,
        "{bytes} bytes delivered for 8 MB of large deltas"
    );
}
