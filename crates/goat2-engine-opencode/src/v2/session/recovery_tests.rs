//! Ported from `apps/engine-helper/test/opencode2-session-recovery.test.ts`: child interruption,
//! reconnect recovery of children and compaction, stale request guards, provider failure
//! classification and external MCP server forwarding.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::fake::{Fake, held, input, instant, params, settings, tick};
use super::session_tests::{me, open, status, turn_id};
use crate::seam::Backend;
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::Signal;

pub(super) fn active(fake: &Fake, value: Value) {
    fake.with(|st| st.active = serde_json::from_value(value).unwrap());
}

pub(super) fn interrupted_sessions(fake: &Fake) -> Vec<String> {
    fake.calls_of("session.interrupt")
        .iter()
        .filter_map(|i| i["sessionID"].as_str().map(str::to_owned))
        .collect()
}

pub(super) fn spawn_interrupt(
    session: &super::Session,
    turn: &str,
) -> tokio::task::JoinHandle<Result<(), goat2_engine_api::EngineError>> {
    let inner = session.inner.clone();
    let turn = turn.to_owned();
    tokio::spawn(async move { inner.interrupt(&turn).await })
}

pub(super) async fn instant_session(
    fake: &Fake,
) -> (std::sync::Arc<RecordingSink>, super::Session) {
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    (sink, session)
}

pub(super) fn prompt_id(fake: &Fake) -> Value {
    fake.calls_of("session.prompt")[0]["id"].clone()
}

#[tokio::test]
pub(super) async fn interrupt_waits_for_active_child_interruption_before_settling_the_parent() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    tick().await;
    active(&fake, json!({"child": {"type": "running"}}));
    let gate = fake.hold_interrupt(None);
    let stopping = spawn_interrupt(&session, &turn);
    gate.reached().await;
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    assert!(sink.finished().is_empty());
    gate.release();
    stopping.await.unwrap().unwrap();
    assert!(sink.wait_until(|s| s.finished() == ["interrupted"]).await);
    let stopped = interrupted_sessions(&fake);
    assert!(stopped.contains(&"child".to_owned()) && stopped.contains(&me().to_owned()));
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn an_unconfirmed_child_interruption_fails_the_session_instead_of_claiming_success()
 {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    tick().await;
    active(&fake, json!({"child": {"type": "running"}}));
    fake.with(|st| st.failed_interrupt = Some("child".into()));
    let error = session.interrupt(&turn).await.unwrap_err();
    assert!(error.to_string().contains("interrupt failed"), "{error}");
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 could not stop native child work"]
    );
    assert_eq!(sink.finished(), ["failed"]);
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn reconnect_recovers_a_newly_created_child_from_running_tool_history() {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = prompt_id(&fake);
    active(
        &fake,
        json!({me(): {"type": "running"}, "child": {"type": "running"}}),
    );
    fake.with(|st| {
        st.history = vec![
            json!({"id": "m", "type": "assistant", "time": {"created": 2}, "content": [{"type": "tool", "id": "task", "name": "subagent", "state": {"status": "running", "input": {"prompt": "inspect"}, "metadata": {"sessionID": "child"}}, "time": {"created": 2}}]}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
        st.requests = vec![json!({"id": "child-permission", "sessionID": "child", "action": "shell", "resources": ["*"]})];
        st.forms.insert("child".into(), vec![json!({"id": "child-form", "sessionID": "child", "title": "Q", "fields": [{"key": "answer", "type": "string"}]})]);
    });
    fake.break_stream();
    assert!(
        sink.wait_until(|s| s.of("request_opened").len() == 2).await,
        "{:?}",
        sink.failures()
    );
    let opened: Vec<Value> = sink
        .of("request_opened")
        .iter()
        .map(|e| e["key"].clone())
        .collect();
    assert!(opened.contains(&json!("child-permission")) && opened.contains(&json!("child-form")));
    assert!(
        sink.count(|e| e["type"] == "subagent_update"
            && e["subagentId"] == "task"
            && e["status"] == "running")
            > 0
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn reconnect_restores_completed_compaction_and_invalidates_earlier_usage() {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = prompt_id(&fake);
    fake.emit("session.step.ended", json!({"sessionID": me(), "assistantMessageID": "m", "tokens": {"input": 7, "output": 8, "reasoning": 2, "cache": {"read": 3, "write": 4}}}));
    tick().await;
    fake.with(|st| {
        st.history = vec![
            json!({"id": "idle", "type": "idle", "outcome": "succeeded", "time": {"created": 4}}),
            json!({"id": "compact", "type": "compaction", "status": "completed", "summary": "Summary", "recent": "", "reason": "auto", "time": {"created": 3}}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
    });
    fake.break_stream();
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    assert_eq!(
        sink.count(|e| e["type"] == "item_completed" && e["item"]["type"] == "compaction"),
        1
    );
    assert!(sink.of("token_usage").is_empty());
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn interrupt_includes_a_child_discovered_while_the_root_stop_is_in_flight() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    let gate = fake.hold_interrupt(None);
    let stopping = spawn_interrupt(&session, &turn);
    gate.reached().await;
    let pending = session.interrupt(&turn).await.unwrap_err();
    assert!(pending.to_string().contains("already pending"), "{pending}");
    fake.emit(
        "session.created",
        json!({"sessionID": "late-child", "parentID": me()}),
    );
    active(&fake, json!({"late-child": {"type": "running"}}));
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    assert!(sink.finished().is_empty());
    gate.release();
    stopping.await.unwrap().unwrap();
    assert!(sink.wait_until(|s| s.finished() == ["interrupted"]).await);
    let stopped = interrupted_sessions(&fake);
    assert!(stopped.contains(&me().to_owned()) && stopped.contains(&"late-child".to_owned()));
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn child_interrupt_acknowledgement_alone_does_not_settle_a_still_active_child() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let gate = Signal::new();
    let (reached, mut waits) = mpsc::unbounded_channel();
    let session = fake
        .start(params(), sink.clone(), held(gate.clone(), reached))
        .await
        .unwrap();
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    tick().await;
    active(&fake, json!({"child": {"type": "running"}}));
    fake.with(|st| {
        st.keep_active.insert("child".into());
    });
    let stopping = spawn_interrupt(&session, &turn);
    tick().await;
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    assert!(sink.finished().is_empty());
    tokio::time::timeout(Duration::from_secs(10), waits.recv())
        .await
        .unwrap();
    active(&fake, json!({}));
    gate.abort();
    stopping.await.unwrap().unwrap();
    assert!(sink.wait_until(|s| s.finished() == ["interrupted"]).await);
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn the_child_stop_confirmation_deadline_fails_the_session_visibly() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let (reached, mut waits) = mpsc::unbounded_channel();
    let session = fake
        .start(params(), sink.clone(), held(Signal::new(), reached))
        .await
        .unwrap();
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    tick().await;
    active(&fake, json!({"child": {"type": "running"}}));
    fake.with(|st| {
        st.keep_active.insert("child".into());
    });
    let stopping = spawn_interrupt(&session, &turn);
    tokio::time::timeout(Duration::from_secs(10), waits.recv())
        .await
        .unwrap();
    // The 10 s child-stop bound runs on real time, as the TS bounded() did.
    let error = tokio::time::timeout(Duration::from_secs(20), stopping)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(error.to_string().contains("interrupt failed"), "{error}");
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 could not stop native child work"]
    );
    assert_eq!(sink.finished(), ["failed"]);
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn reconnect_discovers_an_active_child_even_before_tool_metadata_names_it() {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = prompt_id(&fake);
    active(
        &fake,
        json!({me(): {"type": "running"}, "child": {"type": "running"}, "foreign": {"type": "running"}}),
    );
    fake.with(|st| {
        st.parents.insert("child".into(), me().into());
        st.history = vec![
            json!({"id": "m", "type": "assistant", "time": {"created": 2}, "content": [{"type": "tool", "id": "task", "name": "subagent", "state": {"status": "streaming", "input": {}}, "time": {"created": 2}}]}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
        st.requests = vec![
            json!({"id": "child-permission", "sessionID": "child", "action": "shell", "resources": ["*"]}),
            json!({"id": "foreign-permission", "sessionID": "foreign", "action": "shell", "resources": ["*"]}),
        ];
    });
    fake.break_stream();
    assert!(
        sink.wait_until(|s| !s.of("request_opened").is_empty())
            .await,
        "{:?}",
        sink.failures()
    );
    tick().await;
    let opened: Vec<Value> = sink
        .of("request_opened")
        .iter()
        .map(|e| e["key"].clone())
        .collect();
    assert!(opened.contains(&json!("child-permission")));
    assert!(!opened.contains(&json!("foreign-permission")));
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn each_todowrite_call_publishes_one_uniquely_keyed_snapshot() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    for (id, state) in [("todo-a", "in_progress"), ("todo-b", "completed")] {
        fake.emit(
            "session.tool.input.started",
            json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "name": "todowrite"}),
        );
        fake.emit("session.tool.called", json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "input": {}, "executed": true}));
        fake.emit("session.tool.success", json!({"sessionID": me(), "assistantMessageID": "m", "id": id, "executed": true, "content": [{"type": "text", "text": "saved"}], "metadata": {"todos": [{"content": "work", "status": state}]}}));
    }
    assert!(
        sink.wait_until(|s| s
            .count(|e| e["type"] == "item_completed" && e["item"]["type"] == "todo_list")
            == 2)
            .await
    );
    let items: Vec<Value> = sink
        .of("item_completed")
        .into_iter()
        .filter(|e| e["item"]["type"] == "todo_list")
        .map(|e| e["item"].clone())
        .collect();
    assert_eq!(
        items.iter().map(|i| i["id"].clone()).collect::<Vec<_>>(),
        [json!("todo-a"), json!("todo-b")]
    );
    assert_eq!(
        items
            .iter()
            .map(|i| i["steps"][0]["status"].clone())
            .collect::<Vec<_>>(),
        [json!("running"), json!("completed")]
    );
    let ids: Vec<Value> = sink
        .of("item_completed")
        .iter()
        .map(|e| e["item"]["id"].clone())
        .collect();
    let unique: std::collections::HashSet<String> = ids.iter().map(Value::to_string).collect();
    assert_eq!(unique.len(), ids.len());
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn reconnect_buffers_new_execution_activity_before_applying_an_older_idle_snapshot()
 {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = prompt_id(&fake);
    fake.with(|st| {
        st.history = vec![
            json!({"id": "idle", "type": "idle", "outcome": "succeeded", "time": {"created": 2}}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
    });
    let history = fake.hold("history");
    fake.break_stream();
    history.reached().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    tick().await;
    history.release();
    tick().await;
    tick().await;
    assert!(sink.finished().is_empty(), "{:?}", sink.events());
    assert!(sink.failures().is_empty());
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": "new work"}),
    );
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn reconnect_backfill_and_buffered_compaction_events_yield_one_completed_item() {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = prompt_id(&fake);
    active(&fake, json!({me(): {"type": "running"}}));
    fake.with(|st| {
        st.history = vec![
            json!({"id": "msg_123", "type": "compaction", "status": "completed", "summary": "Summary", "recent": "", "reason": "auto", "time": {"created": 2}}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
    });
    let history = fake.hold("history");
    fake.break_stream();
    history.reached().await;
    fake.emit_with(
        "session.compaction.started",
        json!({"sessionID": me(), "reason": "auto", "recent": ""}),
        Some("evt_123"),
    );
    fake.emit_with(
        "session.compaction.ended",
        json!({"sessionID": me(), "reason": "auto", "text": "Summary", "recent": ""}),
        Some("evt_124"),
    );
    tick().await;
    history.release();
    assert!(
        sink.wait_until(|s| s
            .count(|e| e["type"] == "item_completed" && e["item"]["type"] == "compaction")
            == 1)
            .await
    );
    tick().await;
    assert_eq!(
        sink.count(|e| e["type"] == "item_completed" && e["item"]["type"] == "compaction"),
        1
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn a_child_restarted_during_root_interruption_is_stopped_again() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    active(&fake, json!({"child": {"type": "running"}}));
    tick().await;
    let gate = fake.hold_interrupt(Some(me()));
    let stopping = spawn_interrupt(&session, &turn);
    gate.reached().await;
    active(&fake, json!({"child": {"type": "running"}}));
    fake.emit("session.execution.started", json!({"sessionID": "child"}));
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    gate.release();
    stopping.await.unwrap().unwrap();
    assert!(sink.wait_until(|s| s.finished() == ["interrupted"]).await);
    assert_eq!(
        interrupted_sessions(&fake)
            .iter()
            .filter(|id| *id == "child")
            .count(),
        2
    );
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn a_replayed_terminal_waits_for_a_later_buffered_execution_start() {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = prompt_id(&fake);
    fake.with(|st| {
        st.history = vec![
            json!({"id": "idle", "type": "idle", "outcome": "succeeded", "time": {"created": 2}}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
    });
    let history = fake.hold("history");
    fake.break_stream();
    history.reached().await;
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    tick().await;
    history.release();
    tick().await;
    tick().await;
    assert!(sink.finished().is_empty(), "{:?}", sink.events());
    assert!(sink.failures().is_empty());
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn a_completed_subagent_recovered_from_history_is_not_reopened_by_replayed_tool_events()
 {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = prompt_id(&fake);
    active(&fake, json!({me(): {"type": "running"}}));
    fake.with(|st| {
        st.history = vec![
            json!({"id": "m", "type": "assistant", "time": {"created": 2, "streamed": 3}, "content": [{"type": "tool", "id": "task", "name": "subagent", "executed": true, "state": {"status": "completed", "input": {"prompt": "inspect"}, "content": [{"type": "text", "text": "result"}], "metadata": {"sessionID": "child"}}, "time": {"created": 2}}]}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
    });
    let history = fake.hold("history");
    fake.break_stream();
    history.reached().await;
    fake.emit(
        "session.tool.input.started",
        json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "name": "subagent"}),
    );
    fake.emit("session.tool.called", json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "input": {"prompt": "inspect"}, "executed": true}));
    fake.emit("session.tool.success", json!({"sessionID": me(), "assistantMessageID": "m", "id": "task", "executed": true, "content": [{"type": "text", "text": "result"}], "metadata": {"sessionID": "child"}}));
    tick().await;
    history.release();
    assert!(
        sink.wait_until(|s| s
            .count(|e| e["type"] == "item_completed" && e["item"]["type"] == "subagent")
            == 1)
            .await
    );
    tick().await;
    let states: Vec<Value> = sink
        .of("subagent_update")
        .iter()
        .filter(|e| e["subagentId"] == "task")
        .map(|e| e["status"].clone())
        .collect();
    assert_eq!(states, [json!("completed")]);
    assert_eq!(
        sink.count(|e| e["type"] == "item_completed" && e["item"]["type"] == "subagent"),
        1
    );
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn conflicting_terminal_text_during_replay_fails_the_owning_session_visibly() {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    let prompt = prompt_id(&fake);
    active(&fake, json!({me(): {"type": "running"}}));
    fake.with(|st| {
        st.history = vec![
            json!({"id": "m", "type": "assistant", "time": {"created": 2, "streamed": 3}, "content": [{"type": "text", "text": "snapshot"}]}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
    });
    let history = fake.hold("history");
    fake.break_stream();
    history.reached().await;
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": "different"}),
    );
    tick().await;
    history.release();
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 event content conflicted with recovered history"]
    );
    assert_eq!(sink.finished(), ["failed"]);
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn a_second_child_check_detects_a_restart_even_if_its_start_event_is_delayed() {
    let fake = Fake::new().await;
    let (_, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    active(&fake, json!({"child": {"type": "running"}}));
    tick().await;
    let gate = fake.hold_interrupt(Some(me()));
    let stopping = spawn_interrupt(&session, &turn);
    gate.reached().await;
    active(&fake, json!({"child": {"type": "running"}}));
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    gate.release();
    stopping.await.unwrap().unwrap();
    assert_eq!(
        interrupted_sessions(&fake)
            .iter()
            .filter(|id| *id == "child")
            .count(),
        2
    );
    session.shutdown().await;
}

#[tokio::test]
pub(super) async fn interrupt_rescans_children_restarted_while_recovery_events_are_buffered() {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    let prompt = prompt_id(&fake);
    fake.emit(
        "session.created",
        json!({"sessionID": "a", "parentID": me()}),
    );
    fake.emit(
        "session.created",
        json!({"sessionID": "b", "parentID": me()}),
    );
    tick().await;
    active(&fake, json!({me(): {"type": "running"}}));
    fake.with(|st| {
        st.history =
            vec![json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}})]
    });
    let history = fake.hold("history");
    fake.break_stream();
    history.reached().await;
    let root = fake.hold_interrupt(Some(me()));
    let stopping = spawn_interrupt(&session, &turn);
    root.reached().await;
    active(
        &fake,
        json!({"a": {"type": "running"}, "b": {"type": "running"}}),
    );
    root.release();
    let child_b = fake.hold_interrupt(Some("b"));
    child_b.reached().await;
    active(
        &fake,
        json!({"a": {"type": "running"}, "b": {"type": "running"}}),
    );
    fake.emit("session.execution.started", json!({"sessionID": "a"}));
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    child_b.release();
    stopping.await.unwrap().unwrap();
    assert_eq!(
        interrupted_sessions(&fake)
            .iter()
            .filter(|id| *id == "a")
            .count(),
        2
    );
    history.release();
    assert!(
        sink.wait_until(|s| s.finished() == ["interrupted"]).await,
        "{:?} {:?}",
        sink.events(),
        sink.failures()
    );
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}
