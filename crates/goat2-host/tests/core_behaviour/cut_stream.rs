//! A run that ends while an item still streams keeps the text streamed so far as an interrupted
//! item, written just before its run.finished (gap G12; v1 keeps the cut-off text in the
//! interrupted turn).

use super::*;
use goat2_contracts::{ContentStreamKind, ItemId, TurnItemBody, TurnItemStatus};
use goat2_host::engine::{EngineEvent, TurnOutcome, fake::assistant_item};
use goat2_host::store::ThreadStore;

/// The thread's items written by item.completed, by id.
fn items(events: &[LogEvent], id: &str) -> Vec<goat2_contracts::TurnItem> {
    events
        .iter()
        .filter_map(|e| match e {
            LogEvent::ItemCompleted(c) if c.item.id.as_str() == id => Some(c.item.clone()),
            _ => None,
        })
        .collect()
}

/// The event just before the run's run.finished, and the run.finished itself.
fn before_finish(events: &[LogEvent]) -> (&LogEvent, &goat2_contracts::RunFinished) {
    let at = events
        .iter()
        .position(|e| matches!(e, LogEvent::RunFinished(_)))
        .expect("run.finished");
    let LogEvent::RunFinished(finished) = &events[at] else {
        unreachable!()
    };
    (&events[at - 1], finished)
}

/// A running user thread that streamed `parts` for one item; returns the thread and its turn.
async fn streamed(
    t: &T,
    key: &str,
    item: &str,
    kind: ContentStreamKind,
    parts: &[&str],
) -> (ThreadId, String) {
    let id = start_user_thread(t, key, Some("go")).await;
    eventually("running", || running(t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    for part in parts {
        assert!(t.fake.content_delta(&id, ItemId::new(item), kind, part));
    }
    let whole = parts.concat();
    eventually("streamed", || {
        t.host
            .watch_thread(&id)
            .1
            .iter()
            .any(|s| s.item_id.as_str() == item && s.text == whole)
    })
    .await;
    (id, turn)
}

async fn stop(t: &T, id: &ThreadId, key: &str) {
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            thread_id: id.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("run finished", || count(t, id, "run.finished") == 1).await;
}

#[test]
fn stop_keeps_the_cut_off_answer_and_a_reload_shows_it() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let (id, turn) = streamed(
                &t,
                "cut-a",
                "cut-1",
                ContentStreamKind::AssistantText,
                &["Hello, ", "wor"],
            )
            .await;
            stop(&t, &id, "stop-a").await;
            assert!(t.host.watch_thread(&id).1.is_empty(), "live stream cleared");
            // The engine's own item for the cut-off item, arriving late, is not stored twice; a
            // later late item of the same run is (and shows the first one was handled).
            for (item, text) in [("cut-1", "Hello, world"), ("late-2", "after")] {
                t.fake.emit(
                    &id,
                    EngineEvent::ItemCompleted {
                        turn_id: turn.clone(),
                        item: Box::new(assistant_item(&id, &ItemId::new(item), &turn, text)),
                        locator: None,
                    },
                );
            }
            eventually("late item", || items(&events(&t, &id), "late-2").len() == 1).await;
            id
        })
    });
    // Re-read from the store as after a reload: the message is in the log.
    let (store, _) = LaneAStore::open(&path).unwrap();
    let events: Vec<LogEvent> = store
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .map(|l| l.event)
        .collect();
    let (last, finished) = before_finish(&events);
    assert_eq!(finished.outcome, RunOutcome::Interrupted);
    let LogEvent::ItemCompleted(cut) = last else {
        panic!("item.completed before run.finished, got {last:?}")
    };
    assert_eq!(cut.item.id.as_str(), "cut-1");
    assert_eq!(cut.run_id, finished.run_id);
    assert_eq!(cut.item.run_id.as_ref(), Some(&finished.run_id));
    assert_eq!(cut.item.status, TurnItemStatus::Interrupted);
    assert!(matches!(&cut.item.body,
        TurnItemBody::AssistantMessage { text, streaming: false, message_id, .. }
            if text == "Hello, wor" && message_id.as_str() == "cut-1"));
    assert_eq!(items(&events, "cut-1").len(), 1, "late engine item dropped");
    drop(keep);
}

#[tokio::test]
async fn a_failed_run_keeps_its_cut_off_reasoning() {
    let t = setup(manual()).await;
    let (id, turn) = streamed(
        &t,
        "cut-b",
        "think-1",
        ContentStreamKind::ReasoningText,
        &["weighing ", "options"],
    )
    .await;
    t.fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: turn,
            outcome: TurnOutcome::Failed {
                reason: "boom".into(),
            },
        },
    );
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    let events = events(&t, &id);
    let (last, finished) = before_finish(&events);
    assert_eq!(finished.outcome, RunOutcome::Failed);
    assert!(
        matches!(last, LogEvent::ItemCompleted(c)
            if c.item.id.as_str() == "think-1"
                && c.item.status == TurnItemStatus::Interrupted
                && matches!(&c.item.body, TurnItemBody::Reasoning { text, streaming: false } if text == "weighing options")),
        "{last:?}"
    );
}

#[tokio::test]
async fn an_item_that_completed_is_not_written_again() {
    let t = setup(manual()).await;
    let (id, turn) = streamed(
        &t,
        "cut-c",
        "done-1",
        ContentStreamKind::AssistantText,
        &["all of it"],
    )
    .await;
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(assistant_item(
                &id,
                &ItemId::new("done-1"),
                &turn,
                "all of it",
            )),
            locator: None,
        },
    );
    eventually("completed", || count(&t, &id, "item.completed") == 1).await;
    stop(&t, &id, "stop-c").await;
    let events = events(&t, &id);
    let done = items(&events, "done-1");
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].status, TurnItemStatus::Completed);
    assert_eq!(count(&t, &id, "item.completed"), 1);
}

/// The engine's own item.completed for a cut item arrives late, after a later run in the same
/// engine session finished: it is still known as stored and not written again.
#[tokio::test]
async fn a_cut_item_completed_late_after_a_later_run_is_not_written_again() {
    let t = setup(manual()).await;
    let (id, turn) = streamed(
        &t,
        "cut-late",
        "late-1",
        ContentStreamKind::AssistantText,
        &["half of it"],
    )
    .await;
    t.fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: turn.clone(),
            outcome: TurnOutcome::Failed {
                reason: "boom".into(),
            },
        },
    );
    eventually("first run finished", || count(&t, &id, "run.finished") == 1).await;
    send(&t, &id, "late-next", "again", InputMode::Followup).await;
    eventually("second run", || running(&t, &id)).await;
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("second run finished", || {
        count(&t, &id, "run.finished") == 2
    })
    .await;
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(assistant_item(
                &id,
                &ItemId::new("late-1"),
                &turn,
                "half of it and the rest",
            )),
            locator: None,
        },
    );
    // A later write to see the late item has been handled.
    send(&t, &id, "late-after", "and now", InputMode::Followup).await;
    eventually("third run", || running(&t, &id)).await;
    let late = items(&events(&t, &id), "late-1");
    assert_eq!(late.len(), 1, "{late:?}");
    assert_eq!(late[0].status, TurnItemStatus::Interrupted);
}

#[tokio::test]
async fn a_run_without_a_stream_writes_no_item() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "cut-d", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    stop(&t, &id, "stop-d").await;
    assert_eq!(count(&t, &id, "item.completed"), 0);
    assert!(matches!(
        before_finish(&events(&t, &id)).0,
        LogEvent::InputDelivered(_) | LogEvent::RunAccepted(_) | LogEvent::RunStarted(_)
    ));
}

/// Stop while an answer, its reasoning and a plan stream: each is stored as an interrupted item with
/// the text so far, in the append that ends the run, just before run.finished(interrupted).
#[tokio::test]
async fn stop_keeps_cut_off_answer_reasoning_and_plan_before_run_finished() {
    let t = setup(manual()).await;
    let (id, _) = streamed(
        &t,
        "cut-all",
        "answer-1",
        ContentStreamKind::AssistantText,
        &(1..=45)
            .map(|n| format!("{n} "))
            .collect::<Vec<_>>()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    )
    .await;
    for (item, kind, text) in [
        (
            "think-1",
            ContentStreamKind::ReasoningSummaryText,
            "counting",
        ),
        ("plan-1", ContentStreamKind::PlanText, "1. count\n2. stop"),
    ] {
        assert!(t.fake.content_delta(&id, ItemId::new(item), kind, text));
        eventually("streamed", || {
            t.host
                .watch_thread(&id)
                .1
                .iter()
                .any(|s| s.item_id.as_str() == item && s.text == text)
        })
        .await;
    }
    stop(&t, &id, "stop-all").await;
    let events = events(&t, &id);
    let at = events
        .iter()
        .position(|e| matches!(e, LogEvent::RunFinished(_)))
        .unwrap();
    let LogEvent::RunFinished(finished) = &events[at] else {
        unreachable!()
    };
    assert_eq!(finished.outcome, RunOutcome::Interrupted);
    let cut: Vec<&goat2_contracts::TurnItem> = events[at - 3..at]
        .iter()
        .map(|e| match e {
            LogEvent::ItemCompleted(c) if c.run_id == finished.run_id => &c.item,
            other => panic!("item.completed before run.finished, got {other:?}"),
        })
        .collect();
    assert!(cut.iter().all(|i| i.status == TurnItemStatus::Interrupted));
    let whole: String = (1..=45).map(|n| format!("{n} ")).collect();
    let find = |id: &str| cut.iter().find(|i| i.id.as_str() == id).expect(id);
    assert!(matches!(&find("answer-1").body,
        TurnItemBody::AssistantMessage { text, streaming: false, .. } if *text == whole));
    assert!(matches!(&find("think-1").body,
        TurnItemBody::Reasoning { text, streaming: false } if text == "counting"));
    assert!(matches!(&find("plan-1").body,
        TurnItemBody::ProposedPlan { markdown, streaming: false, plan_id } if markdown == "1. count\n2. stop" && plan_id.as_str() == "plan-1"));
    assert!(
        t.host.watch_thread(&id).1.is_empty(),
        "live streams cleared"
    );
}

/// Every ThreadLive message waiting on the receiver.
fn drained(
    rx: &mut tokio::sync::broadcast::Receiver<goat2_host::api::ThreadLive>,
) -> Vec<goat2_host::api::ThreadLive> {
    let mut out = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        out.push(msg);
    }
    out
}

fn position(
    msgs: &[goat2_host::api::ThreadLive],
    what: impl Fn(&goat2_host::api::ThreadLive) -> bool,
) -> Option<usize> {
    msgs.iter().position(what)
}

fn text_done(item: &str) -> impl Fn(&goat2_host::api::ThreadLive) -> bool + '_ {
    move |m| matches!(m, goat2_host::api::ThreadLive::TextDone { item_id } if item_id.as_str() == item)
}

fn completed_line(item: &str) -> impl Fn(&goat2_host::api::ThreadLive) -> bool + '_ {
    move |m| {
        matches!(m, goat2_host::api::ThreadLive::Line(line)
        if matches!(&line.event, LogEvent::ItemCompleted(c) if c.item.id.as_str() == item))
    }
}

/// A driver's trailing delta after the item completed never starts the item's stream again:
/// no live text after its item.completed (slice 2 design, condition 1).
#[tokio::test]
async fn a_delta_after_the_item_completed_never_starts_its_stream_again() {
    let t = setup(manual()).await;
    let (id, turn) = streamed(
        &t,
        "late-delta",
        "g-1",
        ContentStreamKind::AssistantText,
        &["first"],
    )
    .await;
    let mut rx = t.host.watch_thread(&id).0;
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(assistant_item(&id, &ItemId::new("g-1"), &turn, "first")),
            locator: None,
        },
    );
    eventually("completed", || count(&t, &id, "item.completed") == 1).await;
    assert!(t.fake.content_delta(
        &id,
        ItemId::new("g-1"),
        ContentStreamKind::AssistantText,
        " and late"
    ));
    // A later delta of another item: once it is live, the late one has been handled.
    assert!(t.fake.content_delta(
        &id,
        ItemId::new("g-2"),
        ContentStreamKind::AssistantText,
        "next"
    ));
    eventually("next streaming", || {
        t.host
            .watch_thread(&id)
            .1
            .iter()
            .any(|s| s.item_id.as_str() == "g-2")
    })
    .await;
    assert!(
        !t.host
            .watch_thread(&id)
            .1
            .iter()
            .any(|s| s.item_id.as_str() == "g-1"),
        "the completed item streams again"
    );
    let msgs = drained(&mut rx);
    assert!(
        !msgs.iter().any(|m| matches!(m, goat2_host::api::ThreadLive::Text { item_id, .. } if item_id.as_str() == "g-1")),
        "{msgs:?}"
    );
}

/// The host ends a stream before it appends the line that ends it: on the live feed the
/// item's TextDone comes before its item.completed, and at a Stop every open stream's TextDone
/// comes before the cut item and run.finished; no text of the ended run follows.
#[tokio::test]
async fn a_stream_leaves_the_live_set_before_its_ending_line() {
    let t = setup(manual()).await;
    let (id, turn) = streamed(
        &t,
        "order",
        "o-1",
        ContentStreamKind::AssistantText,
        &["done soon"],
    )
    .await;
    let mut rx = t.host.watch_thread(&id).0;
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(assistant_item(&id, &ItemId::new("o-1"), &turn, "done soon")),
            locator: None,
        },
    );
    eventually("completed", || count(&t, &id, "item.completed") == 1).await;
    let msgs = drained(&mut rx);
    let done = position(&msgs, text_done("o-1")).expect("TextDone");
    let line = position(&msgs, completed_line("o-1")).expect("item.completed");
    assert!(done < line, "{msgs:?}");

    assert!(t.fake.content_delta(
        &id,
        ItemId::new("o-2"),
        ContentStreamKind::CommandOutput,
        "running"
    ));
    assert!(t.fake.content_delta(
        &id,
        ItemId::new("o-3"),
        ContentStreamKind::AssistantText,
        "cut here"
    ));
    eventually("streaming", || t.host.watch_thread(&id).1.len() == 2).await;
    let _ = drained(&mut rx);
    stop(&t, &id, "stop-order").await;
    // Deltas of the ended run: dropped.
    let _ = t.fake.content_delta(
        &id,
        ItemId::new("o-3"),
        ContentStreamKind::AssistantText,
        " and more",
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    let msgs = drained(&mut rx);
    let finished = position(&msgs, |m| {
        matches!(m, goat2_host::api::ThreadLive::Line(line)
        if matches!(line.event, LogEvent::RunFinished(_)))
    })
    .expect("run.finished");
    let cut = position(&msgs, completed_line("o-3")).expect("cut item");
    for item in ["o-2", "o-3"] {
        let done = position(&msgs, text_done(item)).expect("TextDone");
        assert!(done < cut && done < finished, "{item}: {msgs:?}");
    }
    assert!(
        !msgs
            .iter()
            .any(|m| matches!(m, goat2_host::api::ThreadLive::Text { .. })),
        "{msgs:?}"
    );
    assert!(t.host.watch_thread(&id).1.is_empty());
}

/// The item completes while the thread has no live entry yet (no subscriber, no delta so far):
/// a trailing delta still never starts its stream (slice 2 review P1).
#[tokio::test]
async fn a_completed_item_with_no_live_entry_never_streams_on_a_late_delta() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "late-no-entry", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(assistant_item(&id, &ItemId::new("n-1"), &turn, "whole")),
            locator: None,
        },
    );
    eventually("completed", || count(&t, &id, "item.completed") == 1).await;
    assert!(t.fake.content_delta(
        &id,
        ItemId::new("n-1"),
        ContentStreamKind::AssistantText,
        " trailing"
    ));
    assert!(t.fake.content_delta(
        &id,
        ItemId::new("n-2"),
        ContentStreamKind::AssistantText,
        "next"
    ));
    eventually("next streaming", || {
        t.host
            .watch_thread(&id)
            .1
            .iter()
            .any(|s| s.item_id.as_str() == "n-2")
    })
    .await;
    assert!(
        !t.host
            .watch_thread(&id)
            .1
            .iter()
            .any(|s| s.item_id.as_str() == "n-1"),
        "the completed item streams again"
    );
}

/// An ACP agent relaunched on its resumed session numbers its turns from 1 again (engine-acp
/// turn ids `acp-turn-<session>-<n>`), so after an engine exit cut an item off, a later session
/// can reuse that turn and item id. The later run's own item is stored; the cut-off record of the
/// dead session does not drop it as a late copy (owner P1, duplicate item ids across runs).
#[tokio::test]
async fn a_later_session_reusing_a_cut_off_item_id_keeps_its_own_item() {
    let t = setup(manual()).await;
    let (turn, item) = ("acp-turn-s-2", "acp-turn-s-2:assistant:1");
    t.fake.push_next_turn_result(TurnStartResult::Accepted {
        turn_id: turn.into(),
    });
    let (id, first_turn) = streamed(
        &t,
        "reuse-cut",
        item,
        ContentStreamKind::AssistantText,
        &["FIRST ", "RUN"],
    )
    .await;
    assert_eq!(first_turn, turn);
    assert!(t.fake.crash(&id, "agent exited"));
    eventually("run 1 ended", || count(&t, &id, "run.finished") == 1).await;
    assert_eq!(
        items(&events(&t, &id), item).len(),
        1,
        "run 1's cut-off text"
    );

    // The relaunched agent: a new engine session, the same turn id, the same item id.
    t.fake.push_turn_result(
        &id,
        TurnStartResult::Accepted {
            turn_id: turn.into(),
        },
    );
    send(&t, &id, "reuse-cut-2", "again", InputMode::Followup).await;
    eventually("running again", || running(&t, &id)).await;
    assert_eq!(t.fake.active_turn(&id).as_deref(), Some(turn));
    t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.into(),
            item: Box::new(assistant_item(&id, &ItemId::new(item), turn, "SECOND RUN")),
            locator: None,
        },
    );
    t.fake.emit(
        &id,
        EngineEvent::TurnFinished {
            turn_id: turn.into(),
            outcome: TurnOutcome::Done,
        },
    );
    eventually("run 2 ended", || count(&t, &id, "run.finished") == 2).await;
    let kept = items(&events(&t, &id), item);
    assert_eq!(kept.len(), 2, "run 2's item stored: {kept:#?}");
    assert!(matches!(&kept[0].body,
        TurnItemBody::AssistantMessage { text, .. } if text == "FIRST RUN"));
    assert!(matches!(&kept[1].body,
        TurnItemBody::AssistantMessage { text, .. } if text == "SECOND RUN"));
    assert_ne!(kept[0].run_id, kept[1].run_id);
}
