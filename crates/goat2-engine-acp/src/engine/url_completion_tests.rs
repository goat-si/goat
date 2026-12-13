//! Exercise consent and completion on the real adapter with in-memory ACP responders.

use super::test_support::{active_turn, test_responder, test_shared};
use super::*;
use crate::registry::coordinator::URL_AUTH_ACTION_TTL;

fn session() -> (AcpSession, mpsc::UnboundedReceiver<EngineEvent>) {
    let (mut shared, events) = test_shared();
    let config = Arc::get_mut(&mut shared).unwrap();
    let delay = Duration::from_secs(3);
    config.idle_turn_settlement = Some(IdleTurnSettlement {
        after_schedule: delay,
        after_silence: delay,
    });
    config.transcript_settlement = Some(TranscriptSettlementPolicy {
        settle_delay: delay,
        poll_interval: delay,
        ceiling: delay,
    });
    let mut turn = active_turn(1, "original");
    turn.transcript_baseline = Some(Default::default());
    turn.transcript_settle_armed = true;
    shared.state.lock().unwrap().turn = Some(turn);
    (AcpSession { shared }, events)
}

async fn open_url(
    session: &AcpSession,
    events: &mut mpsc::UnboundedReceiver<EngineEvent>,
    method: &str,
    id: Option<&str>,
) -> (String, futures::channel::mpsc::UnboundedReceiver<String>) {
    let mut params = json!({"mode":"url","url":"https://example.invalid/login"});
    if let Some(id) = id {
        params["elicitationId"] = json!(id);
    }
    let (responder, lines) = test_responder(method, params.clone()).await;
    session.shared.on_request(method, params, responder);
    let EngineEvent::AuthRequired {
        key: Some(key),
        turn_id: Some(turn),
        ..
    } = events.try_recv().unwrap()
    else {
        panic!("missing manual sign-in")
    };
    assert_eq!(turn, "turn-1");
    (key, lines)
}

fn answer(outcome: RequestOutcome) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: None,
    }
}

async fn check_reply(mut lines: futures::channel::mpsc::UnboundedReceiver<String>, result: Value) {
    let line = tokio::time::timeout(Duration::from_secs(1), futures::StreamExt::next(&mut lines))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["result"],
        result
    );
}

fn timers(shared: &Shared, armed: bool) -> (u64, u64) {
    let state = shared.state.lock().unwrap();
    let turn = state.turn.as_ref().expect("original turn still active");
    assert_eq!(turn.turn_id, "turn-1");
    assert_eq!(turn.prompt_seq, 1);
    assert_eq!(turn.idle_timer.is_some(), armed, "idle watchdog");
    assert_eq!(
        turn.transcript_timer.is_some(),
        armed,
        "transcript watchdog"
    );
    (turn.idle_generation, turn.transcript_generation)
}

fn complete(shared: &Arc<Shared>, id: &str) {
    shared.on_notification("elicitation/complete", json!({"elicitationId":id}));
}

#[tokio::test(start_paused = true)]
async fn early_completion_leaves_the_manual_answer_open() {
    let (session, mut events) = session();
    let (key, lines) = open_url(&session, &mut events, "elicitation/create", Some("a")).await;
    complete(&session.shared, "a");
    assert!(
        events.try_recv().is_err(),
        "unsolicited completion closed the request"
    );
    session
        .answer_request(&key, answer(RequestOutcome::Decline))
        .await
        .unwrap();
    check_reply(lines, json!({"action":"decline"})).await;
    let generation = timers(&session.shared, true);
    complete(&session.shared, "a");
    assert_eq!(timers(&session.shared, true), generation);
}

#[tokio::test(start_paused = true)]
async fn explicit_accept_holds_both_watchdogs_until_matching_completion_once() {
    let (session, mut events) = session();
    let shared = &session.shared;
    let (key, lines) = open_url(&session, &mut events, "session/elicitation", Some("a")).await;
    session
        .answer_request(&key, answer(RequestOutcome::Accept))
        .await
        .unwrap();
    check_reply(lines, json!({"action":{"action":"accept"}})).await;
    let (idle, transcript) = timers(shared, false);
    assert!(!shared.finalize_idle(
        "turn-1",
        1,
        idle,
        IdleOutcome::SilenceTimeout(Duration::from_secs(3))
    ));
    assert!(!shared.finalize_transcript_done("turn-1", 1, transcript, None));
    tokio::time::advance(Duration::from_secs(4)).await;
    complete(shared, "other");
    shared.on_notification(
        "elicitation/complete",
        json!({"elicitationId":"a","sessionId":"other"}),
    );
    complete(shared, " a ");
    shared.on_notification(
        "elicitation/complete",
        json!({"_meta":{"elicitationId":"a"}}),
    );
    assert_eq!(timers(shared, false), (idle, transcript));
    shared.on_notification("session/elicitation/complete", json!({"elicitationId":"a"}));
    let generation = timers(shared, true);
    complete(shared, "a");
    assert_eq!(timers(shared, true), generation);
    assert!(events.try_recv().is_err());
    assert!(shared.finalize_transcript_done("turn-1", 1, generation.1, None));
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(
        |event| matches!(event, EngineEvent::TurnFinished { turn_id, .. } if turn_id == "turn-1")
    ));
}

#[tokio::test(start_paused = true)]
async fn missing_completion_expires_and_late_notification_is_inert() {
    let (session, mut events) = session();
    let (key, lines) = open_url(&session, &mut events, "elicitation/create", Some("a")).await;
    session
        .answer_request(&key, answer(RequestOutcome::Accept))
        .await
        .unwrap();
    check_reply(lines, json!({"action":"accept"})).await;
    tokio::time::advance(URL_AUTH_ACTION_TTL - Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    timers(&session.shared, false);
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    let generation = timers(&session.shared, true);
    complete(&session.shared, "a");
    assert_eq!(timers(&session.shared, true), generation);
}

async fn accept_url(
    session: &AcpSession,
    events: &mut mpsc::UnboundedReceiver<EngineEvent>,
    id: Option<&str>,
) -> String {
    let (key, lines) = open_url(session, events, "elicitation/create", id).await;
    session
        .answer_request(&key, answer(RequestOutcome::Accept))
        .await
        .unwrap();
    check_reply(lines, json!({"action":"accept"})).await;
    key
}

#[tokio::test(start_paused = true)]
async fn independent_connections_and_distinct_urls_wait_separately() {
    let (first, mut events) = session();
    let (second, mut other) = session();
    accept_url(&first, &mut events, Some("a")).await;
    accept_url(&first, &mut events, Some("b")).await;
    accept_url(&second, &mut other, Some("a")).await;
    complete(&second.shared, "a");
    timers(&second.shared, true);
    complete(&first.shared, "b");
    timers(&first.shared, false);
    complete(&first.shared, "a");
    timers(&first.shared, true);
}

#[tokio::test(start_paused = true)]
async fn synthetic_and_reused_ids_remain_manual_only() {
    let (session, mut events) = session();
    let shared = &session.shared;
    let (key, lines) = open_url(&session, &mut events, "elicitation/create", None).await;
    complete(shared, "1");
    session
        .answer_request(&key, answer(RequestOutcome::Accept))
        .await
        .unwrap();
    check_reply(lines, json!({"action":"accept"})).await;
    timers(shared, true);
    let first = accept_url(&session, &mut events, Some("a")).await;
    timers(shared, false);
    complete(shared, "a");
    timers(shared, true);
    let second = accept_url(&session, &mut events, Some("a")).await;
    assert_ne!(first, second, "the host ignores already answered keys");
    let generation = timers(shared, true);
    complete(shared, "a");
    assert_eq!(timers(shared, true), generation);
}

#[tokio::test(start_paused = true)]
async fn provider_terminal_and_stop_win_and_stale_completion_cannot_touch_next_turn() {
    for stop in [false, true] {
        let (session, mut events) = session();
        let shared = &session.shared;
        accept_url(&session, &mut events, Some("a")).await;
        timers(shared, false);
        if stop {
            session.interrupt("turn-1").await.unwrap();
        } else {
            assert!(shared.settle("turn-1", 1, Ok(json!({"stopReason":"end_turn"}))));
        }
        assert!(shared.state.lock().unwrap().turn.is_none());
        let mut next = active_turn(1, "next");
        next.turn_id = "turn-2".into();
        shared.state.lock().unwrap().turn = Some(next);
        complete(shared, "a");
        tokio::time::advance(URL_AUTH_ACTION_TTL).await;
        tokio::task::yield_now().await;
        let state = shared.state.lock().unwrap();
        let turn = state.turn.as_ref().unwrap();
        assert_eq!((turn.idle_generation, turn.transcript_generation), (0, 0));
    }
}

#[tokio::test(start_paused = true)]
async fn completion_cannot_close_a_form() {
    let (session, mut events) = session();
    let params = json!({
        "mode":"form","elicitationId":"a","message":"Choose a name",
        "requestedSchema":{"type":"object","properties":{"name":{"type":"string"}}}
    });
    let (responder, lines) = test_responder("elicitation/create", params.clone()).await;
    session
        .shared
        .on_request("elicitation/create", params, responder);
    let EngineEvent::RequestOpened { key, .. } = events.try_recv().unwrap() else {
        panic!("missing form")
    };
    complete(&session.shared, "a");
    assert!(events.try_recv().is_err());
    session
        .answer_request(&key, answer(RequestOutcome::Cancel))
        .await
        .unwrap();
    check_reply(lines, json!({"action":"cancel"})).await;
    timers(&session.shared, true);
}

#[tokio::test(start_paused = true)]
async fn repeated_wire_id_makes_an_existing_wait_ambiguous_until_timeout() {
    let (session, mut events) = session();
    accept_url(&session, &mut events, Some("a")).await;
    let (key, lines) = open_url(&session, &mut events, "elicitation/create", Some("a")).await;
    session
        .answer_request(&key, answer(RequestOutcome::Decline))
        .await
        .unwrap();
    check_reply(lines, json!({"action":"decline"})).await;
    let generation = timers(&session.shared, false);
    complete(&session.shared, "a");
    assert_eq!(timers(&session.shared, false), generation);
    tokio::time::advance(URL_AUTH_ACTION_TTL).await;
    tokio::task::yield_now().await;
    timers(&session.shared, true);
}

#[tokio::test(start_paused = true)]
async fn early_completion_is_not_latched_and_provider_output_is_delivered_while_waiting() {
    let (session, mut events) = session();
    let shared = &session.shared;
    let (key, lines) = open_url(&session, &mut events, "elicitation/create", Some("a")).await;
    complete(shared, "a");
    session
        .answer_request(&key, answer(RequestOutcome::Accept))
        .await
        .unwrap();
    check_reply(lines, json!({"action":"accept"})).await;
    shared.on_notification(
        "session/update",
        json!({
            "sessionId":"sess-1", "update":{"sessionUpdate":"agent_message_chunk",
            "content":{"type":"text","text":"Working"}}
        }),
    );
    assert!(
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(event, EngineEvent::TextDelta { text, .. } if text == "Working"))
    );
    timers(shared, false);
    complete(shared, "a");
    timers(shared, true);
}

#[tokio::test(start_paused = true)]
async fn failed_response_delivery_does_not_leave_a_wait() {
    let (session, mut events) = session();
    let params = json!({"mode":"url","url":"https://example.invalid/login","elicitationId":"a"});
    let (responder, _lines, task) =
        test_support::test_responder_connection("elicitation/create", params.clone()).await;
    session
        .shared
        .on_request("elicitation/create", params, responder);
    let EngineEvent::AuthRequired { key: Some(key), .. } = events.try_recv().unwrap() else {
        panic!("missing sign-in")
    };
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(matches!(
        session
            .answer_request(&key, answer(RequestOutcome::Accept))
            .await,
        Err(EngineError::Transport(_))
    ));
    let generation = timers(&session.shared, true);
    complete(&session.shared, "a");
    assert_eq!(timers(&session.shared, true), generation);
}
