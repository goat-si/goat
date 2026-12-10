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
        // A GOAT handle (a UUID), never Muse's own approval id "a1".
        assert!(
            key.strip_prefix("approval:")
                .is_some_and(|handle| uuid::Uuid::parse_str(handle).is_ok()),
            "{key}"
        );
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
    assert!(
        key.strip_prefix("continuation:")
            .is_some_and(|handle| uuid::Uuid::parse_str(handle).is_ok()),
        "{key}"
    );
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

#[tokio::test]
async fn question_handles_validate_and_map_to_muse_labels() {
    use goat2_contracts::{RequestOutcome, TurnItemBody};
    use goat2_engine_api::{EngineEvent, RequestAnswer};
    use std::time::Duration;
    let fixture = Fixture::new(json!({"after":{
        "turn/start":[[{"method":"userInput/requested","params":{"sessionId":"$sessionId","turnId":"$turnId","userInputId":"q1","questions":[{"id":"q","header":"Choice","question":"Choose","options":[{"label":"blue"}],"selection":{"mode":"single"}}]}}]],
        "userInput/answer":[[{"method":"userInput/settled","params":{"sessionId":"$sessionId","turnId":"$turnId","userInputId":"q1"}}]]
    }}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(input("question"), &settings(RuntimeMode::FullAccess))
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let (key, question, option) = loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::RequestOpened {
                key,
                item: Some(item),
                ..
            } => {
                let TurnItemBody::UserInputRequest { questions, .. } = item.body else {
                    panic!("question item")
                };
                break (
                    key,
                    questions[0].id.clone(),
                    questions[0].options[0].value.clone().unwrap(),
                );
            }
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    };
    let invalid = handle
        .session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: None,
                answers: Some([(question.clone(), json!(""))].into_iter().collect()),
            },
        )
        .await;
    assert!(invalid.is_err());
    assert!(fixture.frames("userInput/answer").is_empty());
    handle
        .session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: None,
                answers: Some([(question, json!(option))].into_iter().collect()),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        fixture.frames("userInput/answer")[0]["params"]["answers"],
        json!([{"questionId":"q","selectedLabel":"blue"}])
    );
    loop {
        if matches!(tokio::time::timeout(Duration::from_secs(10), handle.events.recv()).await.unwrap().unwrap(), EngineEvent::RequestClosed { key: closed } if closed == key)
        {
            break;
        }
    }
    handle.session.shutdown().await;
}

#[tokio::test]
async fn steer_and_interrupt_settle_the_running_turn() {
    use goat2_engine_api::{EngineEvent, SteerResult, SteerStatus, TurnOutcome};
    use std::time::Duration;
    let fixture = Fixture::new(json!({}));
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
    assert!(matches!(
        handle.session.steer(&turn_id, input("more")).await,
        SteerResult::Accepted
    ));
    assert_eq!(
        fixture.frames("turn/steer")[0]["params"]["expectedTurnId"],
        turn_id
    );
    handle.session.interrupt(&turn_id).await.unwrap();
    let mut steered = false;
    loop {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::SteerUpdated {
                status: SteerStatus::Completed,
                ..
            } => steered = true,
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Interrupted,
                ..
            } => break,
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    assert!(steered);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn delivery_gap_and_session_close_fail_an_active_turn_and_exit() {
    use goat2_engine_api::{EngineEvent, TurnOutcome};
    use std::time::Duration;
    for method in ["view/gap", "session/closed"] {
        let fixture = Fixture::new(
            json!({"after":{"turn/steer":[[{"method":method,"params":{"sessionId":"$sessionId"}}]]}}),
        );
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
        assert!(failed, "{method} must fail the admitted turn");
        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn withdrawn_memory_changes_only_the_unsent_preamble() {
    use goat2_engine_api::EngineEvent;
    use std::time::Duration;
    let done = json!({"method":"turn/completed","params":{"sessionId":"$sessionId","turnId":"$turnId","terminal":"completed"}});
    let fixture = Fixture::new(json!({"after":{"turn/start":[[done.clone()],[done]]}}));
    let mut spec = fixture.spec(RuntimeMode::FullAccess);
    spec.instructions = Some(Instructions {
        append_system_prompt: Some("old".into()),
        first_message_preamble: None,
    });
    let mut handle = MuseFactory::new().start(spec).await.unwrap();
    handle
        .session
        .withdraw_memory(Some(Instructions {
            append_system_prompt: Some("replacement".into()),
            first_message_preamble: None,
        }))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(input("first"), &settings(RuntimeMode::FullAccess))
            .await,
        TurnStartResult::Accepted { .. }
    ));
    loop {
        if matches!(
            tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
                .await
                .unwrap()
                .unwrap(),
            EngineEvent::TurnFinished { .. }
        ) {
            break;
        }
    }
    handle
        .session
        .withdraw_memory(Some(Instructions {
            append_system_prompt: Some("too late".into()),
            first_message_preamble: None,
        }))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(input("second"), &settings(RuntimeMode::FullAccess))
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let frames = fixture.frames("turn/start");
    assert_eq!(
        frames[0]["params"]["input"],
        json!([{"type":"text","text":"replacement"},{"type":"text","text":"first"}])
    );
    assert_eq!(
        frames[1]["params"]["input"],
        json!([{"type":"text","text":"second"}])
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn account_and_token_usage_follow_helper_projection() {
    use goat2_engine_api::EngineEvent;
    use std::time::Duration;
    let fixture = Fixture::new(json!({"after":{"turn/start":[[
        {"method":"usage/changed","params":{"observedAtMs":1796032800000_i64,"tier":"pro","window":{"usedPercent":118.5,"windowDurationMins":299.6,"resetsAtMs":1796050800000_i64},"weekly":{"usedPercent":24.5,"resetsAtMs":1796601600000_i64}}},
        {"method":"session/contextUsage","params":{"sessionId":"$sessionId","usedTokens":1200,"windowTokens":200000}},
        {"method":"session/tokenUsage","params":{"sessionId":"$sessionId","turnId":"$turnId","promptTokens":900,"usage":{"inputTokens":900,"outputTokens":300,"cacheReadTokens":100,"reasoningTokens":50}}}
    ]]}}));
    let mut handle = MuseFactory::new()
        .start(fixture.spec(RuntimeMode::FullAccess))
        .await
        .unwrap();
    assert!(matches!(
        handle
            .session
            .start_turn(input("hold"), &settings(RuntimeMode::FullAccess))
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let mut provider = false;
    let mut token = false;
    while !(provider && token) {
        match tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            EngineEvent::ProviderUsage { usage } => {
                let value = serde_json::to_value(usage).unwrap();
                assert_eq!(value["providerInstanceId"], "muse");
                assert_eq!(value["windows"][0]["usedPercent"], 100.0);
                assert_eq!(value["windows"][0]["windowDurationMins"], 300);
                provider = true;
            }
            EngineEvent::TokenUsage { usage, .. } if usage.input_tokens == Some(900) => {
                assert_eq!(usage.used_tokens, 1200);
                assert_eq!(usage.max_tokens, Some(200000));
                assert_eq!(usage.output_tokens, Some(300));
                assert_eq!(usage.cached_input_tokens, Some(100));
                assert_eq!(usage.reasoning_output_tokens, Some(50));
                token = true;
            }
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
    }
    handle.session.shutdown().await;
}
