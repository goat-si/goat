use super::*;

fn live_run_started(run: &str) -> LogEvent {
    LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: run.into(),
        input_ids: vec![],
        generation: 1,
        engine_ref: None,
    })
}
/// Run A ends with a cut-off item (its item.completed then run.finished), as the host
/// writes them.
fn live_run_end(store: &LaneAStore, run: &str, cut: Option<&str>) -> Vec<LogLine> {
    let id = ThreadId::from("t");
    let mut events = Vec::new();
    if let Some(item_id) = cut {
        let mut item =
            crate::engine::fake::assistant_item(&id, &ItemId::from(item_id), "turn", "x");
        item.run_id = Some(run.into());
        item.status = goat2_contracts::TurnItemStatus::Interrupted;
        events.push(LogEvent::ItemCompleted(Box::new(
            goat2_contracts::ItemCompleted {
                run_id: run.into(),
                item,
                engine_locator: None,
                blob: None,
            },
        )));
    }
    events.push(LogEvent::RunFinished(goat2_contracts::RunFinished {
        stopped_by: None,
        run_id: run.into(),
        outcome: goat2_contracts::RunOutcome::Interrupted,
        reason: None,
        token_usage: None,
    }));
    store.append(&id, events).unwrap().lines
}

/// A later line through the live feed; returns the next frame the client gets.
async fn next_after_a_line(host: &Fake, ws: &mut Socket) -> Value {
    let lines = host
        .store
        .append(
            &ThreadId::from("t"),
            vec![LogEvent::ThreadChanged(Box::default())],
        )
        .unwrap()
        .lines;
    for line in lines {
        host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
    }
    read(ws).await
}
/// Run A's delta (past the coalescing size: it flushes as soon as it is taken) reaches the
/// live feed after the subscribe; A then ends (its stream leaves the live set, its cut item,
/// run.finished, the checkpoint) and run B starts, all before the replay reads. The full
/// replay holds both runs. The queued delta's stream is not live: it is never sent.
#[tokio::test]
async fn a_queued_delta_of_a_stream_that_ended_before_the_replay_is_never_sent() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    host.store
        .append(&id, vec![live_run_started("run_1")])
        .unwrap();
    host.ended_streams.lock().unwrap().insert(1);
    *host.on_watch.lock().unwrap() = Some(Box::new(|host: &Fake| {
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("a1"),
                stream: 7,
                offset: 0,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: "x".repeat(5_000),
            })
            .unwrap();
        host.ended_streams.lock().unwrap().insert(7);
        let mut lines = live_run_end(&host.store, "run_1", Some("a1"));
        lines.extend(
            host.store
                .append(&ThreadId::from("t"), vec![live_run_started("run_2")])
                .unwrap()
                .lines,
        );
        host.lines
            .send(ThreadLive::TextDone {
                item_id: ItemId::from("a1"),
            })
            .unwrap();
        for line in lines {
            host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
        }
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    // The replay opens with both runs (G28: up to ten turns), from the log's start; the first
    // frame is a log line, never the queued delta.
    let first = read_until_slow(&mut ws, |_| true).await;
    assert_eq!(first["line"]["type"], "thread.created", "{first}");
    read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
    let after = next_after_a_line(&host, &mut ws).await;
    assert_eq!(after["line"]["type"], "thread.changed", "{after}");
}
/// The same for a command's output: no item.completed is ever written for it, the run's end
/// ends it. Its queued delta is not sent either.
#[tokio::test]
async fn a_queued_command_output_delta_of_an_ended_run_is_never_sent() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    host.store
        .append(&id, vec![live_run_started("run_1")])
        .unwrap();
    host.ended_streams.lock().unwrap().insert(1);
    *host.on_watch.lock().unwrap() = Some(Box::new(|host: &Fake| {
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("cmd"),
                stream: 8,
                offset: 0,
                stream_kind: goat2_contracts::ContentStreamKind::CommandOutput,
                text: "y".repeat(5_000),
            })
            .unwrap();
        host.ended_streams.lock().unwrap().insert(8);
        let lines = live_run_end(&host.store, "run_1", None);
        host.lines
            .send(ThreadLive::TextDone {
                item_id: ItemId::from("cmd"),
            })
            .unwrap();
        for line in lines {
            host.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
        }
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until_slow(&mut ws, |v| v["type"] == "thread_caught_up").await;
    let after = next_after_a_line(&host, &mut ws).await;
    assert_eq!(after["line"]["type"], "thread.changed", "{after}");
}
/// A captured snapshot whose stream ended before it is sent is not sent.
#[tokio::test]
async fn a_snapshot_of_a_stream_that_ended_is_never_sent() {
    let (_dir, host, url) = setup().await;
    host.ended_streams.lock().unwrap().insert(1);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until(&mut ws, |v| v["type"] == "thread_caught_up").await;
    let after = next_after_a_line(&host, &mut ws).await;
    assert_eq!(after["line"]["type"], "thread.changed", "{after}");
}
/// resync_item for an item whose stream ended (its TextDone still queued): no text.
#[tokio::test]
async fn a_resync_of_a_stream_that_ended_sends_no_text() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until(&mut ws, |v| v["type"] == "thread_caught_up").await;
    assert_eq!(read(&mut ws).await["text"], "hello");
    host.ended_streams.lock().unwrap().insert(1);
    write(
        &mut ws,
        json!({"type":"resync_item","subId":"s","itemId":"item"}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let after = next_after_a_line(&host, &mut ws).await;
    assert_eq!(after["line"]["type"], "thread.changed", "{after}");
}
/// Guards: a stream still live is sent after the replay, and once the subscription is past
/// its replay, a stream that ends in order flushes its last text before its ending line.
#[tokio::test]
async fn live_streams_and_streams_ending_in_order_are_still_sent() {
    let (_dir, host, url) = setup().await;
    host.ended_streams.lock().unwrap().insert(1);
    *host.on_watch.lock().unwrap() = Some(Box::new(|host: &Fake| {
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("live"),
                stream: 9,
                offset: 0,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: "still going".into(),
            })
            .unwrap();
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until(&mut ws, |v| v["type"] == "thread_caught_up").await;
    let live = next_after_a_line(&host, &mut ws).await;
    assert_eq!(
        (live["type"].as_str(), live["text"].as_str()),
        (Some("text_append"), Some("still going")),
        "{live}"
    );
    assert_eq!(read(&mut ws).await["line"]["type"], "thread.changed");
    // Past the replay: a quick item streams and ends (its stream leaves the live set and its
    // TextDone comes before its item.completed, as the host orders them).
    host.lines
        .send(ThreadLive::Text {
            item_id: ItemId::from("quick"),
            stream: 10,
            offset: 0,
            stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
            text: "done fast".into(),
        })
        .unwrap();
    host.ended_streams.lock().unwrap().insert(10);
    host.lines
        .send(ThreadLive::TextDone {
            item_id: ItemId::from("quick"),
        })
        .unwrap();
    let quick = next_after_a_line(&host, &mut ws).await;
    assert_eq!(
        (quick["type"].as_str(), quick["text"].as_str()),
        (Some("text_append"), Some("done fast")),
        "{quick}"
    );
}
