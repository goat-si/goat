//! Ported from `apps/engine-helper/test/opencode2-session-wakes.test.ts`: out-of-turn requests,
//! held background wakes and their continuations, and detached children.

use goat2_contracts::RequestOutcome;
use serde_json::{Value, json};

use super::fake::{Fake, input, instant, params, settings, tick};
use super::session_tests::{answer, answered, me, open, status, turn_id};
use crate::seam::Backend;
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
pub(super) async fn out_of_turn_native_requests_can_be_answered_and_closed() {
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
pub(super) async fn a_child_named_by_a_held_wake_can_open_an_out_of_turn_request() {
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
pub(super) async fn autonomous_execution_is_offered_and_replayed_as_a_continuation() {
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
pub(super) async fn shutdown_withdraws_a_pending_continuation() {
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
pub(super) async fn native_root_deletion_withdraws_its_pending_continuation() {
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
pub(super) async fn separate_autonomous_executions_retain_their_wake_ordering() {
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
pub(super) async fn the_latest_offered_wake_replays_earlier_held_output_before_its_own() {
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
pub(super) async fn an_earlier_detached_child_does_not_fail_a_later_parent_turn() {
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
pub(super) async fn a_wake_terminal_during_prompt_admission_cannot_finish_the_new_user_turn() {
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
pub(super) async fn a_user_input_delivered_into_the_running_wake_completes_with_that_execution() {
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
pub(super) async fn a_user_turn_takes_ownership_of_a_wake_that_starts_during_admission() {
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
pub(super) async fn a_user_turn_taking_the_latest_live_wake_also_replays_earlier_held_wakes() {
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
pub(super) async fn a_rejected_takeover_restores_a_wake_that_ended_during_admission() {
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
pub(super) async fn a_child_request_after_a_rejected_takeover_remains_answerable() {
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
pub(super) async fn a_request_cancelled_during_rejected_admission_is_not_left_open() {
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
pub(super) async fn a_live_cancellation_cannot_overtake_a_recovered_request() {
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
pub(super) async fn a_reconnect_snapshot_invalidates_request_recovery_queued_by_a_rejected_takeover()
 {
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
    assert!(
        fake.calls_of("session.form.list")
            .iter()
            .any(|i| i["sessionID"] == "child")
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
pub(super) async fn a_missing_native_session_form_closes_the_request_while_other_errors_remain_visible()
 {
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
pub(super) async fn a_new_turn_cannot_misattribute_requests_while_rejection_recovery_drains() {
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
pub(super) async fn cancelled_external_input_after_a_restored_terminal_does_not_exhaust_inventory()
{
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
pub(super) async fn external_input_during_a_rejected_takeover_is_replayed_by_the_next_wake() {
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
pub(super) async fn a_restored_wake_offer_cannot_overtake_a_later_live_wake_offer() {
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
