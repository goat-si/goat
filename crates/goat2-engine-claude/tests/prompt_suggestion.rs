//! Claude's next-prompt suggestions: a session that asks for them says so in `initialize`
//! (`promptSuggestions`) and gets the `prompt_suggestion` line after the turn's result as
//! [EngineEvent::PromptSuggestion] for that turn; a session that did not ask never passes one on.

mod support;

use goat2_contracts::RuntimeMode;
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, EngineInputKind, TurnOutcome, TurnStartResult,
};
use support::*;

const MODEL: &str = "claude-sonnet-5-5";

async fn one_turn(run: &Run, prompt_suggestions: bool) -> (String, Vec<EngineEvent>) {
    let spec = run
        .spec(MODEL, RuntimeMode::ApprovalRequired, None)
        .with_prompt_suggestions(prompt_suggestions);
    let mut handle = run.factory().start(spec).await.expect("start");
    let input = vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: goat2_contracts::InputId::from("input-1"),
        text: "one".to_string(),
        attachments: Vec::new(),
    }];
    let turn_id = match handle
        .session
        .start_turn(input, &settings(MODEL, RuntimeMode::ApprovalRequired))
        .await
    {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("turn not accepted: {other:?}"),
    };
    let mut events = until_finished(&mut handle).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    if prompt_suggestions {
        events.extend(
            until(&mut handle, |e| {
                matches!(e, EngineEvent::PromptSuggestion { .. })
            })
            .await,
        );
    }
    handle.session.shutdown().await;
    while let Ok(Some(event)) =
        tokio::time::timeout(std::time::Duration::from_secs(5), handle.events.recv()).await
    {
        events.push(event);
    }
    (turn_id, events)
}

fn initialize(run: &Run) -> serde_json::Value {
    run.stdin_frames()
        .into_iter()
        .find(|f| f["request"]["subtype"] == "initialize")
        .expect("an initialize request")
}

#[tokio::test]
async fn a_session_that_asked_gets_the_suggestion_for_the_turn_that_finished() {
    let run = Run::new("wire/prompt_suggestion.ndjson");
    let (turn_id, events) = one_turn(&run, true).await;
    assert_eq!(initialize(&run)["request"]["promptSuggestions"], true);
    let suggestions: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::PromptSuggestion { turn_id, text } => {
                Some((turn_id.clone(), text.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        suggestions,
        vec![(turn_id, "Run the tests again".to_owned())]
    );
}

#[tokio::test]
async fn a_session_that_did_not_ask_passes_no_suggestion_on() {
    let run = Run::new("wire/prompt_suggestion.ndjson");
    let (_, events) = one_turn(&run, false).await;
    assert!(
        initialize(&run)["request"]
            .get("promptSuggestions")
            .is_none()
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::PromptSuggestion { .. })),
        "{events:?}"
    );
}

#[tokio::test]
async fn silent_first_turn_and_mid_turn_stray_never_block_second_turns_suggestion() {
    let run = Run::new("wire/prompt_suggestion_multi_turn.ndjson");
    let spec = run
        .spec(MODEL, RuntimeMode::ApprovalRequired, None)
        .with_prompt_suggestions(true);
    let mut handle = run.factory().start(spec).await.expect("start");
    let prompt = |id: &str, text: &str| {
        vec![EngineInput {
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            kind: EngineInputKind::Prompt,
            input_id: goat2_contracts::InputId::from(id),
            text: text.to_string(),
            attachments: Vec::new(),
        }]
    };
    let TurnStartResult::Accepted { .. } = handle
        .session
        .start_turn(
            prompt("input-1", "one"),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
        )
        .await
    else {
        panic!("turn 1 not accepted");
    };
    let mut events = until_finished(&mut handle).await;
    let TurnStartResult::Accepted { turn_id: turn_2 } = handle
        .session
        .start_turn(
            prompt("input-2", "two"),
            &settings(MODEL, RuntimeMode::ApprovalRequired),
        )
        .await
    else {
        panic!("turn 2 not accepted");
    };
    events.extend(until_finished(&mut handle).await);
    events.extend(
        until(&mut handle, |e| {
            matches!(e, EngineEvent::PromptSuggestion { .. })
        })
        .await,
    );
    handle.session.shutdown().await;
    let suggestions: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::PromptSuggestion { turn_id, text } => {
                Some((turn_id.clone(), text.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(suggestions, vec![(turn_2, "Commit the fix".to_owned())]);
}
