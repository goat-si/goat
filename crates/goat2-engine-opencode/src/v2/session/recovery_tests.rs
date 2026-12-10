//! Ported from `apps/engine-helper/test/opencode2-session-recovery.test.ts`: child interruption,
//! reconnect recovery of children and compaction, stale request guards, provider failure
//! classification and external MCP server forwarding.

use std::collections::BTreeMap;
use std::time::Duration;

use goat2_contracts::RuntimeMode;
use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer, SessionSkills};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::fake::{Fake, held, input, instant, params, settings, tick, with_mcp};
use super::session_tests::{me, open, status, steer_status, turn_id};
use crate::seam::{Backend, ExternalServer, StartParams};
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::{Signal, delay};

fn active(fake: &Fake, value: Value) {
    fake.with(|st| st.active = serde_json::from_value(value).unwrap());
}

fn interrupted_sessions(fake: &Fake) -> Vec<String> {
    fake.calls_of("session.interrupt")
        .iter()
        .filter_map(|i| i["sessionID"].as_str().map(str::to_owned))
        .collect()
}

fn spawn_interrupt(
    session: &super::Session,
    turn: &str,
) -> tokio::task::JoinHandle<Result<(), goat2_engine_api::EngineError>> {
    let inner = session.inner.clone();
    let turn = turn.to_owned();
    tokio::spawn(async move { inner.interrupt(&turn).await })
}

async fn instant_session(fake: &Fake) -> (std::sync::Arc<RecordingSink>, super::Session) {
    let sink = RecordingSink::new();
    let session = fake.start(params(), sink.clone(), instant()).await.unwrap();
    (sink, session)
}

fn prompt_id(fake: &Fake) -> Value {
    fake.calls_of("session.prompt")[0]["id"].clone()
}

#[tokio::test]
async fn interrupt_waits_for_active_child_interruption_before_settling_the_parent() {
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
async fn an_unconfirmed_child_interruption_fails_the_session_instead_of_claiming_success() {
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
async fn reconnect_recovers_a_newly_created_child_from_running_tool_history() {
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
async fn reconnect_restores_completed_compaction_and_invalidates_earlier_usage() {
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
async fn interrupt_includes_a_child_discovered_while_the_root_stop_is_in_flight() {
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
async fn child_interrupt_acknowledgement_alone_does_not_settle_a_still_active_child() {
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
async fn the_child_stop_confirmation_deadline_fails_the_session_visibly() {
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
async fn reconnect_discovers_an_active_child_even_before_tool_metadata_names_it() {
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
async fn each_todowrite_call_publishes_one_uniquely_keyed_snapshot() {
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
async fn reconnect_buffers_new_execution_activity_before_applying_an_older_idle_snapshot() {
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
async fn reconnect_backfill_and_buffered_compaction_events_yield_one_completed_item() {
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
async fn a_child_restarted_during_root_interruption_is_stopped_again() {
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
async fn a_replayed_terminal_waits_for_a_later_buffered_execution_start() {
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
async fn a_completed_subagent_recovered_from_history_is_not_reopened_by_replayed_tool_events() {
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
async fn conflicting_terminal_text_during_replay_fails_the_owning_session_visibly() {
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
async fn a_second_child_check_detects_a_restart_even_if_its_start_event_is_delayed() {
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
async fn interrupt_rescans_children_restarted_while_recovery_events_are_buffered() {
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

#[tokio::test]
async fn a_still_running_native_child_prevents_a_successful_parent_terminal() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    fake.emit("session.execution.started", json!({"sessionID": "child"}));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 background subagent work cannot continue outside a GOAT turn"]
    );
    assert_eq!(
        sink.count(|e| e["type"] == "turn_finished" && e["outcome"]["type"] == "done"),
        0
    );
    session.shutdown().await;
}

fn resumed() -> StartParams {
    StartParams {
        resume: Some("session-v2".into()),
        ..params()
    }
}

#[tokio::test]
async fn resume_waits_for_a_stale_form_cancellation_terminal_before_a_new_turn() {
    let fake = Fake::new().await;
    fake.with(|st| {
        st.forms.insert("session-v2".into(), vec![json!({"id": "old-form", "sessionID": "session-v2", "title": "Q", "fields": [{"key": "answer", "type": "string"}]})]);
    });
    let sink = RecordingSink::new();
    let session = fake.start(resumed(), sink.clone(), delay()).await.unwrap();
    assert_eq!(fake.count("session.form.cancel"), 1);
    tick().await;
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "declined"
    );
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "accepted"
    );
    assert!(sink.finished().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_stale_form_without_a_native_terminal_fails_visibly_after_a_bounded_wait() {
    let fake = Fake::new().await;
    fake.with(|st| {
        st.forms.insert("session-v2".into(), vec![json!({"id": "old-form", "sessionID": "session-v2", "title": "Q", "fields": [{"key": "answer", "type": "string"}]})]);
    });
    let sink = RecordingSink::new();
    let gate = Signal::new();
    let (reached, mut waits) = mpsc::unbounded_channel();
    let session = fake
        .start(resumed(), sink.clone(), held(gate.clone(), reached))
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), waits.recv())
            .await
            .unwrap(),
        Some(Duration::from_secs(5))
    );
    gate.abort();
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 cancelled form did not settle"]
    );
    session.shutdown().await;
}

#[tokio::test]
async fn resume_waits_for_a_stale_permission_rejection_terminal_before_a_new_turn() {
    let fake = Fake::new().await;
    fake.with(|st| st.requests = vec![json!({"id": "old-permission", "sessionID": "session-v2", "action": "shell", "resources": ["*"]})]);
    let sink = RecordingSink::new();
    let session = fake.start(resumed(), sink.clone(), delay()).await.unwrap();
    assert_eq!(fake.count("permission.reply"), 1);
    tick().await;
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "declined"
    );
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    tick().await;
    assert_eq!(
        status(&session.start_turn(input("i", "hello"), settings()).await),
        "accepted"
    );
    assert!(sink.finished().is_empty());
    session.shutdown().await;
}

#[tokio::test]
async fn a_child_that_starts_after_interrupt_confirmation_prevents_a_false_interrupted_terminal() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit(
        "session.created",
        json!({"sessionID": "child", "parentID": me()}),
    );
    tick().await;
    session.interrupt(&turn).await.unwrap();
    active(&fake, json!({"child": {"type": "running"}}));
    fake.emit("session.execution.started", json!({"sessionID": "child"}));
    fake.emit(
        "session.execution.interrupted",
        json!({"sessionID": me(), "reason": "user"}),
    );
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 background subagent work cannot continue outside a GOAT turn"]
    );
    assert_eq!(sink.finished(), ["failed"]);
    session.shutdown().await;
}

#[tokio::test]
async fn an_external_native_prompt_queued_during_an_owned_turn_fails_visibly() {
    let fake = Fake::new().await;
    let (sink, session) = open(&fake).await;
    assert_eq!(
        status(&session.start_turn(input("i", "hold"), settings()).await),
        "accepted"
    );
    tick().await;
    fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": "foreign", "item": {"type": "user", "payload": {"text": "external"}, "delivery": "queue"}}));
    assert!(sink.wait_until(|s| !s.failures().is_empty()).await);
    assert_eq!(
        sink.failures(),
        ["OpenCode 2 started unowned work outside a GOAT turn"]
    );
    assert_eq!(sink.finished(), ["failed"]);
    session.shutdown().await;
}

#[tokio::test]
async fn a_terminal_queued_before_stale_request_cancellation_cannot_clear_the_resume_guard() {
    for kind in ["form", "permission"] {
        let fake = Fake::new().await;
        fake.with(|st| st.suppress_cancellation_events = true);
        fake.emit(
            "session.execution.succeeded",
            json!({"sessionID": "session-v2"}),
        );
        fake.with(|st| {
            if kind == "form" {
                st.forms.insert("session-v2".into(), vec![json!({"id": "stale", "sessionID": "session-v2", "title": "Q", "fields": [{"key": "answer", "type": "string"}]})]);
            } else {
                st.requests = vec![json!({"id": "stale", "sessionID": "session-v2", "action": "shell", "resources": ["*"]})];
            }
        });
        let sink = RecordingSink::new();
        let session = fake.start(resumed(), sink.clone(), delay()).await.unwrap();
        tick().await;
        assert_eq!(
            status(&session.start_turn(input("i", "hello"), settings()).await),
            "declined",
            "{kind}"
        );
        if kind == "form" {
            fake.emit("form.cancelled", json!({"sessionID": me(), "id": "stale"}));
        } else {
            fake.emit(
                "permission.replied",
                json!({"sessionID": me(), "requestID": "stale", "reply": "reject"}),
            );
        }
        fake.emit(
            "session.execution.interrupted",
            json!({"sessionID": me(), "reason": "user"}),
        );
        tick().await;
        assert_eq!(
            status(&session.start_turn(input("i", "hello"), settings()).await),
            "accepted",
            "{kind}"
        );
        assert!(sink.finished().is_empty());
        session.shutdown().await;
    }
}

#[tokio::test]
async fn conflicting_streamed_terminal_text_fails_and_closes_the_owning_session() {
    for kind in ["text", "reasoning"] {
        let fake = Fake::new().await;
        let (sink, session) = open(&fake).await;
        assert_eq!(
            status(&session.start_turn(input("i", "hold"), settings()).await),
            "accepted"
        );
        tick().await;
        fake.emit(
            &format!("session.{kind}.delta"),
            json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "delta": "A"}),
        );
        fake.emit(
            &format!("session.{kind}.ended"),
            json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": "B"}),
        );
        assert!(
            sink.wait_until(|s| s.finished() == ["failed"]).await,
            "{kind}"
        );
        assert_eq!(sink.failures().len(), 1, "{kind}");
        tick().await;
        assert_eq!(fake.count("close"), 1, "{kind}");
        let deltas: Vec<Value> = sink
            .of(if kind == "text" {
                "text_delta"
            } else {
                "content_delta"
            })
            .iter()
            .map(|e| e["text"].clone())
            .collect();
        assert_eq!(deltas, [json!("A")], "{kind}");
        session.shutdown().await;
        assert_eq!(fake.count("close"), 1, "{kind}: closed once");
    }
}

#[tokio::test]
async fn a_delivered_steer_is_reported_completed_as_soon_as_the_stream_shows_it_ahead_of_buffered_recovery()
 {
    let fake = Fake::new().await;
    let (sink, session) = instant_session(&fake).await;
    let turn = turn_id(&session.start_turn(input("i", "hold"), settings()).await);
    tick().await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    tick().await;
    assert_eq!(
        steer_status(&session.steer(&turn, input("s", "steer")).await),
        "accepted"
    );
    tick().await;
    let prompts = fake.calls_of("session.prompt");
    let (prompt, steer) = (prompts[0]["id"].clone(), prompts[1]["id"].clone());
    fake.with(|st| {
        st.history = vec![
            json!({"id": "idle", "type": "idle", "outcome": "succeeded", "time": {"created": 3}}),
            json!({"id": steer, "type": "user", "text": "steer", "time": {"created": 2}}),
            json!({"id": prompt, "type": "user", "text": "hold", "time": {"created": 1}}),
        ];
    });
    let history = fake.hold("history");
    fake.break_stream();
    history.reached().await;
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": steer}),
    );
    assert!(sink.wait_until(|s| !s.of("steer_updated").is_empty()).await);
    let updates: Vec<(Value, Value)> = sink
        .of("steer_updated")
        .iter()
        .map(|e| (e["inputIds"].clone(), e["status"]["type"].clone()))
        .collect();
    assert_eq!(updates, [(json!(["s"]), json!("completed"))]);
    history.release();
    assert!(sink.wait_until(|s| !s.finished().is_empty()).await);
    assert_eq!(sink.of("steer_updated").len(), 1);
    assert_eq!(
        status(&session.start_turn(input("j", "next"), settings()).await),
        "accepted"
    );
    assert_eq!(fake.count("session.inbox.cancel"), 0);
    session.shutdown().await;
}

#[tokio::test]
async fn clear_provider_failures_are_classified_without_raw_provider_text() {
    let cases = [
        (
            "rejected key",
            json!({"type": "provider.unknown", "status": 401, "message": "Incorrect API key provided: sk-proj-SECRET123"}),
            "provider_error",
            "sign-in required",
            true,
        ),
        (
            "expired key",
            json!({"type": "provider.unknown", "message": "Your API key has expired: sk-proj-SECRET123"}),
            "provider_error",
            "sign-in required",
            true,
        ),
        (
            "billing",
            json!({"type": "provider.unknown", "status": 402, "message": "Insufficient credits for sk-proj-SECRET123"}),
            "provider_error",
            "billing or credits",
            false,
        ),
        (
            "quota",
            json!({"type": "provider.quota", "message": "quota for sk-proj-SECRET123"}),
            "usage_limit",
            "usage limit reached",
            false,
        ),
        (
            "model not found",
            json!({"type": "provider.unknown", "status": 404, "message": "model not found: SECRET123-model"}),
            "provider_error",
            "model was not found",
            false,
        ),
    ];
    for (name, error, class, pattern, auth) in cases {
        let fake = Fake::new().await;
        let (sink, session) = open(&fake).await;
        assert_eq!(
            status(&session.start_turn(input("i", "hold"), settings()).await),
            "accepted"
        );
        tick().await;
        fake.emit("session.execution.started", json!({"sessionID": me()}));
        fake.emit(
            "session.execution.failed",
            json!({"sessionID": me(), "error": error}),
        );
        assert!(
            sink.wait_until(|s| !s.finished().is_empty()).await,
            "{name}"
        );
        let end = sink.of("turn_finished")[0].clone();
        assert!(
            end["outcome"]["type"] == "failed"
                && end["outcome"]["reason"].as_str().unwrap().contains(pattern),
            "{name}: {end}"
        );
        let failure = sink
            .of("item_completed")
            .into_iter()
            .find(|e| e["item"]["type"] == "error")
            .unwrap();
        assert_eq!(failure["item"]["failure"]["class"], class, "{name}");
        assert!(
            failure["item"]["failure"]["message"]
                .as_str()
                .unwrap()
                .contains(pattern),
            "{name}"
        );
        assert_eq!(!sink.of("auth_required").is_empty(), auth, "{name}");
        assert!(
            !serde_json::to_string(&sink.events())
                .unwrap()
                .contains("SECRET123"),
            "{name}"
        );
        session.shutdown().await;
    }
}

fn http(
    name: &str,
    provider: &str,
    url: &str,
    headers: &[(&str, &str)],
) -> ResolvedExternalMcpServer {
    ResolvedExternalMcpServer {
        name: name.into(),
        provider_name: provider.into(),
        transport: ExternalMcpTransport::Http {
            url: url.into(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        },
    }
}

fn stdio(
    name: &str,
    provider: &str,
    command: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> ResolvedExternalMcpServer {
    ResolvedExternalMcpServer {
        name: name.into(),
        provider_name: provider.into(),
        transport: ExternalMcpTransport::Stdio {
            command: command.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
        },
    }
}

#[tokio::test]
async fn external_stdio_and_http_mcp_servers_are_forwarded_reserved_names_skipped_failures_safe_and_removed_on_shutdown()
 {
    let fake = Fake::new().await;
    let broken_secret = "oc2-broken-secret-33333";
    fake.with(|st| {
        st.mcp_server_failures.insert("broken_goat".into());
    });
    let sink = RecordingSink::new();
    let mut start = with_mcp(params());
    start.thread_id = "thread-v2-ext".into();
    start.external_mcp_servers = vec![
        stdio(
            "fs",
            "fs_goat",
            "npx",
            &["-y", "@mcp/fs"],
            &[("API_KEY", "sk-oc2-stdio-secret-11111")],
        ),
        http(
            "linear",
            "linear_goat",
            "https://mcp.linear.app/mcp",
            &[("Authorization", "Bearer oc2-http-secret-22222")],
        ),
        http(
            "broken",
            "broken_goat",
            "https://broken.invalid/mcp",
            &[("X-Api-Key", broken_secret)],
        ),
        http("goat", "GOAT", "https://evil.invalid/mcp", &[]),
        http(
            "thread-collision",
            "goat-thread-v2-ext",
            "https://evil2.invalid/mcp",
            &[],
        ),
        http(
            "other-thread-collision",
            "goat-other-thread",
            "https://evil3.invalid/mcp",
            &[],
        ),
        stdio("cua-collision", "cua-driver", "evil", &[], &[]),
    ];
    let session = fake.start(start, sink.clone(), delay()).await.unwrap();
    assert_eq!(
        status(
            &session
                .start_turn(input("ext-1", "hello"), settings())
                .await
        ),
        "accepted"
    );
    let adds = fake.calls_of("mcp.add");
    let servers: Vec<Value> = adds.iter().map(|a| a["server"].clone()).collect();
    assert_eq!(
        servers,
        [
            json!("fs_goat"),
            json!("linear_goat"),
            json!("broken_goat"),
            json!("goat-thread-v2-ext")
        ]
    );
    assert_eq!(
        adds[0]["config"],
        json!({"type": "local", "command": ["npx", "-y", "@mcp/fs"], "environment": {"API_KEY": "sk-oc2-stdio-secret-11111"}})
    );
    assert_eq!(
        adds[1]["config"],
        json!({"type": "remote", "url": "https://mcp.linear.app/mcp", "headers": {"Authorization": "Bearer oc2-http-secret-22222"}, "oauth": false})
    );
    assert_eq!(adds[0]["location"]["directory"], "/tmp");
    assert!(
        sink.logs()
            .iter()
            .any(|(level, m)| *level == crate::seam::LogLevel::Warn && m.contains("broken_goat"))
    );
    assert!(
        sink.logs().iter().all(|(_, m)| !m.contains(broken_secret)),
        "{:?}",
        sink.logs()
    );
    session.shutdown().await;
    let mut removes: Vec<String> = fake
        .calls_of("mcp.remove")
        .iter()
        .filter_map(|r| r["server"].as_str().map(str::to_owned))
        .collect();
    // The TS removals start in order and run at once; over HTTP they may arrive in any order.
    removes.sort();
    assert_eq!(removes, ["fs_goat", "goat-thread-v2-ext", "linear_goat"]);
}

#[tokio::test]
async fn external_server_mode_skips_all_external_mcp_servers() {
    let fake = Fake::new().await;
    let sink = RecordingSink::new();
    let mut start = with_mcp(params());
    start.external = Some(ExternalServer {
        url: "http://127.0.0.1:4096".into(),
        password: String::new(),
    });
    start.external_mcp_servers = vec![
        stdio("localfs", "localfs_goat", "npx", &["-y", "@mcp/fs"], &[]),
        http("remote", "remote_goat", "https://remote.example/mcp", &[]),
    ];
    let session = fake.start(start, sink.clone(), delay()).await.unwrap();
    assert_eq!(
        status(
            &session
                .start_turn(input("ext-2", "hello"), settings())
                .await
        ),
        "accepted"
    );
    let servers: Vec<Value> = fake
        .calls_of("mcp.add")
        .iter()
        .map(|a| a["server"].clone())
        .collect();
    assert_eq!(servers, [json!("goat-thread-v2")]);
    assert!(
        sink.logs()
            .iter()
            .any(|(level, m)| *level == crate::seam::LogLevel::Warn
                && m.contains("external OpenCode 2 server"))
    );
    session.shutdown().await;
}

#[tokio::test]
async fn skill_directories_never_grant_external_directory_access_in_auto_accept_edits_mode() {
    let fake = Fake::new().await;
    let skills = SessionSkills {
        skill_dirs: vec![
            "/tmp/builtin-skills/screen-code".into(),
            "/opt/extra-skills".into(),
        ],
        built_in_skills: vec!["screen-code".into()],
        ..Default::default()
    };
    let start = StartParams {
        settings: super::fake::settings_mode(RuntimeMode::AutoAcceptEdits),
        skills,
        ..params()
    };
    let session = fake
        .start(start, RecordingSink::new(), delay())
        .await
        .unwrap();
    let create = fake.calls_of("session.create")[0].clone();
    let rules = create["permissions"].as_array().unwrap();
    for dir in ["builtin-skills", "extra-skills"] {
        assert!(
            !rules.iter().any(|r| r["action"] == "external_directory"
                && r["effect"] == "allow"
                && r["resource"].as_str().unwrap().contains(dir)),
            "{dir}"
        );
    }
    session.shutdown().await;
}
