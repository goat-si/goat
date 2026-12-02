use super::*;

#[tokio::test]
async fn replay_deduplicates_buffered_live_lines_and_none_replays() {
    let (_dir, host, url) = setup().await;
    host.inject_line
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    assert_eq!(read(&mut ws).await["line"]["seq"], 1);
    assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
    assert_eq!(read(&mut ws).await["offset"], 0);
    let result = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::default())],
        )
        .unwrap();
    host.lines
        .send(ThreadLive::Line(Arc::new(result.lines[0].clone())))
        .unwrap();
    assert_eq!(read(&mut ws).await["line"]["seq"], 2);
}
/// Perf review r5 P3: a live log line larger than the room left always went through the
/// capped sender, dropped, and forced a reset and a replay on a client that keeps up.
#[tokio::test]
async fn a_large_live_line_reaches_a_client_that_keeps_up_without_a_reset() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 16 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let result = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                input_id: goat2_contracts::InputId::new("in_large"),
                from: goat2_contracts::InputSource::User,
                kind: None,
                source: None,
                request_hash: None,
                mode: goat2_contracts::InputMode::Followup,
                text: "w".repeat(40 * 1024),
                attachments: Vec::new(),
                client_request_id: "large".into(),
                starts_run: false,
            })],
        )
        .unwrap();
    let seq = result.lines[0].seq;
    assert!(serde_json::to_string(&result.lines[0]).unwrap().len() > 32 * 1024);
    host.lines
        .send(ThreadLive::Line(Arc::new(result.lines[0].clone())))
        .unwrap();
    loop {
        let v = read(&mut ws).await;
        assert_ne!(v["type"], "thread_reset", "no reset for one large line");
        if v["type"] == "thread_event" && v["line"]["seq"] == seq {
            break;
        }
    }
}

/// Perf review r5 P3: each resync answer queued the whole item outside the cap, so a client
/// that kept asking without reading grew the queue without bound. Past the room for an
/// answer the subscription resumes (its burst carries the item's snapshot), never resets.
#[tokio::test]
async fn repeated_resync_requests_without_reading_resume_instead_of_queueing() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let big = "r".repeat(20 * 1024);
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("item"),
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            offset: 5,
            text: big.clone(),
        })
        .unwrap();
    let mut got = 0;
    while got < big.len() {
        let v = read(&mut ws).await;
        if v["type"] == "text_append" {
            got += v["text"].as_str().unwrap().len();
        }
    }
    // The client stops reading and asks for the item 300 times (about 6 MB of answers).
    for _ in 0..300 {
        write(
            &mut ws,
            json!({"type":"resync_item","subId":"s","itemId":"item"}),
        )
        .await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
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
        "{bytes} bytes for 300 resync answers"
    );
    // The resume's burst carries the item's snapshot (offset 0), the answer to the request.
    let snapshot = read(&mut ws).await;
    assert_eq!(
        (snapshot["type"].as_str(), snapshot["offset"].as_u64()),
        (Some("text_append"), Some(0))
    );
}

#[test]
fn utf16_snapshot_deduplication() {
    assert!(text_matches_at("A😀B", 1, "😀"));
    assert!(!text_matches_at("A😀B", 1, "X"));
    assert!(!text_matches_at("A😀B", 4, "C"));
}
#[tokio::test]
async fn slow_command_does_not_block_subscriptions() {
    let (_dir, _host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"rename_thread","reqId":"slow","clientRequestId":"slow-key","threadId":"t","title":"x"}),
    )
    .await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    assert_eq!(read(&mut ws).await["type"], "card_changed");
    assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
    assert_eq!(read(&mut ws).await["reqId"], "slow");
}
#[tokio::test]
async fn ping_timeout_excludes_host_stall() {
    let (_dir, host, _url) = setup().await;
    host.stalled_ms
        .store(1000, std::sync::atomic::Ordering::SeqCst);
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let app = router_with(
        host.clone(),
        WsOptions {
            ping_interval: Duration::from_millis(30),
            ..WsOptions::default()
        },
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = connect(&format!("ws://{addr}/ws")).await;
    for _ in 0..4 {
        assert_eq!(read_with_pings(&mut ws).await["type"], "ping");
    }
    host.stalled_ms
        .store(0, std::sync::atomic::Ordering::SeqCst);
    let message = tokio::time::timeout(Duration::from_secs(1), ws.next())
        .await
        .unwrap();
    assert!(
        message.is_none()
            || matches!(message, Some(Err(_)))
            || matches!(message, Some(Ok(ClientMessage::Close(_))))
    );
}
#[tokio::test]
async fn checkpoint_is_first_replayed_line() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    host.store
        .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
        .unwrap();
    // The store writes a checkpoint after every run.finished (seq 6 here).
    let run: goat2_contracts::RunId = "run_1".into();
    host.store
        .append(
            &id,
            vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: run.clone(),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
    host.store
        .append(
            &id,
            vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                stopped_by: None,
                run_id: run,
                outcome: goat2_contracts::RunOutcome::Completed,
                reason: None,
                token_usage: None,
            })],
        )
        .unwrap();
    // The replay starts at the checkpoint before the latest ten turns (G28): run_1's, once
    // ten more runs have finished after it.
    let checkpoint = host.store.latest_checkpoint_seq(&id).unwrap().unwrap();
    for n in 2..=11 {
        let run: goat2_contracts::RunId = format!("run_{n}").into();
        host.store
            .append(
                &id,
                vec![
                    LogEvent::RunStarted(goat2_contracts::RunStarted {
                        run_id: run.clone(),
                        input_ids: vec![],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::RunFinished(goat2_contracts::RunFinished {
                        stopped_by: None,
                        run_id: run,
                        outcome: goat2_contracts::RunOutcome::Completed,
                        reason: None,
                        token_usage: None,
                    }),
                ],
            )
            .unwrap();
    }
    host.store
        .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
        .unwrap();
    let head = host.store.last_seq(&id).unwrap();
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    let first = read(&mut ws).await;
    assert_eq!(first["line"]["seq"], checkpoint);
    assert_eq!(first["line"]["type"], "checkpoint");
    let mut seq = checkpoint;
    loop {
        let v = read(&mut ws).await;
        if v["type"] == "thread_caught_up" {
            // The rule that chose this start rides along, so a client drops lines it kept
            // under another (G28).
            assert_eq!(v["replayRule"], json!(super::REPLAY_RULE), "{v}");
            assert_eq!(super::REPLAY_RULE, 1);
            break;
        }
        seq += 1;
        assert_eq!(v["line"]["seq"], seq, "every line after it, in order");
    }
    assert_eq!(seq, head);
}

/// PRD perf.md #14 invariant 6 for a thread stream: a client the queue cap cut off resumes
/// from the last line it was sent. No thread_reset, every line exactly once and in order, then
/// the streaming snapshot again and a hide for an agent cursor whose own hiding snapshot was
/// dropped with the overflow (without a thread_reset the client keeps what it drew).
#[tokio::test]
async fn a_slow_thread_client_resumes_from_its_last_line_without_a_reset() {
    use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 64 * 1024,
        ..WsOptions::default()
    })
    .await;
    let phases = host.cursor.phases();
    let target = ScreenTargetRef {
        thread_id: ThreadId::from("t"),
        id: "tab".into(),
        kind: ScreenTargetKind::Tab,
        environment_id: "env".into(),
        run_id: "run".into(),
        turn_id: "turn".into(),
        generation: 1,
    };
    let _call = phases.track(&target, 1.into());
    phases.pointed(
        &target,
        goat2_contracts::AgentCursorPoint { fx: 0.25, fy: 0.5 },
        false,
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let drawn = read(&mut ws).await;
    assert_eq!(
        (drawn["type"].as_str(), drawn["snapshot"]["phase"].as_str()),
        (Some("agent_cursor"), Some("moving"))
    );
    let id = ThreadId::from("t");
    let start = host.store.last_seq(&id).unwrap();
    let append_line = || {
        let result = host
            .store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
        let _ = host
            .lines
            .send(ThreadLive::Line(Arc::new(result.lines[0].clone())));
        result.lines[0].seq
    };
    // The client stops reading while about 8 MB of text and 48 lines go by. A new item each
    // time (offset 0): the fake host's snapshot never holds it, so no delta diverges from it.
    let chunk = "y".repeat(4096);
    for i in 0..2000u64 {
        let _ = host.lines.send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::new(format!("live{i}")),
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            offset: 0,
            text: chunk.clone(),
        });
        if i % 41 == 40 {
            append_line();
        }
        if i % 16 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    // The last line and the cursor's end come after the overflow and drop with it.
    let last_seq = append_line();
    phases.ended(&target, CursorHideReason::Ended);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (mut seqs, mut bytes) = (Vec::new(), 0usize);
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
        if v["type"] == "thread_event" {
            seqs.push(v["line"]["seq"].as_u64().unwrap());
        }
        if v["type"] == "thread_caught_up" && v["cursor"]["seq"] == last_seq {
            break;
        }
    }
    assert_eq!(
        seqs,
        ((start + 1)..=last_seq).collect::<Vec<_>>(),
        "every line once, in order: the replay starts after the last line sent"
    );
    assert!(bytes < 2 * 1024 * 1024, "{bytes} bytes delivered");
    // The rest of the resume's burst: the streaming item's snapshot, then the hide.
    let snapshot = read(&mut ws).await;
    assert_eq!(
        (snapshot["type"].as_str(), snapshot["offset"].as_u64()),
        (Some("text_append"), Some(0))
    );
    let hide = read(&mut ws).await;
    assert_eq!(hide["type"], "agent_cursor");
    assert_eq!(hide["snapshot"]["phase"], "hidden");
    assert_eq!(hide["snapshot"]["identity"]["targetId"], "tab");
    assert!(hide["snapshot"]["point"].is_null());
}

/// Final review of 2930037 P2: the live cursor arm forgot a drawn target before sending its
/// hide, so a hide dropped over the cap (the subscription's first dropped frame) was never
/// sent again: the resume's replay had no drawn target to hide and the relay had forgotten
/// it, and the client kept a stale cursor. The queue is filled past the cap with frames that
/// are never dropped (the connection's own error replies), so the hide is the frame that drops.
#[tokio::test]
async fn a_cursor_hide_dropped_over_the_cap_is_sent_again_on_resume() {
    use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 16 * 1024,
        ..WsOptions::default()
    })
    .await;
    let phases = host.cursor.phases();
    let target = ScreenTargetRef {
        thread_id: ThreadId::from("t"),
        id: "tab".into(),
        kind: ScreenTargetKind::Tab,
        environment_id: "env".into(),
        run_id: "run".into(),
        turn_id: "turn".into(),
        generation: 1,
    };
    let _call = phases.track(&target, 1.into());
    phases.pointed(
        &target,
        goat2_contracts::AgentCursorPoint { fx: 0.25, fy: 0.5 },
        false,
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut ws = connect_slow_reader(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let drawn = read(&mut ws).await;
    assert_eq!(
        (drawn["type"].as_str(), drawn["snapshot"]["phase"].as_str()),
        (Some("agent_cursor"), Some("moving"))
    );
    // The client stops reading while 20,000 bad frames queue about 2 MB of error replies,
    // past the socket buffers and the 16 KB cap; the connection's own sender never drops.
    for _ in 0..20_000 {
        write(&mut ws, json!({"type":"no_such_frame"})).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    // The hide is the subscription's next frame: over the cap, it drops.
    phases.ended(&target, CursorHideReason::Ended);
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Reading again: the error replies, then the resume's burst (thread_caught_up, the
    // streaming snapshot, the agent cursors), which must hide the tab.
    let mut resumed = false;
    loop {
        let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(10), ws.next()).await
        else {
            panic!("no hidden snapshot for the tab (resumed: {resumed})");
        };
        let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        assert_ne!(v["type"], "thread_reset", "{}", v["reason"]);
        if v["type"] == "thread_caught_up" {
            resumed = true;
        }
        if v["type"] == "agent_cursor" {
            assert!(resumed, "the hide went out live: it was not dropped ({v})");
            if v["snapshot"]["phase"] == "hidden" {
                assert_eq!(v["snapshot"]["identity"]["targetId"], "tab");
                break;
            }
        }
    }
}

/// A running command item of thread "t" (the item_started fixture's shape).
fn running_item(id: &str) -> Arc<TurnItem> {
    Arc::new(
        serde_json::from_value(json!({
            "completedAt": null, "id": id, "nativeItemRef": null, "ordinal": 1,
            "parentItemId": null, "providerThreadId": null, "providerTurnId": null,
            "runId": "run-1", "startedAt": "2026-11-29T10:00:00Z", "status": "running",
            "threadId": "t", "title": null, "updatedAt": "2026-11-29T10:00:00Z",
            "type": "command_execution", "input": format!("run {id}")
        }))
        .unwrap(),
    )
}

/// P3-R running tool rows across an overflow (PRD perf.md #14 invariant 6): the resume's burst
/// sends item_started for each item still running when it is sent, where a fresh subscription
/// gets them (after thread_caught_up and the streaming snapshot). An item that completed while
/// the client was away is not started again; one that started meanwhile (its live
/// item_started was the frame dropped over the cap) is. Its thread_caught_up carries the native
/// agent history of the fold as of the resumed cursor (lane C C5-8): an agent finished before
/// the subscription and one logged while the client was away.
#[tokio::test]
async fn running_items_are_sent_again_on_resume_but_not_completed_ones() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 16 * 1024,
        ..WsOptions::default()
    })
    .await;
    let id = ThreadId::from("t");
    let ev = |v: serde_json::Value| serde_json::from_value::<LogEvent>(v).unwrap();
    let agent = |sub: &str| {
        ev(json!({"type": "item.completed", "runId": "r1", "item": {
            "id": format!("item-{sub}"), "threadId": "t", "runId": "r1",
            "providerThreadId": null, "providerTurnId": "turn-1", "nativeItemRef": null,
            "parentItemId": null, "ordinal": 1, "status": "completed", "title": null,
            "startedAt": null, "completedAt": "2026-11-30T00:00:00Z",
            "updatedAt": "2026-11-30T00:00:00Z", "type": "subagent", "subagentId": sub,
            "origin": "provider_native", "driver": "codex", "providerInstanceId": "codex",
            "childThreadId": null, "prompt": "p", "result": null,
        }, "engineLocator": {"turnId": "turn-1", "itemId": format!("item-{sub}")}}))
    };
    host.store
        .append(
            &id,
            vec![
                ev(
                    json!({"type": "input.accepted", "inputId": "i1", "from": {"kind": "user"},
                    "mode": "followup", "text": "x", "attachments": [],
                    "clientRequestId": "cr-i1", "startsRun": false}),
                ),
                ev(
                    json!({"type": "run.started", "runId": "r1", "inputIds": ["i1"],
                    "generation": 1, "engineRef": {"driver": "codex", "id": "codex-thread-1"}}),
                ),
                agent("before"),
            ],
        )
        .unwrap();
    let (a, b, c) = (running_item("a"), running_item("b"), running_item("c"));
    *host.running.lock().unwrap() = vec![a.clone(), b.clone()];
    let mut ws = connect_slow_reader(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    for want in ["a", "b"] {
        let v = read(&mut ws).await;
        assert_eq!(
            (v["type"].as_str(), v["item"]["id"].as_str()),
            (Some("item_started"), Some(want)),
            "{v}"
        );
    }
    // The client stops reading while 20,000 bad frames queue about 2 MB of error replies,
    // past the socket buffers and the 16 KB cap; the connection's own sender never drops.
    for _ in 0..20_000 {
        write(&mut ws, json!({"type":"no_such_frame"})).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Meanwhile another native agent finishes (logged, its live line never sent), b completes
    // and c starts; c's live item_started is the subscription's next frame: over the cap, it
    // drops.
    let away = host.store.append(&id, vec![agent("away")]).unwrap();
    *host.running.lock().unwrap() = vec![a.clone(), c.clone()];
    host.lines.send(ThreadLive::ItemStarted(c.clone())).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (mut caught_up, mut snapshot, mut started) = (None, false, Vec::new());
    loop {
        let wait = if started.len() < 2 { 10_000 } else { 500 };
        let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_millis(wait), ws.next()).await
        else {
            break;
        };
        let v: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        match v["type"].as_str() {
            Some("thread_reset") => panic!("an overflow resets nothing: {v}"),
            Some("thread_caught_up") => caught_up = Some(v),
            Some("text_append") if caught_up.is_some() && v["offset"] == 0 => snapshot = true,
            Some("item_started") => {
                assert!(
                    caught_up.is_some() && snapshot,
                    "item_started before the resume's caught_up and snapshot (the live \
                     frame was not dropped?): {v}"
                );
                started.push(v["item"]["id"].as_str().unwrap().to_owned());
            }
            _ => {}
        }
    }
    let caught_up = caught_up.expect("no resume");
    assert_eq!(
        started,
        ["a", "c"],
        "the items running at the resume, once each"
    );
    assert_eq!(
        caught_up["cursor"]["seq"],
        away.lines.last().unwrap().seq,
        "{caught_up}"
    );
    let mut agents: Vec<&str> = caught_up["nativeAgents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["subagentId"].as_str().unwrap())
        .collect();
    agents.sort();
    assert_eq!(agents, ["away", "before"], "{caught_up}");
    assert_eq!(caught_up["nativeAgentsFrom"], 1, "{caught_up}");
}

/// Review round 4 P2: the burst allowance was per subscription but the queue is per
/// connection, so one subscription's unread replay made the other's live frames drop and
/// reset, and that reset's replay did the same back.
#[tokio::test]
async fn two_subscriptions_with_large_replays_do_not_reset_each_other() {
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
    for sub in ["a", "b"] {
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":sub,"threadId":"t"}),
        )
        .await;
    }
    let producer = {
        let host = host.clone();
        tokio::spawn(async move {
            for i in 0..600u64 {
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
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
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
    assert_eq!((resets, caught_up), (0, 2));
}

#[test]
fn pieces_cut_at_char_boundaries() {
    let text = "ab😀cd😀".repeat(3);
    let parts = pieces(&text, 5);
    assert_eq!(parts.concat(), text);
    assert!(parts.iter().all(|p| p.len() <= 5));
    assert_eq!(pieces("😀", 2), vec!["😀"]);
    assert!(pieces("", 4).is_empty());
}

#[tokio::test]
async fn a_live_delta_larger_than_the_cap_arrives_in_pieces_without_a_reset() {
    let (_dir, host, url) = setup_with_options(WsOptions {
        queue_cap_bytes: 32 * 1024,
        ..WsOptions::default()
    })
    .await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    let big = "é".repeat(50 * 1024);
    host.lines
        .send(ThreadLive::Text {
            stream: 1,
            item_id: ItemId::from("big"),
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            offset: 0,
            text: big.clone(),
        })
        .unwrap();
    let (mut got, mut frames, mut next) = (String::new(), 0, 0u64);
    while got.len() < big.len() {
        let v = read(&mut ws).await;
        assert_ne!(v["type"], "thread_reset", "no reset");
        if v["type"] != "text_append" || v["itemId"] != "big" {
            continue;
        }
        assert_eq!(v["offset"], next);
        let chunk = v["text"].as_str().unwrap();
        next += chunk.encode_utf16().count() as u64;
        got.push_str(chunk);
        frames += 1;
    }
    assert_eq!(got, big);
    assert!(frames > 1, "sent in pieces");
}
