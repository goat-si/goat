//! Ported from `apps/engine-helper/test/opencode2-session-wakes.test.ts`: out-of-turn requests,
//! held background wakes and their continuations, and detached children.

use goat2_contracts::RequestOutcome;
use serde_json::{Value, json};

use super::fake::{Fake, input, instant, params, settings, tick};
use super::session_tests::{answer, answered, me, open, status, turn_id};
use crate::seam::Backend;
use crate::v2::test_support::RecordingSink;

fn rejected(fake: &Fake) {
    fake.with(|st| {
        st.prompt_error = Some((
            400,
            json!({"_tag": "InvalidRequestError", "message": "rejected"}),
        ))
    });
}

fn clear_prompt(fake: &Fake) {
    fake.with(|st| st.prompt_error = None);
}

fn form(id: &str, session: &str) -> Value {
    json!({"form": {"id": id, "sessionID": session, "title": "Q", "fields": [{"key": "answer", "type": "string"}]}})
}

/// A background subagent call `id` running in `child`.
fn background(fake: &Fake, id: &str, child: &str) {
    fake.emit(
        "session.tool.input.started",
        json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "name": "subagent"}),
    );
    fake.emit("session.tool.called", json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "input": {"prompt": "inspect", "background": true}, "executed": true}));
    fake.emit("session.tool.success", json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "executed": true, "content": [{"type": "text", "text": "started"}], "metadata": {"sessionID": child, "status": "running"}}));
}

fn report(fake: &Fake, text: &str, metadata: Value) {
    fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": "report", "item": {"type": "synthetic", "delivery": "queue", "payload": {"text": text, "metadata": metadata}}}));
}

fn subagent_items(sink: &RecordingSink, id: Option<&str>) -> Vec<Value> {
    sink.of("item_completed")
        .into_iter()
        .filter(|e| e["item"]["type"] == "subagent" && id.is_none_or(|id| e["item"]["id"] == id))
        .map(|e| e["item"].clone())
        .collect()
}

fn offers(sink: &RecordingSink) -> Vec<(String, String)> {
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

fn spawn_turn(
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

#[tokio::test]
async fn uncertain_prompt_admission_while_taking_a_wake_fails_the_session_visibly() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    fake.with(|st| st.prompt_error = Some((500, json!({"message": "synthetic reset"}))));
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "unknown"
    );
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 background work could not be recovered after uncertain prompt admission"]
    );
    session.shutdown().await;
}

#[tokio::test]
async fn shutdown_during_wake_takeover_withdraws_the_held_offer_once() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let gate = fake.hold("prompt");
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let (key, _) = offers(&sink)[0].clone();
    let starting = spawn_turn(&session, "i");
    gate.reached().await;
    session.shutdown().await;
    assert_eq!(status(&starting.await.unwrap()), "unknown");
    gate.release();
    tick().await;
    assert_eq!(
        sink.count(|e| e["type"] == "continuation_withdrawn" && e["key"] == key.as_str()),
        1
    );
}

#[tokio::test]
async fn reconnection_withdraws_held_background_wakes_as_v1_does() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let (key, text) = offers(&sink)[0].clone();
    fake.with(|st| st.active = serde_json::from_value(json!({me(): {"type": "running"}})).unwrap());
    fake.break_stream();
    assert!(
        sink.wait_until(|s| s
            .count(|e| e["type"] == "continuation_withdrawn" && e["key"] == key.as_str())
            == 1)
            .await
    );
    assert!(sink.failures().is_empty());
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
async fn output_after_a_discarded_running_wake_never_leaks_into_a_later_wake() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    fake.with(|st| st.active = serde_json::from_value(json!({me(): {"type": "running"}})).unwrap());
    fake.break_stream();
    assert!(
        sink.wait_until(|s| !s.of("continuation_withdrawn").is_empty())
            .await
    );
    tick().await;
    fake.emit("session.text.ended", json!({"sessionID": me(), "assistantMessageID": "old", "ordinal": 0, "text": "discarded output"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "new", "ordinal": 0, "text": "new output"}),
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
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    assert_eq!(sink.texts(), ["new output"]);
    assert!(
        sink.logs()
            .iter()
            .any(|(_, m)| m.contains(me()) && m.contains("discard"))
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn an_accepted_running_continuation_survives_reconnect_without_a_prompt_id() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let (key, text) = offers(&sink)[0].clone();
    let turn = turn_id(
        &session
            .start_continuation(&key, input("wake", &text), settings())
            .await,
    );
    tick().await;
    fake.with(|st| st.active = serde_json::from_value(json!({me(): {"type": "running"}})).unwrap());
    fake.break_stream();
    assert!(
        sink.wait_until(|s| s
            .logs()
            .iter()
            .any(|(_, m)| m.contains(me()) && m.contains("backfill was skipped")))
            .await
    );
    assert!(fake_reconnected(&fake).await);
    tick().await;
    assert!(sink.failures().is_empty());
    fake.emit("session.text.ended", json!({"sessionID": me(), "assistantMessageID": "after", "ordinal": 0, "text": "after reconnect"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| s.finished() == ["done"]).await,
        "{:?}",
        sink.events()
    );
    assert_eq!(
        sink.count(|e| e["type"] == "item_completed"
            && e["turnId"] == turn.as_str()
            && e["item"]["type"] == "assistant_message"
            && e["item"]["text"] == "after reconnect"),
        1
    );
    session.shutdown().await;
}

async fn fake_reconnected(fake: &Fake) -> bool {
    for _ in 0..400 {
        if fake.count("reconnect") >= 1 {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    false
}

#[tokio::test]
async fn an_unanchored_continuation_absent_after_reconnect_ends_interrupted_as_v1() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let (key, text) = offers(&sink)[0].clone();
    let turn = turn_id(
        &session
            .start_continuation(&key, input("wake", &text), settings())
            .await,
    );
    tick().await;
    fake.break_stream();
    assert!(
        sink.wait_until(|s| s.count(|e| e["type"] == "turn_finished"
            && e["turnId"] == turn.as_str()
            && e["outcome"]["type"] == "interrupted")
            == 1)
            .await
    );
    assert!(
        sink.logs()
            .iter()
            .any(|(_, m)| m.contains(me()) && m.contains("backfill was skipped"))
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn reconnection_restores_requests_raised_by_background_work() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    fake.with(|st| {
        st.active = serde_json::from_value(json!({me(): {"type": "running"}})).unwrap();
        st.requests = vec![json!({"id": "recovered-permission", "sessionID": me(), "action": "shell", "resources": ["*"]})];
        st.forms.insert(me().into(), vec![json!({"id": "recovered-form", "sessionID": me(), "title": "Q", "fields": [{"key": "answer", "type": "string"}]})]);
    });
    fake.break_stream();
    assert!(
        sink.wait_until(|s| s.of("session_request_opened").len() == 2)
            .await
    );
    let keys: Vec<Value> = sink
        .of("session_request_opened")
        .iter()
        .map(|e| e["key"].clone())
        .collect();
    assert_eq!(
        keys,
        [json!("recovered-permission"), json!("recovered-form")]
    );
    session
        .answer_request("recovered-permission", answer(RequestOutcome::Accept))
        .await
        .unwrap();
    session
        .answer_request("recovered-form", answered("answer", "yes"))
        .await
        .unwrap();
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn reconnection_settles_an_absent_detached_child_as_interrupted() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "task", "child");
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    fake.break_stream();
    assert!(
        sink.wait_until(|s| subagent_items(s, None).len() == 1)
            .await
    );
    let item = subagent_items(&sink, None)[0].clone();
    assert_eq!(item["status"], "interrupted");
    assert!(
        item["result"]
            .as_str()
            .unwrap()
            .contains("lost its connection")
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_background_child_can_outlive_its_parent_and_trigger_a_held_execution() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "inspect"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "task", "child");
    fake.emit("session.execution.started", json!({"sessionID": "child"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.text.delta",
        json!({"sessionID": me(), "assistantMessageID": "wake", "ordinal": 0, "delta": "result"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(
        sink.wait_until(|s| !s.of("continuation_requested").is_empty())
            .await
    );
    let (key, text) = offers(&sink)[0].clone();
    assert_eq!(
        status(
            &session
                .start_continuation(&key, input("w", &text), settings())
                .await
        ),
        "accepted"
    );
    assert!(
        sink.wait_until(|s| s.texts().contains(&"result".to_owned()))
            .await
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_detached_child_waits_for_its_report_before_settling_the_original_subagent_item() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    background(&fake, "task", "child");
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    fake.emit("session.text.delta", json!({"sessionID": "child", "assistantMessageID": "cm", "ordinal": 0, "delta": "child answer"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    tick().await;
    assert!(subagent_items(&sink, Some("task")).is_empty());
    report(
        &fake,
        "child answer",
        json!({"source": "subagent", "childID": "child", "assistantMessageID": "cm", "state": "completed"}),
    );
    assert!(
        sink.wait_until(|s| subagent_items(s, Some("task")).len() == 1)
            .await
    );
    let settled = sink
        .of("item_completed")
        .into_iter()
        .find(|e| e["item"]["id"] == "task")
        .unwrap();
    assert_eq!(
        (settled["turnId"].clone(), settled["item"]["result"].clone()),
        (json!(turn), json!("child answer"))
    );
    assert_eq!(
        sink.count(|e| e["type"] == "turn_finished" && e["turnId"] == turn.as_str()),
        1
    );
    session.shutdown().await;
}

#[tokio::test]
async fn child_output_before_parent_terminal_is_retained_when_the_child_finishes_later() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    background(&fake, "task", "child");
    fake.emit(
        "session.text.delta",
        json!({"sessionID": "child", "assistantMessageID": "cm", "ordinal": 0, "delta": "before "}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    fake.emit(
        "session.text.delta",
        json!({"sessionID": "child", "assistantMessageID": "cm", "ordinal": 0, "delta": "after"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    tick().await;
    assert!(subagent_items(&sink, Some("task")).is_empty());
    report(
        &fake,
        "before after",
        json!({"source": "subagent", "childID": "child", "assistantMessageID": "cm", "state": "completed"}),
    );
    assert!(
        sink.wait_until(|s| subagent_items(s, Some("task")).len() == 1)
            .await
    );
    let settled = sink
        .of("item_completed")
        .into_iter()
        .find(|e| e["item"]["id"] == "task")
        .unwrap();
    assert_eq!(
        (settled["turnId"].clone(), settled["item"]["result"].clone()),
        (json!(turn), json!("before after"))
    );
    session.shutdown().await;
}

#[tokio::test]
async fn the_129th_waiting_child_report_settles_the_oldest_once() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    for n in 0..129 {
        background(&fake, &format!("task-{n}"), &format!("child-{n}"));
    }
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    for n in 0..129 {
        let child = format!("child-{n}");
        fake.emit("session.text.ended", json!({"sessionID": child, "assistantMessageID": format!("m-{n}"), "ordinal": 0, "text": format!("result {n}")}));
        fake.emit("session.execution.succeeded", json!({"sessionID": child}));
    }
    assert!(
        sink.wait_until(|s| !subagent_items(s, None).is_empty())
            .await
    );
    tick().await;
    let items = subagent_items(&sink, None);
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0]["id"].clone(), items[0]["result"].clone()),
        (json!("task-0"), json!("result 0"))
    );
    session.shutdown().await;
}

#[tokio::test]
async fn ambiguous_child_reports_do_not_settle_either_call_by_guesswork() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "a", "child");
    background(&fake, "b", "child");
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    fake.emit(
        "session.text.ended",
        json!({"sessionID": "child", "assistantMessageID": "cm", "ordinal": 0, "text": "same"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    report(
        &fake,
        "same",
        json!({"source": "subagent", "childID": "child", "state": "completed"}),
    );
    tick().await;
    tick().await;
    assert!(subagent_items(&sink, None).is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn ambiguous_child_termination_before_the_parent_cannot_settle_the_wrong_call() {
    for terminal in ["succeeded", "failed"] {
        let fake = Fake::new().await;
        let (sink, session) = open(&fake).await;
        assert_eq!(
            status(&session.start_turn(input("i", "hold"), settings()).await),
            "accepted"
        );
        tick().await;
        background(&fake, "a", "child");
        background(&fake, "b", "child");
        let mut data = json!({"sessionID": "child"});
        if terminal == "failed" {
            data["error"] = json!({"type": "unknown", "message": "synthetic"});
        }
        fake.emit(&format!("session.execution.{terminal}"), data);
        report(
            &fake,
            "answer",
            json!({"source": "subagent", "childID": "child", "state": "completed"}),
        );
        fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
        assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
        tick().await;
        let wrong = subagent_items(&sink, None)
            .into_iter()
            .filter(|i| {
                (i["id"] == "a" || i["id"] == "b")
                    && (i["status"] == "completed" || i["status"] == "failed")
            })
            .count();
        assert_eq!(wrong, 0, "{terminal}");
        session.shutdown().await;
    }
}

#[tokio::test]
async fn a_later_competing_child_call_invalidates_an_earlier_report() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "a", "child");
    tick().await;
    report(
        &fake,
        "result",
        json!({"source": "subagent", "childID": "child", "state": "completed"}),
    );
    background(&fake, "b", "child");
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    tick().await;
    tick().await;
    let completed = subagent_items(&sink, None)
        .into_iter()
        .filter(|i| (i["id"] == "a" || i["id"] == "b") && i["status"] == "completed")
        .count();
    assert_eq!(completed, 0);
    session.shutdown().await;
}

#[tokio::test]
async fn a_detached_ambiguous_child_failure_is_not_assigned_to_both_calls() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "a", "child");
    background(&fake, "b", "child");
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    fake.emit(
        "session.execution.failed",
        json!({"sessionID": "child", "error": {"type": "unknown", "message": "synthetic"}}),
    );
    tick().await;
    tick().await;
    assert_eq!(
        subagent_items(&sink, None)
            .into_iter()
            .filter(|i| i["status"] == "failed")
            .count(),
        0
    );
    session.shutdown().await;
}

#[tokio::test]
async fn eviction_never_attributes_an_ambiguous_child_answer_as_a_success() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    for n in 0..129 {
        let child = if n < 2 {
            "shared-child".to_owned()
        } else {
            format!("child-{n}")
        };
        background(&fake, &format!("call-{n}"), &child);
    }
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    fake.emit("session.text.ended", json!({"sessionID": "shared-child", "assistantMessageID": "shared-message", "ordinal": 0, "text": "unowned result"}));
    fake.emit(
        "session.execution.succeeded",
        json!({"sessionID": "shared-child"}),
    );
    for n in 2..129 {
        fake.emit(
            "session.execution.succeeded",
            json!({"sessionID": format!("child-{n}")}),
        );
    }
    assert!(
        sink.wait_until(|s| !subagent_items(s, Some("call-0")).is_empty())
            .await
    );
    let items = subagent_items(&sink, Some("call-0"));
    assert_eq!(items.len(), 1);
    assert_ne!(items[0]["status"], "completed");
    assert_ne!(items[0]["result"], "unowned result");
    session.shutdown().await;
}

#[tokio::test]
async fn a_subagent_report_received_while_the_child_runs_settles_once_it_finishes() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "task", "child");
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    report(
        &fake,
        "child answer",
        json!({"source": "subagent", "childID": "child", "state": "completed"}),
    );
    fake.emit("session.text.ended", json!({"sessionID": "child", "assistantMessageID": "cm", "ordinal": 0, "text": "child answer"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    assert!(
        sink.wait_until(|s| subagent_items(s, Some("task")).len() == 1)
            .await
    );
    assert_eq!(
        subagent_items(&sink, Some("task"))[0]["result"],
        "child answer"
    );
    session.shutdown().await;
}

#[tokio::test]
async fn shutdown_settles_a_child_still_waiting_for_its_report_exactly_once() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "task", "child");
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    tick().await;
    assert!(subagent_items(&sink, Some("task")).is_empty());
    session.shutdown().await;
    session.shutdown().await;
    let items = subagent_items(&sink, Some("task"));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["status"], "interrupted");
}

#[tokio::test]
async fn a_failed_parent_settles_its_child_still_waiting_for_a_report() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "task", "child");
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    tick().await;
    fake.emit(
        "session.execution.failed",
        json!({"sessionID": me(), "error": {"type": "unknown", "message": "synthetic"}}),
    );
    assert!(
        sink.wait_until(|s| subagent_items(s, Some("task")).len() == 1)
            .await
    );
    assert_eq!(subagent_items(&sink, Some("task"))[0]["status"], "failed");
    session.shutdown().await;
}

#[tokio::test]
async fn a_report_supplies_the_result_when_a_single_child_emitted_no_answer() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    background(&fake, "task", "child");
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("session.execution.succeeded", json!({"sessionID": "child"}));
    assert!(sink.wait_until(|s| s.finished().len() == 1).await);
    tick().await;
    report(
        &fake,
        "reported",
        json!({"source": "subagent", "childID": "child", "state": "completed"}),
    );
    assert!(
        sink.wait_until(|s| subagent_items(s, Some("task")).len() == 1)
            .await
    );
    assert_eq!(subagent_items(&sink, Some("task"))[0]["result"], "reported");
    session.shutdown().await;
}
