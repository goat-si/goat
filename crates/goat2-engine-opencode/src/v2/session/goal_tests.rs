//! The native goal against a server that answers as OpenCode 2.6.7 does: the events and refusals here
//! were recorded from it.

use goat2_contracts::GoalControlAction::{Clear, Pause, Resume};
use goat2_engine_api::{EngineError, TurnStartResult};
use serde_json::{Value, json};

use super::super::fake::{Fake, FakeState, input, params, settings, tick};
use super::super::session_tests::{me, open, status, turn_id};
use super::super::wakes_tests::offers;
use super::super::{Session, state::MAX_BUFFERED_EVENTS};
use super::parse;
use crate::seam::{Backend, StartParams};
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::delay;

fn goal(status: &str, rounds: u64) -> Value {
    json!({"id": "g", "objective": "Write proof", "status": status, "rounds": rounds, "maxRounds": 50, "boot": "b", "updatedAt": 1, "reason": "more to do"})
}

/// What the host is shown for [goal].
fn shown(status: &str, rounds: u64) -> Value {
    json!({"objective": "Write proof", "status": status, "checks": rounds, "lastCheck": "more to do"})
}

fn changed(fake: &Fake, goal: Value) {
    fake.emit(
        "rpc.opencode.goal.changed",
        json!({"sessionID": me(), "goal": goal}),
    );
}

fn goals(sink: &RecordingSink) -> Vec<Value> {
    (sink.of("goal_updated").iter())
        .map(|event| event["goal"].clone())
        .collect()
}

fn commands(fake: &Fake) -> Vec<Value> {
    (fake.calls_of("session.command").iter())
        .map(|call| call["text"].clone())
        .collect()
}

async fn server(goal: Value) -> Fake {
    let fake = Fake::with_version("2.6.7").await;
    fake.with(|st: &mut FakeState| st.goal = goal);
    fake
}

/// A session that resumed on fake, with its goal read.
async fn resumed(fake: &Fake) -> (std::sync::Arc<RecordingSink>, Session) {
    let sink = RecordingSink::new();
    let start = StartParams {
        resume: Some(me().into()),
        ..params()
    };
    let session = fake.start(start, sink.clone(), delay()).await.unwrap();
    assert!(sink.wait_until(|s| goals(s).len() == 1).await);
    (sink, session)
}

/// The goal's input and the work it starts, as the server sends them.
fn goal_starts(fake: &Fake) {
    fake.emit("session.inbox.enqueued", json!({"sessionID": me(), "inboxID": "msg_goal", "item": {"type": "synthetic", "delivery": "steer", "payload": {"text": "A goal is now active", "metadata": {"source": "goal", "goalID": "g"}}}}));
    changed(fake, goal("active", 0));
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    fake.emit(
        "session.inbox.delivered",
        json!({"sessionID": me(), "inboxID": "msg_goal"}),
    );
}

#[test]
fn only_a_whole_goal_of_a_known_status_is_read() {
    assert_eq!(parse(&Value::Null), Ok(None));
    let read = parse(&goal("complete", 3)).unwrap();
    assert_eq!(json!(read), shown("complete", 3));
    for (field, value) in [
        ("status", json!("new")),
        ("objective", json!("")),
        ("rounds", json!(-1)),
    ] {
        let mut broken = goal("active", 1);
        broken[field] = value;
        assert_eq!(parse(&broken), Err(()), "{field}");
    }
}

#[tokio::test]
async fn a_resumed_session_shows_its_goal_and_every_change_of_it_once() {
    let fake = server(goal("paused", 2)).await;
    let (sink, session) = resumed(&fake).await;
    let read = &fake.calls_of("goal.get")[0];
    assert_eq!(read["input"], json!({"sessionID": me()}));
    changed(&fake, goal("paused", 2));
    changed(&fake, goal("active", 3));
    fake.emit(
        "rpc.opencode.goal.changed",
        json!({"sessionID": "someone-else", "goal": goal("complete", 9)}),
    );
    changed(&fake, Value::Null);
    assert!(sink.wait_until(|s| goals(s).len() >= 3).await);
    assert_eq!(
        goals(&sink),
        [shown("paused", 2), shown("active", 3), Value::Null]
    );
    // A change this build cannot read is asked for.
    fake.with(|st| st.goal = goal("complete", 4));
    changed(&fake, json!({"objective": "x", "status": "new"}));
    assert!(
        sink.wait_until(|s| goals(s).last() == Some(&shown("complete", 4)))
            .await
    );
    session.shutdown().await;
}

#[tokio::test]
async fn a_goal_that_changed_while_the_stream_was_gone_is_read_again() {
    let fake = server(goal("active", 1)).await;
    let (sink, session) = resumed(&fake).await;
    fake.with(|st| st.goal = goal("paused", 5));
    fake.break_stream();
    assert!(
        sink.wait_until(|s| goals(s).last() == Some(&shown("paused", 5)))
            .await
    );
    session.shutdown().await;
}

#[tokio::test]
async fn an_answer_older_than_a_change_does_not_replace_it() {
    let fake = server(goal("active", 1)).await;
    let (sink, session) = resumed(&fake).await;
    let gate = fake.hold("goal");
    let reading = tokio::spawn({
        let inner = session.inner.clone();
        async move { inner.read_goal().await.map(|goal| json!(goal)) }
    });
    gate.reached().await;
    changed(&fake, goal("complete", 7));
    assert!(sink.wait_until(|s| goals(s).len() == 2).await);
    gate.release();
    assert_eq!(reading.await.unwrap().unwrap(), shown("complete", 7));
    assert_eq!(goals(&sink), [shown("active", 1), shown("complete", 7)]);
    session.shutdown().await;
}

#[tokio::test]
async fn pause_and_clear_change_the_goal_and_take_one_already_done() {
    let fake = server(goal("active", 1)).await;
    let (sink, session) = resumed(&fake).await;
    // Twice each: a person's stop pauses the goal in the server before GOAT asks for it.
    for (action, left, cleared) in [
        (Pause, shown("paused", 1), false),
        (Pause, shown("paused", 1), false),
        (Clear, Value::Null, true),
        (Clear, Value::Null, false),
        (Pause, Value::Null, false),
    ] {
        let done = session.goal_control(action).await.unwrap();
        assert_eq!((json!(done.goal), done.cleared), (left, cleared));
        assert_eq!(done.resumed_turn_id, None);
    }
    assert_eq!(
        commands(&fake),
        ["pause", "pause", "clear", "clear", "pause"]
    );
    assert_eq!(
        goals(&sink),
        [shown("active", 1), shown("paused", 1), Value::Null]
    );
    assert_eq!(fake.count("session.prompt"), 0);
    session.shutdown().await;
}

#[tokio::test]
async fn resume_offers_the_work_it_starts_and_needs_a_paused_goal_and_an_idle_session() {
    let fake = server(goal("paused", 1)).await;
    let (sink, session) = resumed(&fake).await;
    let done = session.goal_control(Resume).await.unwrap();
    assert_eq!(json!(done.goal), shown("active", 1));
    goal_starts(&fake);
    assert!(sink.wait_until(|s| offers(s).len() == 1).await);
    let busy = session.goal_control(Resume).await;
    assert!(matches!(busy, Err(EngineError::NotAllowed(_))), "{busy:?}");
    assert_eq!(commands(&fake), ["resume"]);
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    tick().await;
    let none = session.goal_control(Resume).await;
    assert!(matches!(none, Err(EngineError::NotAllowed(_))), "{none:?}");
    session.shutdown().await;
}

#[tokio::test]
async fn a_server_that_does_not_answer_or_is_too_old_changes_nothing() {
    let fake = server(goal("active", 1)).await;
    let (sink, session) = resumed(&fake).await;
    fake.with(|st| st.command_failure = true);
    let failed = session.goal_control(Pause).await;
    assert!(
        matches!(failed, Err(EngineError::Transport(_))),
        "{failed:?}"
    );
    assert_eq!(goals(&sink).len(), 1);
    session.shutdown().await;

    let old = Fake::with_version("2.2.4").await;
    let (_sink, session) = open(&old).await;
    let refused = session.goal_control(Pause).await;
    assert!(matches!(refused, Err(EngineError::Unsupported(_))));
    session
        .start_turn(input("i", "/goal Write proof"), settings())
        .await;
    assert_eq!(old.count("session.command"), 0);
    assert_eq!(
        old.calls_of("session.prompt")[0]["text"],
        "/goal Write proof"
    );
    session.shutdown().await;
}

#[tokio::test]
async fn a_goal_message_starts_the_goal_as_its_turn() {
    let fake = server(Value::Null).await;
    let (sink, session) = open(&fake).await;
    let started = session
        .start_turn(input("i", "/goal Write proof"), settings())
        .await;
    let turn = turn_id(&started);
    goal_starts(&fake);
    fake.emit(
        "session.text.ended",
        json!({"sessionID": me(), "assistantMessageID": "m", "ordinal": 0, "text": "working"}),
    );
    changed(&fake, goal("complete", 1));
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    assert_eq!(sink.of("turn_finished")[0]["turnId"], turn);
    assert_eq!(sink.text(), "working");
    assert_eq!(commands(&fake), ["Write proof"]);
    assert_eq!(fake.count("session.prompt"), 0);
    assert_eq!(goals(&sink).last(), Some(&shown("complete", 1)));
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

/// The session's own background work runs when the person sets a goal, and ends before it.
#[tokio::test]
async fn a_goal_set_over_background_work_ends_with_its_own_work() {
    let fake = server(Value::Null).await;
    let (sink, session) = open(&fake).await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| offers(s).len() == 1).await);
    let started = session
        .start_turn(input("i", "/goal Write proof"), settings())
        .await;
    assert_eq!(status(&started), "accepted");
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    goal_starts(&fake);
    tick().await;
    assert!(sink.finished().is_empty(), "the goal still works");
    fake.emit("session.execution.succeeded", json!({"sessionID": me()}));
    assert!(sink.wait_until(|s| s.finished() == ["done"]).await);
    session.shutdown().await;
}

#[tokio::test]
async fn goal_messages_that_start_no_work_end_at_once_and_refused_ones_say_so() {
    let fake = server(goal("active", 1)).await;
    let (sink, session) = resumed(&fake).await;
    for text in ["/goal", "/goal pause", "/goal clear"] {
        let answer = session.start_turn(input("i", text), settings()).await;
        assert_eq!(status(&answer), "accepted", "{text}");
    }
    assert_eq!(sink.finished(), ["done", "done", "done"]);
    assert_eq!(commands(&fake), ["pause", "clear"]);
    // Refused by the server: the session goes on.
    let refused = session
        .start_turn(input("i", "/goal resume"), settings())
        .await;
    let TurnStartResult::Declined { reason } = refused else {
        panic!("{refused:?}");
    };
    assert!(reason.contains("no paused goal"), "{reason}");
    let next = session.start_turn(input("i", "hello"), settings()).await;
    assert_eq!(status(&next), "accepted");
    assert!(sink.failures().is_empty());
    session.shutdown().await;
}

/// Goal changes are no work of the session: they fill no buffer and end no turn.
#[tokio::test]
async fn many_goal_changes_do_not_fill_the_buffer_of_held_work() {
    let fake = server(goal("active", 1)).await;
    let (sink, session) = resumed(&fake).await;
    fake.emit("session.execution.started", json!({"sessionID": me()}));
    for round in 0..=MAX_BUFFERED_EVENTS as u64 {
        changed(&fake, goal("active", round));
    }
    let last = shown("active", MAX_BUFFERED_EVENTS as u64);
    assert!(sink.wait_until(|s| goals(s).last() == Some(&last)).await);
    assert!(sink.failures().is_empty() && offers(&sink).len() == 1);
    session.shutdown().await;
}
