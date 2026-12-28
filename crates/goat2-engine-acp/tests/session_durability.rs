//! What a session keeps when its agent process ends and starts again, or when the agent repeats a request
//! that is still open, against the fake agent (`src/bin/acp_mock_agent.rs`). No real agent, login or network.

use std::time::Duration;

use goat2_contracts::{RequestOutcome, RuntimeMode};
use goat2_engine_api::{EngineEvent, RequestAnswer, TurnOutcome};
use serde_json::{Value, json};

#[path = "support/scripted_agent.rs"]
mod scripted_agent;
use scripted_agent::*;

fn question(id: &str) -> Value {
    json!({
        "sessionId": "$SESSION", "elicitationId": id, "mode": "form", "message": "Which branch?",
        "requestedSchema": {"type": "object", "required": ["branch"], "properties": {
            "branch": {"type": "string", "title": "Which branch?", "enum": ["main", "next"]}}}
    })
}

const QUESTION: &str = "elicitation/create";

#[tokio::test]
async fn an_open_approval_keeps_its_key_when_the_agent_comes_back() {
    let agent = Agent::new("some-agent", RuntimeMode::ApprovalRequired);
    let request = command_request("call-1", "make");
    let (key, session) = agent.ends_while_asking(PERMISSION, &request).await;

    agent.plays(&[json!({"request": PERMISSION, "params": request})]);
    let mut handle = agent.start(Some(session)).await;
    let replayed = tokio::time::timeout(Duration::from_secs(5), until(&mut handle, opened))
        .await
        .expect("the open request is shown again");
    assert_eq!(replayed, key);

    agent.go(&handle).await;
    // The agent asks again: the same request, so nothing new opens before the answer.
    until(&mut handle, |event| {
        assert_eq!(opened(event), None, "asked twice");
        matches!(
            event,
            EngineEvent::TurnStarted { .. } | EngineEvent::ItemStarted { .. }
        )
        .then_some(())
    })
    .now_or_answered(&agent)
    .await;
    handle
        .session
        .answer_request(&key, answer(RequestOutcome::Accept))
        .await
        .expect("the answer is taken");
    let (events, outcome) = rest(&mut handle).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        events.iter().all(|event| opened(event).is_none()),
        "{events:?}"
    );
    assert!(text(&events).contains(r#""optionId":"yes""#), "{events:?}");
    assert!(notices(&events).is_empty(), "{events:?}");
    handle.session.shutdown().await;
}

/// Waits for a turn without needing a first event from it: an agent that only asks sends none.
trait NowOrAnswered: Future<Output = ()> + Sized {
    async fn now_or_answered(self, agent: &Agent) {
        let log = agent.path("log");
        let prompted = async {
            while std::fs::read_to_string(&log)
                .unwrap_or_default()
                .matches("session/prompt")
                .count()
                < 2
            {
                // discipline-allow: test-fixed-sleep a poll of the agent's log, bounded below
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let either = async {
            tokio::select! { () = self => {}, () = prompted => {} }
        };
        tokio::time::timeout(Duration::from_secs(10), either)
            .await
            .expect("the agent got the prompt");
    }
}
impl<F: Future<Output = ()>> NowOrAnswered for F {}

#[tokio::test]
async fn a_question_answered_before_the_agent_repeats_it_is_answered_then() {
    for agent_id in ["devin", "some-agent"] {
        let agent = Agent::new(agent_id, RuntimeMode::FullAccess);
        let request = question("q-1");
        let (key, session) = agent.ends_while_asking(QUESTION, &request).await;

        agent.plays(&[json!({"request": QUESTION, "params": request})]);
        let mut handle = agent.start(Some(session)).await;
        let replayed = tokio::time::timeout(Duration::from_secs(5), until(&mut handle, opened))
            .await
            .expect("the open question is shown again");
        assert_eq!(replayed, key, "{agent_id}");
        let Value::Object(answers) = json!({"branch": "next"}) else {
            unreachable!()
        };
        handle
            .session
            .answer_request(
                &key,
                RequestAnswer {
                    answers: Some(answers),
                    ..answer(RequestOutcome::Answered)
                },
            )
            .await
            .expect("the answer is taken");
        agent.go(&handle).await;
        let (events, outcome) = rest(&mut handle).await;
        assert_eq!(outcome, TurnOutcome::Done);
        assert!(
            events.iter().all(|event| opened(event).is_none()),
            "{events:?}"
        );
        assert!(
            text(&events).contains(r#""branch":"next""#),
            "{agent_id}: {events:?}"
        );
        handle.session.shutdown().await;
    }
}

/// The same call id with another command is another request: it never takes the old one's key or answer.
#[tokio::test]
async fn a_changed_request_never_takes_a_held_answer() {
    let agent = Agent::new("some-agent", RuntimeMode::ApprovalRequired);
    let (key, session) = agent
        .ends_while_asking(PERMISSION, &command_request("call-1", "make"))
        .await;

    agent.plays(&[
        json!({"request": PERMISSION, "params": command_request("call-1", "rm -rf build")}),
    ]);
    let mut handle = agent.start(Some(session)).await;
    handle
        .session
        .answer_request(&key, answer(RequestOutcome::Accept))
        .await
        .expect("the held request takes an answer");
    agent.go(&handle).await;
    let changed = until(&mut handle, |event| match event {
        EngineEvent::RequestOpened { key, .. } => Some(key.clone()),
        _ => None,
    })
    .await;
    assert_ne!(changed, key);
    handle
        .session
        .answer_request(&changed, answer(RequestOutcome::Decline))
        .await
        .unwrap();
    let (events, _) = rest(&mut handle).await;
    assert!(text(&events).contains(r#""optionId":"no""#), "{events:?}");
    assert!(
        notices(&events)
            .iter()
            .any(|n| n.contains("did not ask again")),
        "the undelivered answer is told: {events:?}"
    );
    handle.session.shutdown().await;
}

/// An approval was given under the access mode of that moment. In another one the person is asked again.
#[tokio::test]
async fn an_approval_given_in_another_mode_is_asked_again() {
    let mut agent = Agent::new("some-agent", RuntimeMode::ApprovalRequired);
    let request = command_request("call-1", "make");
    let (key, session) = agent.ends_while_asking(PERMISSION, &request).await;
    agent.plays(&[json!({"request": PERMISSION, "params": request})]);
    let mut handle = agent.start(Some(session)).await;
    handle
        .session
        .answer_request(&key, answer(RequestOutcome::Accept))
        .await
        .expect("the held request takes an answer");
    agent.mode = RuntimeMode::AutoAcceptEdits;
    agent.go(&handle).await;
    let again = tokio::time::timeout(
        Duration::from_secs(10),
        until(&mut handle, |event| match event {
            EngineEvent::RequestOpened { key, .. } => Some(key.clone()),
            EngineEvent::TurnFinished { .. } => Some("the old answer was used".into()),
            _ => None,
        }),
    )
    .await
    .expect("asked again");
    assert!(again.starts_with("permission:") && again != key, "{again}");
    handle
        .session
        .answer_request(&again, answer(RequestOutcome::Decline))
        .await
        .unwrap();
    let (events, _) = rest(&mut handle).await;
    assert!(text(&events).contains(r#""optionId":"no""#), "{events:?}");
    handle.session.shutdown().await;
}

/// An agent that goes on without its question no longer waits for it.
#[tokio::test]
async fn a_held_request_closes_when_the_agent_goes_on_without_it() {
    let agent = Agent::new("some-agent", RuntimeMode::FullAccess);
    let (key, session) = agent.ends_while_asking(QUESTION, &question("q-1")).await;
    agent.plays(&[]);
    let mut handle = agent.start(Some(session.clone())).await;
    agent.go(&handle).await;
    let (events, outcome) = rest(&mut handle).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert!(
        events
            .iter()
            .any(|event| opened(event).as_deref() == Some(&key))
    );
    assert!(closed(&events, &key), "{events:?}");
    handle.session.shutdown().await;

    let mut again = agent.start(Some(session)).await;
    agent.go(&again).await;
    let (events, _) = rest(&mut again).await;
    assert!(
        events.iter().all(|event| opened(event).is_none()),
        "{events:?}"
    );
    again.session.shutdown().await;
}

/// A connection inside the agent that comes back repeats what it was asking: one prompt, and every copy
/// of the request gets the answer.
#[tokio::test]
async fn a_repeated_open_request_is_one_prompt() {
    let agent = Agent::new("devin", RuntimeMode::FullAccess);
    let ask = json!({"requestAsync": QUESTION, "params": question("q-1")});
    agent.plays(&[ask.clone(), ask, json!({"join": true})]);
    let mut handle = agent.start(None).await;
    agent.go(&handle).await;
    let key = until(&mut handle, opened).await;
    // Both copies reached GOAT once the agent has nothing left to write: give the second its turn.
    let second = tokio::time::timeout(Duration::from_millis(500), until(&mut handle, opened)).await;
    assert!(second.is_err(), "asked twice: {second:?}");
    let Value::Object(answers) = json!({"branch": "main"}) else {
        unreachable!()
    };
    handle
        .session
        .answer_request(
            &key,
            RequestAnswer {
                answers: Some(answers),
                ..answer(RequestOutcome::Answered)
            },
        )
        .await
        .unwrap();
    let (events, outcome) = rest(&mut handle).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(
        text(&events).matches(r#""branch":"main""#).count(),
        2,
        "{events:?}"
    );
    handle.session.shutdown().await;
}

/// The person stopped the turn, so what it was asking is over.
#[tokio::test]
async fn a_stopped_turn_leaves_nothing_to_ask_again() {
    let agent = Agent::new("some-agent", RuntimeMode::FullAccess);
    agent.plays(&[
        json!({"requestAsync": QUESTION, "params": question("q-1"), "silent": true}),
        json!({"hang": true}),
    ]);
    let mut handle = agent.start(None).await;
    let session = handle.engine_ref.clone();
    agent.go(&handle).await;
    let turn = until(&mut handle, |event| match event {
        EngineEvent::RequestOpened { turn_id, .. } => Some(turn_id.clone()),
        _ => None,
    })
    .await;
    handle.session.interrupt(&turn).await.unwrap();
    let (_, outcome) = rest(&mut handle).await;
    assert_eq!(outcome, TurnOutcome::Interrupted);
    handle.session.shutdown().await;

    agent.plays(&[]);
    let mut again = agent.start(Some(session)).await;
    agent.go(&again).await;
    let (events, _) = rest(&mut again).await;
    assert!(
        events.iter().all(|event| opened(event).is_none()),
        "{events:?}"
    );
    again.session.shutdown().await;
}
