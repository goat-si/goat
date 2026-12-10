//! Native approval lifecycles, ported from engine-helper/test/muse.test.ts.
#[allow(dead_code)]
mod muse_native_support;
use goat2_contracts::{RequestOutcome, RuntimeMode};
use goat2_engine_api::{EngineEvent, EngineFactory, RequestAnswer, TurnStartResult};
use goat2_engine_sdk::MuseFactory;
use muse_native_support::*;
use serde_json::json;
use std::time::Duration;

fn child_approval(method: &str, revision: u32, command: &str) -> serde_json::Value {
    json!({"method":method,"params":{"sessionId":"$sessionId","turnId":"child","subagentOrigin":{"subagentId":"child"},"approvalId":"c-up","currentRequirementId":{"approvalId":"c-up","sourceIndex":revision},"subject":{"kind":"shell","command":command},"availableChoices":[{"choiceId":"yes","decision":"approved","scope":"once"},{"choiceId":"no","decision":"denied","scope":"once"}]}})
}

#[tokio::test]
async fn approval_revision_replaces_handle_and_old_answer_decides_nothing() {
    let fixture = Fixture::new(json!({"after":{
        "turn/start":[[child_approval("approval/requested",0,"ls"),child_approval("approval/updated",1,"rm -rf build")]],
        "approval/decide":[[{"method":"approval/resolved","params":{"sessionId":"$sessionId","turnId":"child","approvalId":"c-up"}}]]
    }}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::ApprovalRequired))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(
                input("child-update"),
                &settings(RuntimeMode::ApprovalRequired)
            )
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let mut sequence = Vec::new();
    while sequence.len() < 3 {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::SessionRequestOpened { key, summary, .. } => {
                sequence.push(("open", key, summary))
            }
            EngineEvent::RequestClosed { key } => sequence.push(("close", key, String::new())),
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    let old = sequence[0].1.clone();
    let current = sequence[2].1.clone();
    assert_ne!(old, current);
    assert_eq!(
        sequence,
        vec![
            ("open", old.clone(), "ls".into()),
            ("close", old.clone(), String::new()),
            ("open", current.clone(), "rm -rf build".into())
        ]
    );
    let decline = || RequestAnswer {
        outcome: RequestOutcome::Decline,
        text: None,
        answers: None,
    };
    handle
        .session
        .answer_request(&old, decline())
        .await
        .unwrap();
    assert!(fixture.frames("approval/decide").is_empty());
    handle
        .session
        .answer_request(&current, decline())
        .await
        .unwrap();
    assert_eq!(
        fixture.frames("approval/decide")[0]["params"]["choiceId"],
        "no"
    );
    loop {
        if matches!(tokio::time::timeout(Duration::from_secs(10),handle.events.recv()).await.unwrap().unwrap(), EngineEvent::RequestClosed { key } if key == current)
        {
            break;
        }
    }
    handle.session.shutdown().await;
}

#[tokio::test]
async fn workflow_child_is_auto_approved_only_in_full_access() {
    for mode in [RuntimeMode::FullAccess, RuntimeMode::ApprovalRequired] {
        let fixture = Fixture::new(
            json!({"after":{"turn/start":[[child_approval("approval/requested",0,"ls")]]}}),
        );
        let mut handle = MuseFactory::new()
            .start(fixture.spec(mode.clone()))
            .await
            .unwrap();
        assert!(matches!(
            handle
                .session
                .start_turn(input("child"), &settings(mode.clone()))
                .await,
            TurnStartResult::Accepted { .. }
        ));
        if mode == RuntimeMode::FullAccess {
            // The fake sends a resolution only after the decision, giving a deterministic readiness signal.
            // A session shutdown waits for child tasks and leaves the decision in the frame log.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                if !fixture.frames("approval/decide").is_empty() {
                    break;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "missing auto approval"
                );
                tokio::task::yield_now().await;
            }
            assert_eq!(
                fixture.frames("approval/decide")[0]["params"]["choiceId"],
                "yes"
            );
            assert!(!matches!(
                handle.events.try_recv(),
                Ok(EngineEvent::SessionRequestOpened { .. })
            ));
        } else {
            loop {
                match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
                    .await
                    .unwrap()
                    .unwrap()
                {
                    EngineEvent::SessionRequestOpened { summary, .. } => {
                        assert_eq!(summary, "ls");
                        break;
                    }
                    EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
                    _ => {}
                }
            }
            assert!(fixture.frames("approval/decide").is_empty());
        }
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn session_accept_uses_once_for_screen_approvals() {
    for (tool, expected) in [("shell", "session"), ("mcp__goat__goat_screen_run", "once")] {
        let fixture = Fixture::new(json!({"after":{"turn/start":[[
            {"method":"approval/requested","params":{"sessionId":"$sessionId","turnId":"$turnId","approvalId":"a1","toolName":tool,"toolCallId":"call1","subject":{"kind":"shell","command":"ls"},"availableChoices":[{"choiceId":"once","decision":"approved","scope":"once"},{"choiceId":"session","decision":"approvedForSession","scope":"session"}]}}
        ]]}}));
        let mut handle = MuseFactory::new()
            .start(fixture.spec(RuntimeMode::ApprovalRequired))
            .await
            .unwrap();
        assert!(matches!(
            handle
                .session
                .start_turn(input("approval"), &settings(RuntimeMode::ApprovalRequired))
                .await,
            TurnStartResult::Accepted { .. }
        ));
        let key = loop {
            match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
                .await
                .unwrap()
                .unwrap()
            {
                EngineEvent::RequestOpened { key, .. } => break key,
                EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
                _ => {}
            }
        };
        handle
            .session
            .answer_request(
                &key,
                RequestAnswer {
                    outcome: RequestOutcome::AcceptForSession,
                    text: None,
                    answers: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            fixture.frames("approval/decide")[0]["params"]["choiceId"],
            expected
        );
        handle.session.shutdown().await;
    }
}
