//! Ported from `apps/engine-helper/test/opencode2-session-wakes.test.ts` (second half): wake
//! takeover failures and shutdown, reconnection of wakes and background work, and detached children.

use goat2_contracts::RequestOutcome;
use serde_json::{Value, json};

use super::fake::{Fake, input, instant, params, settings, tick};
use super::session_tests::{answer, answered, me, open, status, turn_id};
use super::wakes_tests::*;
use crate::seam::Backend;
use crate::v2::test_support::RecordingSink;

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
        // discipline-allow: test-fixed-sleep bounded poll (10 s) for the fake server's reconnect count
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
