//! Turn-level authentication failures replayed against the Claude driver.

mod support;

use goat2_contracts::RuntimeMode;
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, EngineInputKind, TurnOutcome, TurnStartResult,
};
use support::{Run, settings, until_finished};

#[tokio::test]
async fn configured_api_key_refusal_does_not_request_subscription_login() {
    let run = Run::new("wire/auth_failure_2_1_332.ndjson");
    let mode = RuntimeMode::ApprovalRequired;
    let mut spec = run.spec("haiku", mode.clone(), None);
    spec.instance
        .as_mut()
        .unwrap()
        .launch
        .as_mut()
        .unwrap()
        .env
        .insert("ANTHROPIC_API_KEY".into(), "fixture-invalid".into());
    let mut handle = run.factory().start(spec).await.unwrap();
    let input = EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: "input-1".into(),
        text: "Say hi in three words.".into(),
        attachments: Vec::new(),
    };
    let start = handle
        .session
        .start_turn(vec![input], &settings("haiku", mode))
        .await;
    assert!(
        matches!(start, TurnStartResult::Accepted { .. }),
        "{start:?}"
    );
    let events = until_finished(&mut handle).await;
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, EngineEvent::AuthRequired { .. }))
    );
    let Some(EngineEvent::TurnFinished {
        outcome: TurnOutcome::Failed { reason },
        ..
    }) = events.last()
    else {
        panic!("the turn should fail");
    };
    assert!(reason.contains("Update the API key"), "{reason}");
    assert!(
        reason.contains("restart the GOAT host before retrying"),
        "{reason}"
    );
    assert!(!reason.contains("fixture-invalid"));
    handle.session.shutdown().await;
    run.assert_replayed(1);
}
