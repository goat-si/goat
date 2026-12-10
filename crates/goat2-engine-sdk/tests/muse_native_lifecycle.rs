//! Shutdown and failure semantics through the native Muse wire.
#[allow(dead_code)]
mod muse_native_support;
use goat2_contracts::RuntimeMode;
use goat2_engine_api::{EngineEvent, EngineFactory, TurnOutcome, TurnStartResult};
use goat2_engine_sdk::MuseFactory;
use muse_native_support::*;
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn shutdown_closes_pending_request_interrupts_turn_and_exits() {
    let fixture = Fixture::new(json!({"after":{"turn/start":[[
        {"method":"approval/requested","params":{"sessionId":"$sessionId","turnId":"$turnId","approvalId":"a1","subject":{"kind":"shell","command":"ls"},"availableChoices":[{"choiceId":"yes","decision":"approved","scope":"once"}]}}
    ]]}}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::ApprovalRequired))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(input("hold"), &settings(RuntimeMode::ApprovalRequired))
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
    #[cfg(unix)]
    let pgid = handle.session.process_group_id().unwrap();
    handle.session.shutdown().await;
    let mut closed = false;
    let mut interrupted = false;
    loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::RequestClosed { key: closed_key } if closed_key == key => closed = true,
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Interrupted,
                ..
            } => interrupted = true,
            EngineEvent::Exited { .. } => break,
            _ => {}
        }
    }
    assert!(closed && interrupted);
    #[cfg(unix)]
    {
        // The isolated fake's process group must no longer exist after shutdown reaps it.
        assert_eq!(unsafe { libc::kill(-pgid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}

#[tokio::test]
async fn projected_items_and_subagent_updates_reach_the_host() {
    use goat2_contracts::TurnItemBody;
    let item = |id: &str, kind: &str, extra: serde_json::Value| {
        let mut value =
            json!({"itemId":id,"turnId":"$turnId","kind":kind,"status":"completed","revision":1});
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"method":"item/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","item":value}})
    };
    let fixture = Fixture::new(json!({"after":{"turn/start":[[
        item("command","toolCall",json!({"tool":"shell","args":"{\"command\":\"ls\"}"})),
        item("file","toolCall",json!({"tool":"edit","args":"{\"path\":\"a.txt\"}"})),
        item("reason","reasoning",json!({"text":"thinking"})),
        item("web","toolCall",json!({"tool":"web_search","args":"{\"query\":\"topic\"}"})),
        item("child","subagent",json!({"subagentId":"child","objective":"research"})),
        {"method":"session/todoListChanged","params":{"sessionId":"$sessionId","turnId":"$turnId","items":[{"text":"write tests","status":"pending"}]}},
        {"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"completed"}}
    ]]}}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(input("items"), &settings(RuntimeMode::FullAccess))
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let mut command = false;
    let mut file = false;
    let mut reasoning = false;
    let mut web = false;
    let mut child = false;
    let mut update = false;
    let mut todo = false;
    loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::ItemCompleted { item, .. } => match item.body {
                TurnItemBody::CommandExecution { .. } => command = true,
                TurnItemBody::FileChange { .. } => file = true,
                TurnItemBody::Reasoning { .. } => reasoning = true,
                TurnItemBody::WebSearch { .. } => web = true,
                TurnItemBody::Subagent { .. } => child = true,
                TurnItemBody::TodoList { .. } => todo = true,
                _ => {}
            },
            EngineEvent::SubagentUpdate { .. } => update = true,
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            } => break,
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    assert!(
        (command, file, reasoning, web, child, update, todo)
            == (true, true, true, true, true, true, true)
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn quota_and_auth_failures_produce_host_events_without_provider_error_text() {
    for (error, quota) in [
        (
            json!({"kind":"modelError","message":"quota exceeded","quota":{"resetAt":"later"}}),
            true,
        ),
        (json!({"message":"auth required"}), false),
    ] {
        let fixture = Fixture::new(json!({"after":{"turn/start":[[
            {"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"failed","error":error}}
        ]]}}));
        let mut handle = MuseFactory::new()
            .start(fixture.spec(RuntimeMode::FullAccess))
            .await
            .unwrap();
        assert!(matches!(
            handle
                .session
                .start_turn(input("failure"), &settings(RuntimeMode::FullAccess))
                .await,
            TurnStartResult::Accepted { .. }
        ));
        let mut limited = false;
        let mut auth = false;
        let mut item = false;
        loop {
            match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
                .await
                .unwrap()
                .unwrap()
            {
                EngineEvent::UsageLimited { .. } => limited = true,
                EngineEvent::AuthRequired { .. } => auth = true,
                EngineEvent::ItemCompleted { .. } => item = true,
                EngineEvent::TurnFinished {
                    outcome: TurnOutcome::Failed { .. },
                    ..
                } => break,
                EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
                _ => {}
            }
        }
        if quota {
            assert!(limited && item);
        } else {
            assert!(auth);
        }
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn malformed_wire_and_host_exit_fail_active_turn() {
    for frame in [json!({"garbage":"not-json"}), json!({"exit":true})] {
        let fixture = Fixture::new(json!({"after":{"turn/steer":[[frame]]}}));
        let mut handle = MuseFactory::new()
            .start(fixture.spec(RuntimeMode::FullAccess))
            .await
            .unwrap();
        let TurnStartResult::Accepted { turn_id } = handle
            .session
            .start_turn(input("hold"), &settings(RuntimeMode::FullAccess))
            .await
        else {
            panic!("turn declined")
        };
        let _ = handle.session.steer(&turn_id, input("trigger")).await;
        let mut failed = false;
        loop {
            match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
                .await
                .unwrap()
                .unwrap()
            {
                EngineEvent::TurnFinished {
                    outcome: TurnOutcome::Failed { .. },
                    ..
                } => failed = true,
                EngineEvent::Exited { .. } => break,
                _ => {}
            }
        }
        assert!(failed);
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn fresh_turn_withdraws_a_held_wake_and_passes_reasoning_effort() {
    use goat2_contracts::{ProviderOptionSelection, ProviderOptionSelectionValue};
    let fixture = Fixture::new(json!({"after":{"turn/start":[[
        {"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"completed"}},
        {"method":"turn/started","params":{"sessionId":"$sessionId","turnId":"wake"}}
    ],[]]}}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(input("first"), &settings(RuntimeMode::FullAccess))
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let key = loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::ContinuationRequested { key, .. } => break key,
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    };
    let mut next = settings(RuntimeMode::FullAccess);
    next.model_selection.options = Some(vec![ProviderOptionSelection {
        id: "reasoningEffort".into(),
        value: ProviderOptionSelectionValue::Text("high".into()),
    }]);
    assert!(matches!(
        handle.session.start_turn(input("second"), &next).await,
        TurnStartResult::Accepted { .. }
    ));
    assert_eq!(
        fixture.frames("turn/start")[1]["params"]["reasoningEffort"],
        "high"
    );
    loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::ContinuationWithdrawn { key: withdrawn } if withdrawn == key => break,
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    handle.session.shutdown().await;
}
