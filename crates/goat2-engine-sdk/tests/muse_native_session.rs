//! Native Muse wire fixtures; expected behavior comes from engine-helper/test/muse.test.ts.
mod muse_native_support;
use goat2_contracts::{EngineDriver, EngineRef, RuntimeMode};
use goat2_engine_api::{EngineFactory, Instructions, TurnStartResult};
use goat2_engine_sdk::MuseFactory;
use muse_native_support::*;
use serde_json::json;

#[tokio::test]
async fn start_and_resume_wire_parameters() {
    for (mode, profile, approval) in [
        (RuntimeMode::FullAccess, ":unrestricted", "allowAll"),
        (RuntimeMode::ApprovalRequired, ":ask-me", "promptUnmatched"),
    ] {
        let fixture = Fixture::new(json!({}));
        let factory = MuseFactory::new();
        let handle = factory.start(fixture.spec(mode.clone())).await.unwrap();
        let id = handle.engine_ref.id.clone();
        assert_eq!(uuid::Uuid::parse_str(&id).unwrap().get_version_num(), 7);
        let frames = fixture.frames("session/start");
        let mut params = frames[0]["params"].clone();
        params.as_object_mut().unwrap().remove("commandId");
        assert_eq!(
            params,
            json!({"sessionId":id,"workspaceRoot":fixture.root.to_string_lossy(),"modelId":"muse-example","providerId":"meta","approvalMode":approval,"permissionProfile":profile,"config":{"mcpServers":{"goat":{"transport":"streamableHttp","mode":"optional","url":"http://127.0.0.1:9/mcp","headers":{"Authorization":"Bearer dummy"}}}}})
        );
        handle.session.shutdown().await;
        let mut spec = fixture.spec(mode);
        spec.resume = Some(EngineRef {
            driver: EngineDriver::Muse,
            id: id.clone(),
        });
        let resumed = factory.start(spec).await.unwrap();
        assert_eq!(resumed.engine_ref.id, id);
        let frames = fixture.frames("session/resume");
        let mut params = frames[0]["params"].clone();
        params.as_object_mut().unwrap().remove("commandId");
        assert_eq!(
            params,
            json!({"sessionId":id,"excludeItems":true,"permissionProfile":profile,"config":{"mcpServers":{"goat":{"transport":"streamableHttp","mode":"optional","url":"http://127.0.0.1:9/mcp","headers":{"Authorization":"Bearer dummy"}}}}})
        );
        assert_eq!(
            fixture.frames("session/setApprovalMode")[0]["params"]["mode"],
            approval
        );
        resumed.session.shutdown().await;
    }
}

#[tokio::test]
async fn start_rejects_missing_mcp_grant_and_unavailable_projection() {
    for scenario in [
        json!({"withholdSessionMcp":true}),
        json!({"history":{"mode":"none","noneReason":"projectionUnavailable"}}),
    ] {
        let fixture = Fixture::new(scenario);
        let result = MuseFactory::new()
            .start(fixture.spec(RuntimeMode::FullAccess))
            .await;
        let Err(error) = result else {
            panic!("start must fail")
        };
        assert!(
            error
                .to_string()
                .contains("Muse could not start or resume the session")
        );
    }
}

#[tokio::test]
async fn turn_wire_and_interrupt() {
    let fixture = Fixture::new(json!({}));
    let mut spec = fixture.spec(RuntimeMode::FullAccess);
    spec.instructions = Some(Instructions {
        append_system_prompt: Some("system text".into()),
        first_message_preamble: Some("first text".into()),
    });
    let handle = MuseFactory::new().start(spec).await.unwrap();
    let TurnStartResult::Accepted { turn_id } = handle
        .session
        .start_turn(input("hello"), &settings(RuntimeMode::FullAccess))
        .await
    else {
        panic!("turn refused")
    };
    let params = fixture.frames("turn/start")[0]["params"].clone();
    assert_eq!(params["commandId"], turn_id);
    assert_eq!(
        params["input"],
        json!([{"type":"text","text":"system text\n\nfirst text"},{"type":"text","text":"hello"}])
    );
    assert_eq!(params["displayText"], "hello");
    assert_eq!(
        params["workspaceRoots"],
        json!([fixture.root.to_string_lossy()])
    );
    assert_eq!(params["ifBusy"], "queue");
    handle.session.interrupt(&turn_id).await.unwrap();
    assert_eq!(
        fixture.frames("turn/interrupt")[0]["params"]["turnId"],
        turn_id
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn streamed_items_and_turn_completion_cross_the_public_api() {
    use goat2_contracts::{ContentStreamKind, TurnItemBody};
    use goat2_engine_api::{EngineEvent, TurnOutcome};
    use std::time::Duration;
    let base = json!({"sessionId":"$sessionId","turnId":"$turnId"});
    let frame = |method: &str, extra: serde_json::Value| {
        let mut params = base.clone();
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"method":method,"params":params})
    };
    let message = |status: &str, revision: u32| json!({"itemId":"message","turnId":"$turnId","kind":"agentMessage","revision":revision,"status":status,"text":"hello"});
    let reasoning = |status: &str, revision: u32| json!({"itemId":"reason","turnId":"$turnId","kind":"reasoning","revision":revision,"status":status,"summary":["think"]});
    let command = |status: &str, revision: u32| json!({"itemId":"cmd","turnId":"$turnId","kind":"toolCall","tool":"shell","args":"{\"command\":\"ls\"}","revision":revision,"status":status,"visibleOutput":"file"});
    let fixture = Fixture::new(json!({"after":{"turn/start":[[
        frame("item/started",json!({"item":message("inProgress",1)})),
        frame("item/delta",json!({"itemId":"message","delta":"hello"})),
        frame("item/completed",json!({"item":message("completed",2)})),
        frame("item/started",json!({"item":reasoning("inProgress",1)})),
        frame("item/delta",json!({"itemId":"reason","field":"summary.0","delta":"think"})),
        frame("item/completed",json!({"item":reasoning("completed",2)})),
        frame("item/started",json!({"item":command("inProgress",1)})),
        frame("item/delta",json!({"itemId":"cmd","field":"output","delta":"file"})),
        frame("item/completed",json!({"item":command("completed",2)})),
        frame("item/completed",json!({"item":{"itemId":"tool","turnId":"$turnId","kind":"toolCall","tool":"goat_call","args":"{\"path\":\"thread.read\"}","revision":1,"status":"completed","result":{"summary":"Read thread"}}})),
        frame("turn/completed",json!({"terminal":"completed"}))
    ]]}}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(input("hello"), &settings(RuntimeMode::FullAccess))
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let mut events = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap();
        let done = matches!(
            event,
            EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
        );
        events.push(event);
        if done {
            break;
        }
    }
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::TextDelta { text, .. } if text == "hello")),
        "{events:?}"
    );
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ContentDelta { stream_kind: ContentStreamKind::ReasoningText, text, .. } if text == "think")), "{events:?}");
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ContentDelta { stream_kind: ContentStreamKind::CommandOutput, text, .. } if text == "file")), "{events:?}");
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text == "hello"))), "{events:?}");
    assert!(events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::DynamicTool { tool_name, .. } if tool_name.as_deref() == Some("goat_call")))), "{events:?}");
    assert!(
        matches!(
            events.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            })
        ),
        "{events:?}"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn approval_round_trip_decides_requested_choice_and_closes_handle() {
    use goat2_contracts::RequestOutcome;
    use goat2_engine_api::{EngineEvent, RequestAnswer};
    use std::time::Duration;
    for (outcome, choice) in [
        (RequestOutcome::Accept, "yes"),
        (RequestOutcome::Decline, "no"),
    ] {
        let fixture = Fixture::new(json!({"after":{
            "turn/start":[[{"method":"approval/requested","params":{"sessionId":"$sessionId","turnId":"$turnId","approvalId":"a1","currentRequirementId":{"approvalId":"a1","sourceIndex":0},"subject":{"kind":"shell","command":"list files"},"availableChoices":[{"choiceId":"yes","label":"Allow","decision":"approved","scope":"once"},{"choiceId":"no","label":"Deny","decision":"denied","scope":"once"}]}}]],
            "approval/decide":[[{"method":"approval/resolved","params":{"sessionId":"$sessionId","turnId":"$turnId","approvalId":"a1"}}]]
        }}));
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
        assert!(key.starts_with("approval:") && !key.contains("a1"));
        handle
            .session
            .answer_request(
                &key,
                RequestAnswer {
                    outcome,
                    text: None,
                    answers: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            fixture.frames("approval/decide")[0]["params"]["choiceId"],
            choice
        );
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(event, EngineEvent::RequestClosed { key: closed } if closed == key) {
                break;
            }
        }
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn refusing_send_gate_never_launches_or_writes_a_turn() {
    use goat2_engine_api::{SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SendPermit, SendRefused};
    use std::sync::Arc;
    struct Refuse;
    #[async_trait::async_trait]
    impl SendGate for Refuse {
        async fn acquire(&self) -> Result<SendPermit, SendRefused> {
            Err(SendRefused)
        }
    }
    let fixture = Fixture::new(json!({}));
    let factory = MuseFactory::new();
    let failure = factory
        .start_gated(
            fixture.spec(RuntimeMode::FullAccess),
            Some(Arc::new(Refuse)),
        )
        .await;
    let Err(error) = failure else {
        panic!("gate must refuse start")
    };
    assert!(error.to_string().contains(SEND_REFUSED_MEMORY_WITHDRAWN));
    assert!(!fixture.root.join("frames.jsonl").exists());
    let handle = factory
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let result = handle
        .session
        .start_turn_gated(
            input("hello"),
            &settings(RuntimeMode::FullAccess),
            Some(Arc::new(Refuse)),
        )
        .await;
    assert!(
        matches!(result, TurnStartResult::Declined { reason } if reason.contains(SEND_REFUSED_MEMORY_WITHDRAWN))
    );
    assert!(fixture.frames("turn/start").is_empty());
    handle.session.shutdown().await;
}

#[tokio::test]
async fn external_mcp_servers_are_forwarded_with_the_goat_endpoint() {
    use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
    let fixture = Fixture::new(json!({}));
    let mut spec = fixture.spec(RuntimeMode::FullAccess);
    spec.external_mcp_servers = vec![
        ResolvedExternalMcpServer {
            name: "files".into(),
            provider_name: "files".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "server".into(),
                args: vec!["--test".into()],
                env: [("KEY".into(), "value".into())].into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "remote".into(),
            provider_name: "remote".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://example.invalid/mcp".into(),
                headers: [("X-Test".into(), "value".into())].into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "goat".into(),
            provider_name: "goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://wrong.invalid".into(),
                headers: Default::default(),
            },
        },
    ];
    let handle = MuseFactory::new().start(spec).await.unwrap();
    assert_eq!(
        fixture.frames("session/start")[0]["params"]["config"]["mcpServers"],
        json!({
            "files":{"transport":"stdio","mode":"optional","command":"server","args":["--test"],"env":{"KEY":"value"}},
            "remote":{"transport":"streamableHttp","mode":"optional","url":"https://example.invalid/mcp","headers":{"X-Test":"value"}},
            "goat":{"transport":"streamableHttp","mode":"optional","url":"http://127.0.0.1:9/mcp","headers":{"Authorization":"Bearer dummy"}}
        })
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn wake_is_offered_and_replayed_under_the_continuation_turn() {
    use goat2_contracts::TurnItemBody;
    use goat2_engine_api::EngineEvent;
    use std::time::Duration;
    let fixture = Fixture::new(json!({"after":{"turn/start":[[
        {"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"completed"}},
        {"method":"turn/started","params":{"sessionId":"$sessionId","turnId":"wake"}},
        {"method":"item/completed","params":{"sessionId":"$sessionId","turnId":"wake","item":{"itemId":"wake-message","turnId":"wake","kind":"agentMessage","revision":1,"status":"completed","text":"wake reply"}}},
        {"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"wake","terminal":"completed"}}
    ]]}}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::ApprovalRequired))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(
                input("background"),
                &settings(RuntimeMode::ApprovalRequired)
            )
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
    assert!(key.starts_with("continuation:") && !key.contains("wake"));
    let TurnStartResult::Accepted { turn_id } = handle
        .session
        .start_continuation(&key, vec![], &settings(RuntimeMode::ApprovalRequired))
        .await
    else {
        panic!("continuation declined")
    };
    let mut replayed = false;
    loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::ItemCompleted {
                turn_id: on, item, ..
            } if on == turn_id => {
                replayed |= matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text == "wake reply")
            }
            EngineEvent::TurnFinished { turn_id: on, .. } if on == turn_id => break,
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    assert!(replayed);
    handle.session.shutdown().await;
}
