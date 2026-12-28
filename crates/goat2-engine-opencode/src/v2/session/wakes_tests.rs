//! Ported from `apps/engine-helper/test/opencode2-session-wakes.test.ts`: out-of-turn requests,
//! held background wakes and their continuations, and detached children.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::RequestOutcome;
use goat2_engine_api::{EngineEvent, ProgramStatus, RunningProgram, TurnOutcome};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

use super::Session;
use super::fake::{Fake, input, instant, params, settings, tick};
use super::session_tests::{answer, answered, me, open, status, turn_id};
use super::settle::walk_notices;
use super::state::{NOTICE_GRACE, NoticeSearch};
use crate::runtime::server::{Server, SharedServer};
use crate::seam::Backend;
use crate::sink::EventSink;
use crate::v2::runtime::{Launcher, Options, Startup, connect_with};
use crate::v2::test_support::RecordingSink;

pub(super) fn rejected(fake: &Fake) {
    fake.with(|st| {
        st.prompt_error = Some((
            400,
            json!({"_tag": "InvalidRequestError", "message": "rejected"}),
        ))
    });
}

pub(super) fn clear_prompt(fake: &Fake) {
    fake.with(|st| st.prompt_error = None);
}

pub(super) fn form(id: &str, session: &str) -> Value {
    json!({"form": {"id": id, "sessionID": session, "title": "Q", "fields": [{"key": "answer", "type": "string"}]}})
}

/// A background subagent call `id` running in `child`.
pub(super) fn background(fake: &Fake, id: &str, child: &str) {
    fake.emit(
        "session.tool.input.started",
        json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "name": "subagent"}),
    );
    fake.emit("session.tool.called", json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "input": {"prompt": "inspect", "background": true}, "executed": true}));
    fake.emit("session.tool.success", json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "executed": true, "content": [{"type": "text", "text": "started"}], "metadata": {"sessionID": child, "status": "running"}}));
}

pub(super) fn report(fake: &Fake, text: &str, metadata: Value) {
    fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": "report", "item": {"type": "synthetic", "delivery": "queue", "payload": {"text": text, "metadata": metadata}}}));
}

pub(super) fn subagent_items(sink: &RecordingSink, id: Option<&str>) -> Vec<Value> {
    sink.of("item_completed")
        .into_iter()
        .filter(|e| e["item"]["type"] == "subagent" && id.is_none_or(|id| e["item"]["id"] == id))
        .map(|e| e["item"].clone())
        .collect()
}

pub(super) fn offers(sink: &RecordingSink) -> Vec<(String, String)> {
    sink.of("continuation_requested")
        .iter()
        .map(|e| {
            (
                e["key"].as_str().unwrap().to_owned(),
                e["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

pub(super) fn spawn_turn(
    session: &super::Session,
    id: &str,
) -> tokio::task::JoinHandle<goat2_engine_api::TurnStartResult> {
    let inner = session.inner.clone();
    let inputs = input(id, "hold");
    tokio::spawn(async move { inner.start_turn(inputs, settings()).await })
}

#[tokio::test]
async fn out_of_turn_native_requests_can_be_answered_and_closed() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("permission.asked", json!({"id": "outside-p", "sessionID": me(), "action": "shell", "resources": ["*"], "save": ["*"]}));
    fake.emit("form.created", form("outside-q", me()));
    assert!(
        sink.wait_until(|s| s.of("session_request_opened").len() == 2)
            .await
    );
    let opened = sink.of("session_request_opened");
    assert_eq!(opened[0]["item"]["providerTurnId"], Value::Null);
    assert_eq!(opened[0]["item"]["status"], "waiting");
    assert_eq!(opened[0]["item"]["completedAt"], Value::Null);
    session
        .answer_request("outside-p", answer(RequestOutcome::Accept))
        .await
        .unwrap();
    session
        .answer_request("outside-q", answered("answer", "yes"))
        .await
        .unwrap();
    assert_eq!(sink.of("request_closed").len(), 2);
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_child_named_by_a_held_wake_can_open_an_out_of_turn_request() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.tool.input.started",
        json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "name": "subagent"}),
    );
    fake.emit("session.tool.progress", json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "metadata": {"sessionID": "child"}}));
    fake.emit("form.created", form("child-q", "child"));
    assert!(
        sink.wait_until(|s| s
            .count(|e| e["type"] == "session_request_opened" && e["key"] == "child-q")
            == 1)
            .await
    );
    session
        .answer_request("child-q", answered("answer", "yes"))
        .await
        .unwrap();
    assert_eq!(
        sink.count(|e| e["type"] == "request_closed" && e["key"] == "child-q"),
        1
    );
    session.shutdown().await;
}

#[tokio::test]
async fn autonomous_execution_is_offered_and_replayed_as_a_continuation() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit("session.text.delta", json!({"sessionID": me(), "assistantMessageID": "wake-m", "ordinal": 0, "delta": "background result"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let (key, text) = offers(&sink)[0].clone();
    assert_eq!(
        status(
            &session
                .start_continuation("missing", Vec::new(), settings())
                .await
        ),
        "declined"
    );
    assert_eq!(
        status(
            &session
                .start_continuation(&key, input("wake-input", &text), settings())
                .await
        ),
        "accepted"
    );
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    assert!(sink.texts().contains(&"background result".to_owned()));
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn shutdown_withdraws_a_pending_continuation() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let (key, _) = offers(&sink)[0].clone();
    session.shutdown().await;
    assert_eq!(
        sink.count(|e| e["type"] == "continuation_withdrawn" && e["key"] == key.as_str()),
        1
    );
    assert_eq!(
        status(
            &session
                .start_continuation(&key, Vec::new(), settings())
                .await
        ),
        "declined"
    );
}

#[tokio::test]
async fn native_root_deletion_withdraws_its_pending_continuation() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let (key, text) = offers(&sink)[0].clone();
    fake.emit("session.deleted", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.failures().len() == 1).await);
    assert_eq!(sink.failures(), ["OpenCode 2 native session was deleted"]);
    assert_eq!(
        sink.count(|e| e["type"] == "continuation_withdrawn" && e["key"] == key.as_str()),
        1
    );
    assert_eq!(
        status(
            &session
                .start_continuation(&key, input("wake", &text), settings())
                .await
        ),
        "declined"
    );
    session.shutdown().await;
}

#[tokio::test]
async fn separate_autonomous_executions_retain_their_wake_ordering() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    for text in ["first", "second"] {
        fake.emit("session.execution.started", json!({"sessionID": me()}));
        fake.emit(
            "session.text.delta",
            json!({"sessionID": me(), "assistantMessageID": text, "ordinal": 0, "delta": text}),
        );
        fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    }
    assert!(
        sink.wait_until(|s| s.of("continuation_requested").len() == 2)
            .await
    );
    let offers = offers(&sink);
    assert_eq!(
        status(
            &session
                .start_continuation(&offers[0].0, input("first", &offers[0].1), settings())
                .await
        ),
        "accepted"
    );
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    assert_eq!(
        status(
            &session
                .start_continuation(&offers[1].0, input("second", &offers[1].1), settings())
                .await
        ),
        "accepted"
    );
    assert!(sink.wait_until(|s| s.finished().len() == 2).await);
    assert_eq!(sink.texts(), ["first", "second"]);
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn the_latest_offered_wake_replays_earlier_held_output_before_its_own() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    for text in ["first", "second"] {
        fake.emit("session.execution.started", json!({"sessionID": me()}));
        fake.emit(
            "session.text.ended",
            json!({"sessionID": me(), "assistantMessageID": text, "ordinal": 0, "text": text}),
        );
        fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    }
    assert!(
        sink.wait_until(|s| s.of("continuation_requested").len() == 2)
            .await
    );
    let offers = offers(&sink);
    assert_eq!(
        status(
            &session
                .start_continuation(&offers[1].0, input("wake", &offers[1].1), settings())
                .await
        ),
        "accepted"
    );
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    tick().await;
    assert_eq!(sink.texts(), ["first", "second"]);
    assert_eq!(sink.finished().len(), 1);
    assert_eq!(
        status(
            &session
                .start_continuation(&offers[0].0, Vec::new(), settings())
                .await
        ),
        "declined"
    );
    session.shutdown().await;
}

#[tokio::test]
async fn an_earlier_detached_child_does_not_fail_a_later_parent_turn() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("a", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "task", "child");
    fake.emit("session.execution.started", json!({"sessionID": "child"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    assert_eq!(
        status(&session.start_turn(input("b", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 2).await);
    assert_eq!(sink.finished(), ["done", "done"]);
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_wake_terminal_during_prompt_admission_cannot_finish_the_new_user_turn() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let gate = fake.hold("prompt");
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    tick().await;
    gate.release();
    assert_eq!(status(&starting.await.unwrap()), "accepted");
    tick().await;
    assert!(sink.finished().is_empty());
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "new", "ordinal": 0, "text": "answer"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_user_input_delivered_into_the_running_wake_completes_with_that_execution() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    let prompt = fake.calls_of("session.prompt")[0]["id"].clone();
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": prompt}),
    );
    fake.emit("session.text.ended", json!({"sessionID": me(), "assistantMessageID": "response", "ordinal": 0, "text": "answer"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    tick().await;
    gate.release();
    let turn = turn_id(&starting.await.unwrap());
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    assert!(
        sink.count(|e| e["type"] == "item_completed"
            && e["turnId"] == turn.as_str()
            && e["item"]["type"] == "assistant_message"
            && e["item"]["text"] == "answer")
            == 1
    );
    assert_eq!(
        sink.count(|e| e["type"] == "turn_finished"
            && e["turnId"] == turn.as_str()
            && e["outcome"]["type"] == "done"),
        1
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_user_turn_takes_ownership_of_a_wake_that_starts_during_admission() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("active");
    let start = spawn_turn(&session, "user");
    gate.reached().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit("session.text.delta", json!({"sessionID": me(), "assistantMessageID": "wake-race", "ordinal": 0, "delta": "held"}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "wake-race", "ordinal": 0, "text": "held"}),
    );
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let (key, _) = offers(&sink)[0].clone();
    gate.release();
    assert_eq!(status(&start.await.unwrap()), "accepted");
    assert!(
        sink.wait_until(|s| s.texts().contains(&"held".to_owned()))
            .await
    );
    assert_eq!(
        sink.count(|e| e["type"] == "continuation_withdrawn" && e["key"] == key.as_str()),
        1
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_user_turn_taking_the_latest_live_wake_also_replays_earlier_held_wakes() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "a", "ordinal": 0, "text": "first"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "b", "ordinal": 0, "text": "second"}),
    );
    assert!(
        sink.wait_until(|s| s.of("continuation_requested").len() == 2)
            .await
    );
    let held = offers(&sink);
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    assert!(sink.wait_until(|s| s.texts().len() == 2).await);
    assert_eq!(sink.texts(), ["first", "second"]);
    assert!(sink.finished().is_empty());
    for (key, _) in &held {
        assert_eq!(
            sink.count(|e| e["type"] == "continuation_withdrawn" && e["key"] == key.as_str()),
            1
        );
    }
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_rejected_takeover_restores_a_wake_that_ended_during_admission() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "a", "ordinal": 0, "text": "first"}),
    );
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    tick().await;
    rejected(&fake);
    gate.release();
    assert_eq!(status(&starting.await.unwrap()), "declined");
    clear_prompt(&fake);
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "b", "ordinal": 0, "text": "second"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| s.of("continuation_requested").len() == 2)
            .await
    );
    let offers = offers(&sink);
    assert_eq!(
        status(
            &session
                .start_continuation(&offers[1].0, input("wake", &offers[1].1), settings())
                .await
        ),
        "accepted"
    );
    assert!(sink.wait_until(|s| s.texts().len() == 2).await);
    assert_eq!(sink.texts(), ["first", "second"]);
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_child_request_after_a_rejected_takeover_remains_answerable() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("form.created", form("child-q", "child"));
    tick().await;
    rejected(&fake);
    gate.release();
    assert_eq!(status(&starting.await.unwrap()), "declined");
    assert!(
        sink.wait_until(|s| s
            .count(|e| e["type"] == "session_request_opened" && e["key"] == "child-q")
            == 1)
            .await
    );
    session
        .answer_request("child-q", answered("answer", "yes"))
        .await
        .unwrap();
    assert_eq!(
        sink.count(|e| e["type"] == "request_closed" && e["key"] == "child-q"),
        1
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_request_cancelled_during_rejected_admission_is_not_left_open() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("form.created", form("child-q", "child"));
    fake.emit(
        "form.cancelled",
        json!({"sessionID": "child", "id": "child-q"}),
    );
    tick().await;
    rejected(&fake);
    gate.release();
    assert_eq!(status(&starting.await.unwrap()), "declined");
    assert!(
        sink.wait_until(
            |s| s.count(|e| e["type"] == "request_closed" && e["key"] == "child-q") == 1
        )
        .await
    );
    assert_eq!(
        sink.count(|e| e["type"] == "session_request_opened" && e["key"] == "child-q"),
        1
    );
    assert!(
        session
            .answer_request("child-q", answered("answer", "yes"))
            .await
            .is_err()
    );
    session.shutdown().await;
}

#[tokio::test]
async fn a_live_cancellation_cannot_overtake_a_recovered_request() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("form.created", form("child-q", "child"));
    tick().await;
    rejected(&fake);
    gate.release();
    assert_eq!(status(&starting.await.unwrap()), "declined");
    fake.emit(
        "form.cancelled",
        json!({"sessionID": "child", "id": "child-q"}),
    );
    assert!(
        sink.wait_until(
            |s| s.count(|e| e["type"] == "request_closed" && e["key"] == "child-q") == 1
        )
        .await
    );
    assert_eq!(
        sink.count(|e| e["type"] == "session_request_opened" && e["key"] == "child-q"),
        1
    );
    assert!(
        session
            .answer_request("child-q", answered("answer", "yes"))
            .await
            .is_err()
    );
    session.shutdown().await;
}

#[tokio::test]
async fn a_reconnect_snapshot_invalidates_request_recovery_queued_by_a_rejected_takeover() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    // A rejected takeover queues its held request events for a later task; a reconnect before
    // that task runs bumps the stream generation (in the TS the reconnect's microtasks ran before
    // the setImmediate). Queue and reconnect under one lock so the drain sees the stale entry.
    let held = json!({"id": "evt-held", "type": "form.created", "data": form("cancelled-while-offline", "child")});
    fake.with(|st| {
        st.active = serde_json::from_value(
            json!({me(): {"type": "running"}, "child": {"type": "running"}}),
        )
        .unwrap();
        st.forms.insert("child".into(), Vec::new());
    });
    {
        let mut st = session.inner.st();
        session.inner.recover_requests(&mut st, vec![held]);
        st.stream_generation += 1;
    }
    fake.break_stream();
    assert!(
        sink.wait_until(|s| s
            .logs()
            .iter()
            .any(|(_, m)| m.contains("stale") && m.contains("recovery")))
            .await,
        "{:?}",
        sink.logs()
    );
    // The stale drop runs in its own task and the reconnect lists the forms over HTTP, so either can come first.
    assert!(
        sink.wait_until(|_| fake
            .calls_of("session.form.list")
            .iter()
            .any(|i| i["sessionID"] == "child"))
            .await,
        "{:?}",
        fake.calls()
    );
    assert_eq!(
        sink.count(
            |e| e["type"] == "session_request_opened" && e["key"] == "cancelled-while-offline"
        ),
        0
    );
    assert!(sink.failures().is_empty(), "{:?}", sink.failures());
    session.shutdown().await;
}

#[tokio::test]
async fn a_missing_native_session_form_closes_the_request_while_other_errors_remain_visible() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("form.created", form("gone", me()));
    assert!(
        sink.wait_until(|s| s.of("session_request_opened").len() == 1)
            .await
    );
    fake.with(|st| {
        st.form_reply_error = Some((
            404,
            json!({"_tag": "FormNotFoundError", "id": "gone", "message": "gone"}),
        ))
    });
    session
        .answer_request("gone", answered("answer", "yes"))
        .await
        .unwrap();
    assert_eq!(
        sink.count(|e| e["type"] == "request_closed" && e["key"] == "gone"),
        1
    );
    assert!(
        session
            .answer_request("gone", answered("answer", "yes"))
            .await
            .is_err()
    );
    fake.emit("form.created", form("bad", me()));
    assert!(
        sink.wait_until(|s| s.of("session_request_opened").len() == 2)
            .await
    );
    fake.with(|st| st.form_reply_error = Some((500, json!({"message": "transport"}))));
    let error = session
        .answer_request("bad", answered("answer", "yes"))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("request response failed"),
        "{error}"
    );
    assert_eq!(
        sink.count(|e| e["type"] == "request_closed" && e["key"] == "bad"),
        0
    );
    fake.with(|st| st.form_reply_error = None);
    session.shutdown().await;
}

#[tokio::test]
async fn a_new_turn_cannot_misattribute_requests_while_rejection_recovery_drains() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let first = spawn_turn(&session, "first");
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit(
        "permission.asked",
        json!({"id": "prior", "sessionID": "child", "action": "shell", "resources": ["*"]}),
    );
    tick().await;
    rejected(&fake);
    gate.release();
    assert_eq!(status(&first.await.unwrap()), "declined");
    clear_prompt(&fake);
    let second = turn_id(
        &session
            .start_turn(input("second", "hold"), settings())
            .await,
    );
    fake.emit("form.created", form("next-question", me()));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| s
            .count(|e| e["type"] == "turn_finished" && e["turnId"] == second.as_str())
            == 1)
            .await
    );
    let opened = sink
        .position(|e| {
            e["type"] == "request_opened"
                && e["turnId"] == second.as_str()
                && e["key"] == "next-question"
        })
        .unwrap();
    let closed = sink
        .position(|e| e["type"] == "request_closed" && e["key"] == "next-question")
        .unwrap();
    let ended = sink
        .position(|e| e["type"] == "turn_finished" && e["turnId"] == second.as_str())
        .unwrap();
    assert!(closed > opened && ended > closed);
    assert_eq!(
        sink.count(|e| e["type"] == "session_request_opened" && e["key"] == "next-question"),
        0
    );
    session.shutdown().await;
}

#[tokio::test]
async fn cancelled_external_input_after_a_restored_terminal_does_not_exhaust_inventory() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": "cancelled", "item": {"type": "user", "delivery": "queue", "payload": {"text": "cancelled"}}}));
    fake.emit(
        "session.inbox.cancelled",
        json!({"sessionID": me(), "inboxID": "cancelled"}),
    );
    tick().await;
    rejected(&fake);
    gate.release();
    assert_eq!(status(&starting.await.unwrap()), "declined");
    tick().await;
    for n in 0..4096 {
        fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": format!("external-{n}"), "item": {"type": "user", "delivery": "queue", "payload": {"text": "x"}}}));
    }
    assert!(
        sink.wait_until(
            |s| s.failures().is_empty() && session.inner.st().external_prompts.len() >= 4096
        )
        .await,
        "{:?}",
        sink.failures()
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn external_input_during_a_rejected_takeover_is_replayed_by_the_next_wake() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": "external", "item": {"type": "user", "delivery": "queue", "payload": {"text": "external input"}}}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": "external"}),
    );
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": "response"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    tick().await;
    rejected(&fake);
    gate.release();
    assert_eq!(status(&starting.await.unwrap()), "declined");
    assert!(
        sink.wait_until(|s| s.of("continuation_requested").len() == 2)
            .await
    );
    let offers = offers(&sink);
    assert_eq!(
        status(
            &session
                .start_continuation(&offers[1].0, input("wake", &offers[1].1), settings())
                .await
        ),
        "accepted"
    );
    assert!(
        sink.wait_until(|s| s.count(|e| e["type"] == "item_completed"
            && e["item"]["type"] == "user_message"
            && e["item"]["text"] == "external input")
            == 1)
            .await
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_restored_wake_offer_cannot_overtake_a_later_live_wake_offer() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "a", "ordinal": 0, "text": "A"}),
    );
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "b", "ordinal": 0, "text": "B"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    tick().await;
    rejected(&fake);
    gate.release();
    assert_eq!(status(&starting.await.unwrap()), "declined");
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "c", "ordinal": 0, "text": "C"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| s.of("continuation_requested").len() == 3)
            .await
    );
    let offers = offers(&sink);
    assert_eq!(
        status(
            &session
                .start_continuation(&offers[2].0, input("wake", &offers[2].1), settings())
                .await
        ),
        "accepted"
    );
    assert!(sink.wait_until(|s| s.texts().len() == 3).await);
    assert_eq!(sink.texts(), ["A", "B", "C"]);
    session.shutdown().await;
}
/// The owned server of a [live] session, over the scripted one.
struct LiveServer {
    fake: Fake,
}

#[async_trait::async_trait]
impl Server for LiveServer {
    fn url(&self) -> &str {
        &self.fake.url
    }
    fn password(&self) -> &str {
        ""
    }
    fn is_external(&self) -> bool {
        false
    }
    async fn exited(&self) {
        std::future::pending::<()>().await;
    }
    async fn close(&self) {
        self.fake
            .with(|st| st.calls.push(("close".into(), json!({}))));
    }
    fn force_close(&self) {
        self.fake
            .with(|st| st.calls.push(("force_close".into(), json!({}))));
    }
    fn running_program(&self) -> Option<RunningProgram> {
        Some(RunningProgram {
            path: "/opt/opencode2".into(),
            version: None,
        })
    }
    fn program_status(&self) -> ProgramStatus {
        ProgramStatus::Stale
    }
}

/// A session reporting through the core's real sink, so the events are the ones the host gets.
async fn live(fake: &Fake) -> (Session, UnboundedReceiver<EngineEvent>) {
    let server: SharedServer = Arc::new(LiveServer { fake: fake.clone() });
    let launcher: Launcher = Arc::new(move |_| {
        let server = server.clone();
        Box::pin(async move { Ok(server) })
    });
    let options = Options {
        cwd: "/tmp".into(),
        launch: None,
        external: None,
        skill_dirs: Vec::new(),
        session: false,
    };
    let classify = |version: &str| Some((version.starts_with('2'), version.to_owned()));
    let startup = Startup {
        launcher: Some(launcher),
        ..Startup::default()
    };
    let runtime = connect_with(options, classify, startup).await.unwrap();
    let (sink, events) = EventSink::new("thread-v2".into(), Default::default());
    let session = Session::from_runtime(runtime, params(), sink, instant())
        .await
        .unwrap();
    (session, events)
}

/// The next event `wanted` takes, bounded.
async fn next<T>(
    events: &mut UnboundedReceiver<EngineEvent>,
    wanted: impl Fn(EngineEvent) -> Option<T>,
) -> T {
    let wait = async {
        loop {
            let event = events.recv().await.expect("the session reports");
            if let Some(found) = wanted(event) {
                return found;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("an expected event")
}

fn an_item(event: EngineEvent) -> Option<(bool, Value)> {
    let (started, item) = match event {
        EngineEvent::ItemStarted { item, .. } => (true, item),
        EngineEvent::ItemCompleted { item, .. } => (false, item),
        _ => return None,
    };
    Some((started, serde_json::to_value(item).unwrap()))
}

/// Wait (bounded) until `done` holds.
async fn eventually(done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await; // discipline-allow: test-fixed-sleep poll interval inside the bounded timeout
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("condition not reached");
}

fn call(fake: &Fake, id: &str, name: &str, input: Value) {
    fake.emit(
        "session.tool.input.started",
        json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "name": name}),
    );
    fake.emit("session.tool.called", json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "input": input, "executed": true}));
}

fn succeed(fake: &Fake, session: &str, id: &str, output: &str, metadata: Value) {
    fake.emit("session.tool.success", json!({"sessionID": session, "assistantMessageID": "m", "id": id, "executed": true, "content": [{"type": "text", "text": output}], "metadata": metadata}));
}

fn progress(fake: &Fake, id: &str, metadata: Value) {
    fake.emit(
        "session.tool.progress",
        json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "metadata": metadata}),
    );
}

#[tokio::test]
async fn a_called_tool_is_a_live_row_until_it_completes_in_its_place() {
    let fake = Fake::new().await;
    let (session, mut events) = live(&fake).await;
    turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    call(&fake, "sh", "shell", json!({"command": "sleep 9"}));
    call(&fake, "q", "question", json!({}));
    call(
        &fake,
        "mcp",
        "mcp__srv__call",
        json!({"token": "t-1", "arg": 1}),
    );
    call(
        &fake,
        "task",
        "subagent",
        json!({"prompt": "inspect", "description": "Look"}),
    );
    progress(
        &fake,
        "task",
        json!({"sessionID": "child", "status": "running"}),
    );
    progress(
        &fake,
        "task",
        json!({"sessionID": "child", "status": "running"}),
    );
    progress(
        &fake,
        "task",
        json!({"sessionID": "child", "title": "Look twice", "progress": "2 files"}),
    );
    progress(&fake, "sh", json!({"shellID": "sh_1"}));
    succeed(
        &fake,
        me(),
        "sh",
        "ok",
        json!({"status": "completed", "exit": 0, "shellID": "sh_1"}),
    );
    let mut seen = Vec::new();
    while seen.last().is_none_or(|(started, _)| *started) {
        seen.push(next(&mut events, an_item).await);
    }
    let rows: Vec<(bool, &str, &Value)> = seen
        .iter()
        .map(|(started, item)| (*started, item["id"].as_str().unwrap(), &item["ordinal"]))
        .collect();
    assert_eq!(
        rows,
        [
            (true, "sh", &json!(0)),
            (true, "mcp", &json!(1)),
            (true, "task", &json!(2)),
            (true, "task", &json!(2)),
            (false, "sh", &json!(0)),
        ]
    );
    let shell = &seen[0].1;
    assert_eq!(
        (&shell["type"], &shell["input"]),
        (&json!("command_execution"), &json!("sleep 9"))
    );
    assert_eq!(
        (&shell["status"], &shell["completedAt"]),
        (&json!("running"), &Value::Null)
    );
    assert!(shell["startedAt"].is_string() && shell.get("output").is_none());
    assert_eq!(seen[1].1["input"], json!({"token": "[REDACTED]", "arg": 1}));
    let task = &seen[2].1;
    assert_eq!(
        (&task["subagentId"], &task["prompt"]),
        (&json!("task"), &json!("inspect"))
    );
    assert_eq!(
        (&task["title"], &task["result"]),
        (&json!("Look"), &Value::Null)
    );
    let task = &seen[3].1;
    assert_eq!(
        (&task["title"], &task["progress"]),
        (&json!("Look twice"), &json!("2 files"))
    );
    session.shutdown().await;
}

/// A background command OpenCode reports as `notice` once it ended.
fn shell_notice(shell: &str) -> Value {
    json!({"source": "shell", "shellID": shell, "jobID": shell, "state": "completed", "exit": 0})
}

#[tokio::test]
async fn a_background_shell_keeps_the_server_until_its_notice() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert!(!session.has_pending_background_work());
    turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    call(&fake, "front", "shell", json!({"command": "ls"}));
    succeed(
        &fake,
        me(),
        "front",
        "ok",
        json!({"status": "completed", "shellID": "sh_0"}),
    );
    for id in ["sh_1", "sh_2"] {
        call(
            &fake,
            id,
            "shell",
            json!({"command": "serve", "background": true}),
        );
        succeed(
            &fake,
            me(),
            id,
            "moved",
            json!({"status": "running", "truncated": false, "shellID": id}),
        );
    }
    // The notice can overtake a replay of the call that started the shell.
    report(&fake, "early", shell_notice("sh_3"));
    call(
        &fake,
        "sh_3",
        "shell",
        json!({"command": "true", "background": true}),
    );
    succeed(
        &fake,
        me(),
        "sh_3",
        "moved",
        json!({"status": "running", "shellID": "sh_3"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| s.finished() == ["done"]).await,
        "{:?}",
        sink.failures()
    );
    assert!(session.has_pending_background_work());
    report(&fake, "done", shell_notice("sh_1"));
    report(
        &fake,
        "not ours",
        json!({"source": "shell", "shellID": "sh_9"}),
    );
    fake.emit("shell.deleted", json!({"id": "sh_9"}));
    tick().await;
    assert!(session.has_pending_background_work(), "sh_2 still runs");
    report(&fake, "done", shell_notice("sh_2"));
    eventually(|| !session.has_pending_background_work()).await;
    session.shutdown().await;
}

/// A child's shell dies with the server as well, and a deleted shell sends no notice.
#[tokio::test]
async fn a_subagents_background_shell_counts_and_a_deleted_one_does_not() {
    let fake = Fake::new().await;
    let (_sink, session) = open(&fake).await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    succeed(
        &fake,
        "child",
        "c1",
        "moved",
        json!({"status": "running", "shellID": "sh_1"}),
    );
    succeed(
        &fake,
        "stranger",
        "c2",
        "moved",
        json!({"status": "running", "shellID": "sh_2"}),
    );
    eventually(|| session.has_pending_background_work()).await;
    fake.emit("shell.deleted", json!({"id": "sh_1"}));
    eventually(|| !session.has_pending_background_work()).await;
    // Its session is gone: nobody is left to be told.
    succeed(
        &fake,
        "child",
        "c3",
        "moved",
        json!({"status": "running", "shellID": "sh_3"}),
    );
    eventually(|| session.has_pending_background_work()).await;
    fake.emit("session.deleted", json!({"sessionID": "child"}));
    eventually(|| !session.has_pending_background_work()).await;
    session.shutdown().await;
}

/// A notice sent while the event stream was down never arrives. The history has it, so the
/// shell must not hold the server for good.
#[tokio::test]
async fn a_notice_missed_during_a_reconnect_is_found_in_the_history() {
    let fake = Fake::new().await;
    let (_sink, session) = open(&fake).await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    succeed(
        &fake,
        "child",
        "c1",
        "moved",
        json!({"status": "running", "shellID": "sh_1"}),
    );
    eventually(|| session.has_pending_background_work()).await;
    tick().await;
    assert_eq!(fake.count("message.list"), 0, "the live stream is enough");
    fake.break_stream();
    eventually(|| fake.count("reconnect") == 1).await;
    // Still running as far as OpenCode knows. Its notice comes over the new stream, so the
    // history is read once and not again on every idle check.
    eventually(|| {
        assert!(session.has_pending_background_work());
        fake.count("message.list") == 1
    })
    .await;
    for _ in 0..3 {
        tick().await;
        assert!(session.has_pending_background_work());
    }
    assert_eq!(fake.count("message.list"), 1);
    // The next break swallows the notice. It may be delivered already, or still wait in the inbox.
    succeed(
        &fake,
        "child",
        "c2",
        "moved",
        json!({"status": "running", "shellID": "sh_2"}),
    );
    eventually(|| session.inner.st().shells.len() == 2).await;
    fake.with(|st| {
        st.history = vec![json!({"id": "n", "type": "synthetic", "text": "done", "metadata": shell_notice("sh_1")})];
        let waiting = json!({"id": "w", "type": "synthetic", "payload": {"text": "done", "metadata": shell_notice("sh_2")}});
        st.inbox.insert("child".into(), vec![waiting]);
    });
    fake.break_stream();
    eventually(|| !session.has_pending_background_work()).await;
    assert_eq!(fake.calls_of("message.list")[0]["sessionID"], "child");
    session.shutdown().await;
}

/// Page `n` of a history of 1000 pages, with the call on page `call` and its notice two pages newer.
fn notice_page(n: usize, call: usize) -> Value {
    let message = if n + 2 == call {
        json!({"id": "n", "type": "synthetic", "metadata": shell_notice("sh_1")})
    } else if n == call {
        json!({"id": "call", "type": "assistant"})
    } else {
        json!({"id": format!("m{n}"), "type": "assistant"})
    };
    let next = if n < 1000 {
        json!({"next": (n + 1).to_string()})
    } else {
        json!({})
    };
    json!({"data": [message], "cursor": next})
}

/// However much was said since, the search reaches the notice, and it ends at the call. A page that
/// cannot be read, one without messages to read, or the same page again leaves it unfinished.
#[tokio::test]
async fn a_notice_behind_many_messages_is_found_and_the_search_ends_at_the_call() {
    for (call, unreadable, complete) in [(9, None, true), (900, None, true), (9, Some(5), false)] {
        let mut search = NoticeSearch::default();
        search.calls.insert("call".into());
        let mut pages = Vec::new();
        let done = walk_notices(&mut search, |cursor| {
            let n = cursor.map_or(1, |cursor| cursor.parse().unwrap());
            pages.push(n);
            std::future::ready((unreadable != Some(n)).then(|| notice_page(n, call)))
        })
        .await;
        assert_eq!(
            (done, search.ended.contains("sh_1")),
            (complete, complete),
            "{call}"
        );
        assert_eq!(pages, (1..=unreadable.unwrap_or(call)).collect::<Vec<_>>());
    }
    let message = json!({"id": "m", "type": "assistant"});
    for (page, expected) in [
        (
            json!({"data": [message], "cursor": {"next": "same"}}),
            (false, 2),
        ),
        (json!({"cursor": {}}), (false, 1)),
        (json!({"data": [], "cursor": {}}), (true, 1)),
    ] {
        let mut search = NoticeSearch::default();
        search.calls.insert("call".into());
        let mut reads = 0;
        let done = walk_notices(&mut search, |_| {
            reads += 1;
            std::future::ready(Some(page.clone()))
        })
        .await;
        assert_eq!((done, reads), expected, "{page}");
    }
}

/// A notice that never comes must not hold the server for good, but only a whole search says so.
#[tokio::test]
async fn an_ended_shell_without_a_notice_is_given_up_after_a_whole_search() {
    let fake = Fake::new().await;
    let (_sink, session) = open(&fake).await;
    succeed(
        &fake,
        me(),
        "c1",
        "moved",
        json!({"status": "running", "shellID": "sh_1"}),
    );
    eventually(|| session.inner.st().shells.len() == 1).await;
    {
        let mut st = session.inner.st();
        let ids = ["sh_1".to_owned()];
        let none = HashSet::new();
        let generation = st.stream_generation;
        st.shells[0].exited = Some(Instant::now());
        st.settle_shells(&ids, &none, true, generation);
        assert_eq!(st.shells.len(), 1, "its notice is due");
        st.shells[0].exited = Instant::now().checked_sub(NOTICE_GRACE);
        st.settle_shells(&ids, &none, false, generation);
        assert_eq!(st.shells.len(), 1, "a failed search proves nothing");
        st.settle_shells(&ids, &none, true, generation);
        assert!(st.shells.is_empty());
    }
    assert!(!session.has_pending_background_work());
    session.shutdown().await;
}

/// The notice follows the exit, so an exit seen while the history is read must not end the shell:
/// the server would go before the result is out.
#[tokio::test]
async fn an_exited_shell_waits_for_its_notice() {
    let fake = Fake::new().await;
    let (_sink, session) = open(&fake).await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    succeed(
        &fake,
        "child",
        "c1",
        "moved",
        json!({"status": "running", "shellID": "sh_1"}),
    );
    eventually(|| session.has_pending_background_work()).await;
    fake.break_stream();
    eventually(|| fake.count("reconnect") == 1).await;
    let reading = fake.hold("history");
    eventually(|| {
        assert!(session.has_pending_background_work());
        fake.count("message.list") == 1
    })
    .await;
    reading.reached().await;
    fake.emit(
        "shell.exited",
        json!({"id": "sh_1", "status": "exited", "exit": 0}),
    );
    tick().await;
    reading.release();
    for _ in 0..3 {
        tick().await;
        assert!(session.has_pending_background_work(), "its notice is due");
    }
    fake.emit("session.inbox.enqueued", json!({"sessionID": "child", "inboxID": "n", "item": {"type": "synthetic", "delivery": "queue", "payload": {"text": "done", "metadata": shell_notice("sh_1")}}}));
    eventually(|| !session.has_pending_background_work()).await;
    session.shutdown().await;
}

/// A subagent moved to the background as it finishes: its end, and even its report, come before
/// the result that says so.
#[tokio::test]
async fn a_subagent_that_ends_before_it_is_known_to_be_in_the_background_settles() {
    for reported_first in [false, true] {
        let fake = Fake::new().await;
        let (sink, session) = open(&fake).await;
        turn_id(&session.start_turn(input("i", "hold"), settings()).await);
        fake.emit("session.execution.started", json!({"sessionID": me()}));
        call(&fake, "task", "subagent", json!({"prompt": "inspect"}));
        progress(
            &fake,
            "task",
            json!({"sessionID": "child", "status": "running"}),
        );
        fake.emit("session.execution.started", json!({"sessionID": "child"}));
        fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
        let done = || {
            report(
                &fake,
                "found",
                json!({"source": "subagent", "childID": "child", "state": "completed"}),
            )
        };
        if reported_first {
            done();
        }
        succeed(
            &fake,
            me(),
            "task",
            "started",
            json!({"sessionID": "child", "status": "running"}),
        );
        if !reported_first {
            done();
        }
        assert!(
            sink.wait_until(|s| subagent_items(s, Some("task")).len() == 1)
                .await,
            "{reported_first}: {:?}",
            sink.events()
        );
        let item = &subagent_items(&sink, Some("task"))[0];
        assert_eq!(
            (&item["status"], &item["result"]),
            (&json!("completed"), &json!("found"))
        );
        fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
        assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
        assert!(!session.has_pending_background_work());
        assert!(sink.failures().is_empty());
        session.shutdown().await;
    }
}

#[tokio::test]
async fn held_wakes_requests_and_background_children_keep_the_server_alive() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit(
        "permission.asked",
        json!({"id": "p", "sessionID": me(), "action": "shell", "resources": ["*"], "save": ["*"]}),
    );
    eventually(|| session.has_pending_background_work()).await;
    session
        .answer_request("p", answer(RequestOutcome::Accept))
        .await
        .unwrap();
    assert!(!session.has_pending_background_work());
    turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    background(&fake, "task", "child");
    fake.emit("session.execution.started", json!({"sessionID": "child"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    assert!(session.has_pending_background_work());
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    tick().await;
    assert!(session.has_pending_background_work(), "its report is due");
    report(
        &fake,
        "found",
        json!({"source": "subagent", "childID": "child", "state": "completed"}),
    );
    assert!(
        sink.wait_until(|s| subagent_items(s, Some("task")).len() == 1)
            .await
    );
    assert!(!session.has_pending_background_work());
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| offers(s).len() == 1).await);
    assert!(session.has_pending_background_work());
    session.shutdown().await;
}

#[tokio::test]
async fn a_subagents_transcript_joins_its_history_and_its_live_text() {
    let fake = Fake::new().await;
    let (_sink, session) = open(&fake).await;
    turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    background(&fake, "task", "child");
    eventually(|| session.inner.st().has_child("child")).await;
    for (message, text) in [("m2", "looking"), ("m3", "still wri")] {
        fake.emit("session.text.delta", json!({"sessionID": "child", "assistantMessageID": message, "ordinal": 0, "delta": text}));
    }
    // Newest first, as the server answers.
    fake.with(|st| {
        st.history = vec![
            json!({"id": "m2", "type": "assistant", "model": {"id": "small", "providerID": "p"}, "finish": "tool-calls", "time": {"created": 1_767_225_601_000u64, "completed": 1_767_225_603_000u64}, "content": [
                {"type": "reasoning", "text": "hidden thoughts"},
                {"type": "text", "text": "looking"},
                {"type": "tool", "id": "t", "name": "shell", "state": {"status": "completed", "input": {"command": "cat argument"}, "content": [{"type": "text", "text": "a file"}]}, "time": {"created": 1, "completed": 1_767_225_602_000u64}},
                {"type": "tool", "id": "u", "name": "read", "state": {"status": "error", "input": {}, "error": {"type": "unknown", "message": "missing"}}, "time": {"created": 1, "completed": 1_767_225_603_000u64}}
            ]}),
            json!({"id": "s1", "type": "system", "text": "system text", "time": {"created": 1}}),
            json!({"id": "m1", "type": "user", "text": "inspect", "time": {"created": 1_767_225_600_000u64}}),
        ];
    });
    let expected = json!([
        {"kind": "input", "at": "2026-01-01T00:00:00.000Z", "text": "inspect"},
        {"kind": "model", "at": "2026-01-01T00:00:01.000Z", "model": "small", "text": "looking", "tools": ["shell", "read"]},
        {"kind": "tool_output", "at": "2026-01-01T00:00:02.000Z", "text": "a file", "tools": ["shell"]},
        {"kind": "tool_output", "at": "2026-01-01T00:00:03.000Z", "text": "missing", "tools": ["read"], "error": true},
        {"kind": "model", "text": "still wri"}
    ]);
    let read = || async {
        let detail = session.read_subagent_detail("task").await.unwrap();
        detail.expect("a transcript")
    };
    let mut detail = read().await;
    for _ in 0..200 {
        if detail.activity.steps.len() == 5 {
            break;
        }
        tick().await;
        detail = read().await;
    }
    assert_eq!(
        serde_json::to_value(&detail.activity).unwrap()["steps"],
        expected
    );
    assert_eq!(
        (detail.result, detail.model.as_deref()),
        (None, Some("small"))
    );
    assert_eq!(fake.calls_of("message.list")[0]["sessionID"], "child");
    // Once it answered for good, that is its result.
    fake.with(|st| {
        st.history.insert(0, json!({"id": "m3", "type": "assistant", "finish": "stop", "time": {"created": 1_767_225_604_000u64, "completed": 1_767_225_605_000u64}, "content": [{"type": "text", "text": "still writing, done"}]}));
    });
    let detail = read().await;
    assert_eq!(detail.result.as_deref(), Some("still writing, done"));
    assert_eq!(detail.activity.steps.len(), 5);
    let reads = fake.count("message.list");
    for foreign in ["child", "m2", "nothing"] {
        assert_eq!(session.read_subagent_detail(foreign).await.unwrap(), None);
    }
    assert_eq!(fake.count("message.list"), reads);
    session.shutdown().await;
}

/// The graceful stop asks the server to interrupt the turn first; a hung server never answers.
#[tokio::test]
async fn a_forced_shutdown_kills_a_hung_server_without_asking_it_anything() {
    let fake = Fake::new().await;
    let (session, mut events) = live(&fake).await;
    assert_eq!(
        session.running_program(),
        Some(RunningProgram {
            path: "/opt/opencode2".into(),
            version: Some("2.0.28".into()),
        })
    );
    assert_eq!(session.program_status(), ProgramStatus::Stale);
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    fake.with(|st| st.hang_pre_close = true);
    let started = std::time::Instant::now();
    session.force_shutdown().await;
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "waited for the hung server"
    );
    let stops: Vec<String> = fake
        .calls()
        .into_iter()
        .map(|(method, _)| method)
        .filter(|method| method.ends_with("close"))
        .collect();
    assert_eq!(stops, ["force_close", "close"]);
    let finished = next(&mut events, |event| match event {
        EngineEvent::TurnFinished { turn_id, outcome } => Some((turn_id, outcome)),
        _ => None,
    })
    .await;
    assert_eq!(finished, (turn, TurnOutcome::Interrupted));
    session.shutdown().await;
}

/// A stop the server did not confirm for a session that still runs is no stop, whichever one it is.
#[tokio::test]
async fn a_subagent_is_not_stopped_while_one_of_its_sessions_goes_on() {
    for going_on in ["one", "nested"] {
        let fake = Fake::new().await;
        let (sink, session) = open(&fake).await;
        turn_id(&session.start_turn(input("i", "hold"), settings()).await);
        fake.with(|st| {
            for (child, parent) in [("one", me()), ("nested", "one")] {
                st.parents.insert(child.into(), parent.into());
                st.active.insert(child.into(), json!({"type": "running"}));
            }
            st.idle.insert(going_on.into());
        });
        fake.emit("session.execution.started", json!({"sessionID": me()}));
        background(&fake, "call-one", "one");
        fake.emit(
            "session.created",
            json!({"sessionID": "nested", "parentID": "one"}),
        );
        assert!(
            sink.wait_until(|s| s
                .of("subagent_update")
                .iter()
                .any(|e| e["subagentId"] == "call-one"))
                .await
        );
        tick().await;
        let answer = session.stop_subagent("call-one").await;
        assert!(
            matches!(answer, Err(goat2_engine_api::EngineError::Transport(_))),
            "{going_on}: {answer:?}"
        );
        assert_eq!(fake.calls_of("session.interrupt").len(), 2, "{going_on}");
        session.shutdown().await;
    }
}

/// Stopping one background subagent stops it and what it started, not its sibling or the turn.
#[tokio::test]
async fn one_subagent_is_stopped_with_what_it_started_and_nothing_else() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    fake.with(|st| {
        for (child, parent) in [
            ("one", me()),
            ("two", me()),
            ("nested", "one"),
            ("deep", "nested"),
        ] {
            st.parents.insert(child.into(), parent.into());
            st.active.insert(child.into(), json!({"type": "running"}));
        }
    });
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    for (child, parent) in [("nested", "one"), ("deep", "nested")] {
        background(&fake, "call-one", "one");
        fake.emit(
            "session.created",
            json!({"sessionID": child, "parentID": parent}),
        );
    }
    background(&fake, "call-two", "two");
    assert!(
        sink.wait_until(|s| s
            .of("subagent_update")
            .iter()
            .any(|e| e["subagentId"] == "call-two"))
            .await
    );
    tick().await;
    session.stop_subagent("call-one").await.unwrap();
    let stopped: Vec<Value> = (fake.calls_of("session.interrupt").iter())
        .map(|call| call["sessionID"].clone())
        .collect();
    assert_eq!(stopped, ["one", "nested", "deep"]);
    fake.emit("session.execution.interrupted", json!({"sessionID": "one"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| s.finished() == ["done"]).await,
        "{turn}"
    );
    // It already ended, it never was, and the server finds nothing to stop.
    fake.with(|st| {
        st.idle.insert("two".into());
        st.active.remove("two");
    });
    for gone in ["call-one", "nobody", "call-two"] {
        let answer = session.stop_subagent(gone).await;
        assert!(
            matches!(answer, Err(goat2_engine_api::EngineError::Unavailable(_))),
            "{gone}: {answer:?}"
        );
    }
    session.shutdown().await;
}
