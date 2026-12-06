//! The helper driver against the scripted fake engine (apps/engine-helper/src/engines/fake.ts).
//! Needs `node` (>= 22.18) on PATH; no SDK, login or network.

use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, InputId, ModelSelection, ProviderInstanceId, RequestKind,
    RequestOutcome, RuntimeMode, ThreadId, TurnItemBody,
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, McpEndpoint, RequestAnswer,
    SessionSpec, SteerResult, SteerStatus, TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_sdk::{HelperFactory, HelperLaunch};

fn entry() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/engine-helper/src/main.ts")
}

fn launch() -> HelperLaunch {
    HelperLaunch::new("node", entry())
}

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::from("cursor"),
        model: "fake-model".into(),
        options: None,
    }
}

fn spec(thread: &str) -> SessionSpec {
    SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: ThreadId::from(thread),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("cursor"),
            model_selection: model(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "test-token".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    }
}

/// The default "cursor" instance with these launch settings (no private home).
fn target(launch: goat2_engine_api::LaunchSpec) -> Option<goat2_engine_api::ProviderTarget> {
    Some(goat2_engine_api::ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor"),
        launch: Some(launch),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    })
}

fn settings() -> TurnSettings {
    TurnSettings {
        interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
        run_id: None,
        model_selection: model(),
        runtime_mode: RuntimeMode::FullAccess,
    }
}

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::from(format!("in-{text}")),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

async fn start(thread: &str) -> EngineHandle {
    HelperFactory::fake(EngineDriver::Cursor, launch())
        .start(spec(thread))
        .await
        .expect("fake engine starts")
}

async fn next(handle: &mut EngineHandle) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
        .await
        .expect("event within 10s")
        .expect("event stream open")
}

/// Events up to and including the turn's end (or the process's).
async fn until_finished(handle: &mut EngineHandle) -> Vec<EngineEvent> {
    let mut seen = Vec::new();
    loop {
        let event = next(handle).await;
        let last = matches!(
            event,
            EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
        );
        seen.push(event);
        if last {
            return seen;
        }
    }
}

fn accepted(result: TurnStartResult) -> String {
    match result {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("turn not accepted: {other:?}"),
    }
}

fn final_text(events: &[EngineEvent]) -> String {
    events
        .iter()
        .find_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        })
        .expect("an assistant message")
}

#[tokio::test]
async fn echo_turn_streams_completes_and_fills_item_fields() {
    let mut handle = start("thread-echo").await;
    assert_eq!(handle.engine_ref.id, "fake-thread-echo");
    assert_eq!(handle.engine_ref.driver, EngineDriver::Cursor);
    let turn = accepted(handle.session.start_turn(input("hello"), &settings()).await);
    let events = until_finished(&mut handle).await;
    let deltas: String = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(deltas, "echo: hello");
    let item = events
        .iter()
        .find_map(|event| match event {
            EngineEvent::ItemCompleted { item, locator, .. } => {
                Some((item.clone(), locator.clone()))
            }
            _ => None,
        })
        .expect("item");
    assert_eq!(item.0.thread_id, ThreadId::from("thread-echo"));
    assert_eq!(
        item.0.provider_thread_id.as_deref(),
        Some("fake-thread-echo")
    );
    assert_eq!(item.0.ordinal, 0);
    assert_eq!(item.1.expect("locator").turn_id, turn);
    assert_eq!(final_text(&events), "echo: hello");
    // token_usage reaches the host as EngineEvent::TokenUsage for the turn.
    let usage = events
        .iter()
        .find_map(|event| match event {
            EngineEvent::TokenUsage { turn_id, usage } => Some((turn_id.clone(), usage.clone())),
            _ => None,
        })
        .expect("token usage");
    assert_eq!(usage.0.as_deref(), Some(turn.as_str()));
    assert_eq!(usage.1.used_tokens, "echo: hello".len() as u64);
    assert_eq!(usage.1.input_tokens, Some("hello".len() as u64));
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    assert!(handle.session.process_group_id().is_some());
    assert!(handle.session.group_rss_bytes().unwrap_or(0) > 0);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn question_round_trip() {
    let mut handle = start("thread-ask").await;
    accepted(handle.session.start_turn(input("ask"), &settings()).await);
    let key = match next(&mut handle).await {
        EngineEvent::RequestOpened {
            key, kind, item, ..
        } => {
            assert_eq!(kind, RequestKind::Question);
            assert!(matches!(
                item.as_deref().map(|item| &item.body),
                Some(TurnItemBody::UserInputRequest { .. })
            ));
            key
        }
        other => panic!("expected a request, got {other:?}"),
    };
    handle
        .session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("blue".into()),
                answers: None,
            },
        )
        .await
        .expect("answer delivered");
    let events = until_finished(&mut handle).await;
    assert_eq!(final_text(&events), "answer: blue");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn steer_then_interrupt() {
    let mut handle = start("thread-hang").await;
    let turn = accepted(handle.session.start_turn(input("hang"), &settings()).await);
    assert!(matches!(
        handle
            .session
            .start_turn(input("second"), &settings())
            .await,
        TurnStartResult::Declined { .. }
    ));
    assert_eq!(
        handle.session.steer(&turn, input("more")).await,
        SteerResult::Accepted
    );
    assert!(matches!(
        handle.session.steer("turn-nope", input("x")).await,
        SteerResult::Declined { .. }
    ));
    handle.session.interrupt(&turn).await.expect("interrupt");
    let events = until_finished(&mut handle).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    handle.session.shutdown().await;
}

/// `set_config` reaches an engine that can switch in session and applies to the next turn; an
/// engine without the switch answers `EngineError::Unsupported` instead of a transport error.
#[tokio::test]
async fn set_config_applies_or_reports_unsupported() {
    let mut handle = start("thread-config").await;
    let switched = TurnSettings {
        interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
        run_id: None,
        model_selection: ModelSelection {
            model: "other-model".into(),
            ..model()
        },
        runtime_mode: RuntimeMode::ApprovalRequired,
    };
    handle
        .session
        .set_config(&switched)
        .await
        .expect("set_config accepted");
    accepted(handle.session.start_turn(input("hi"), &switched).await);
    let events = until_finished(&mut handle).await;
    let text = final_text(&events);
    assert!(
        text.starts_with("echo: hi [model: other-model, mode: "),
        "{text}"
    );
    handle.session.shutdown().await;

    let mut fixed = spec("thread-config-fixed");
    fixed.instance = target(goat2_engine_api::LaunchSpec {
        binary: None,
        args: Vec::new(),
        env: [("GOAT2_FAKE_NO_SET_CONFIG".to_string(), "1".to_string())].into(),
    });
    let handle = HelperFactory::fake(EngineDriver::Cursor, launch())
        .start(fixed)
        .await
        .expect("fake engine starts");
    match handle.session.set_config(&settings()).await {
        Err(EngineError::Unsupported(message)) => assert!(message.contains("cannot change")),
        other => panic!("expected Unsupported, got {other:?}"),
    }
    handle.session.shutdown().await;
}

/// A steer the engine read into a finished turn is reported Completed; a steer still unread when
/// the turn is interrupted is reported Cancelled. Both carry the steer's input ids.
#[tokio::test]
async fn steer_settlement_is_reported_with_input_ids() {
    let steer_updates = |events: &[EngineEvent]| -> Vec<(Vec<InputId>, SteerStatus)> {
        events
            .iter()
            .filter_map(|event| match event {
                EngineEvent::SteerUpdated {
                    input_ids, status, ..
                } => Some((input_ids.clone(), status.clone())),
                _ => None,
            })
            .collect()
    };

    // "ask" waits for an answer, so the steer lands before the turn can finish.
    let mut handle = start("thread-steer-read").await;
    let turn = accepted(handle.session.start_turn(input("ask"), &settings()).await);
    let key = loop {
        if let EngineEvent::RequestOpened { key, .. } = next(&mut handle).await {
            break key;
        }
    };
    assert_eq!(
        handle.session.steer(&turn, input("also this")).await,
        SteerResult::Accepted
    );
    handle
        .session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("blue".into()),
                answers: None,
            },
        )
        .await
        .expect("answer delivered");
    let events = until_finished(&mut handle).await;
    assert_eq!(
        steer_updates(&events),
        vec![(vec![InputId::from("in-also this")], SteerStatus::Completed)]
    );
    handle.session.shutdown().await;

    // "hang" ends only by interrupt, so the steer is never read.
    let mut handle = start("thread-steer-cancelled").await;
    let turn = accepted(handle.session.start_turn(input("hang"), &settings()).await);
    assert_eq!(
        handle.session.steer(&turn, input("too late")).await,
        SteerResult::Accepted
    );
    handle.session.interrupt(&turn).await.expect("interrupt");
    let events = until_finished(&mut handle).await;
    match steer_updates(&events).as_slice() {
        [(ids, SteerStatus::Cancelled { reason })] => {
            assert_eq!(ids, &vec![InputId::from("in-too late")]);
            assert!(reason.contains("interrupted"), "{reason}");
        }
        other => panic!("expected one cancelled steer update, got {other:?}"),
    }
    handle.session.shutdown().await;
}

/// Engine work outside a GOAT turn: a held continuation reaches the host as ContinuationRequested
/// and start_continuation runs it; an unknown or withdrawn key is Declined (never sent as a
/// prompt); a session request opens without a turn and closes when answered after the turn.
#[tokio::test]
async fn continuations_and_session_requests_cross_the_helper() {
    let mut handle = start("thread-offer").await;
    let turn = accepted(handle.session.start_turn(input("offer"), &settings()).await);
    let events = until_finished(&mut handle).await;
    let key = format!("{turn}:wake");
    assert!(events.iter().any(|event| matches!(event,
        EngineEvent::ContinuationRequested { key: k, text } if *k == key && text == "background finished")));
    let continued = accepted(
        handle
            .session
            .start_continuation(&key, input("background finished"), &settings())
            .await,
    );
    assert_ne!(continued, turn);
    let events = until_finished(&mut handle).await;
    assert_eq!(final_text(&events), "echo: background finished");
    // Taken once: a second start for the same key is declined.
    assert!(matches!(
        handle
            .session
            .start_continuation(&key, input("again"), &settings())
            .await,
        TurnStartResult::Declined { .. }
    ));

    let turn = accepted(
        handle
            .session
            .start_turn(input("offer-withdraw"), &settings())
            .await,
    );
    let events = until_finished(&mut handle).await;
    let key = format!("{turn}:wake");
    assert!(events.iter().any(|event| matches!(event,
        EngineEvent::ContinuationWithdrawn { key: k } if *k == key)));
    assert!(matches!(
        handle
            .session
            .start_continuation(&key, input("x"), &settings())
            .await,
        TurnStartResult::Declined { .. }
    ));

    accepted(
        handle
            .session
            .start_turn(input("session-ask"), &settings())
            .await,
    );
    let events = until_finished(&mut handle).await;
    assert!(events.iter().any(|event| matches!(event,
        EngineEvent::SessionRequestOpened { key, kind: RequestKind::Question, summary, .. }
            if key == "session-ask" && summary == "Background question")));
    handle
        .session
        .answer_request(
            "session-ask",
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("ok".into()),
                answers: None,
            },
        )
        .await
        .expect("answered");
    assert!(
        matches!(next(&mut handle).await, EngineEvent::RequestClosed { key } if key == "session-ask")
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn start_failure_and_missing_engine_map_to_engine_errors() {
    let mut failing = spec("thread-fail");
    failing.instance = target(goat2_engine_api::LaunchSpec {
        binary: None,
        args: Vec::new(),
        env: [("GOAT2_FAKE_START_FAIL".to_string(), "1".to_string())].into(),
    });
    let error = HelperFactory::fake(EngineDriver::Cursor, launch())
        .start(failing)
        .await
        .expect_err("start fails");
    assert_eq!(error, EngineError::StartFailed("fake start failure".into()));

    let missing_node = HelperFactory::fake(
        EngineDriver::Cursor,
        HelperLaunch::new("/nonexistent/node", entry()),
    )
    .start(spec("thread-node"))
    .await
    .expect_err("no node");
    assert!(
        matches!(missing_node, EngineError::Unavailable(_)),
        "{missing_node:?}"
    );

    let bad_entry = HelperFactory::fake(
        EngineDriver::Cursor,
        HelperLaunch::new("node", "/nonexistent/main.ts"),
    )
    .start(spec("thread-entry"))
    .await
    .expect_err("bad entry");
    assert!(
        matches!(bad_entry, EngineError::StartFailed(_)),
        "{bad_entry:?}"
    );
}

/// One helper crashing mid-turn ends only its own thread: the other session keeps working and
/// the crashed one's process group is gone.
#[tokio::test]
async fn one_crash_does_not_take_down_another_session() {
    let mut crashing = start("thread-crash").await;
    let mut healthy = start("thread-healthy").await;
    let crashed_group = crashing.session.process_group_id().expect("pgid");

    let healthy_turn = accepted(healthy.session.start_turn(input("hang"), &settings()).await);
    accepted(
        crashing
            .session
            .start_turn(input("crash"), &settings())
            .await,
    );
    let events = until_finished(&mut crashing).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::Exited { .. })),
        "{events:?}"
    );
    assert!(matches!(
        crashing
            .session
            .start_turn(input("again"), &settings())
            .await,
        TurnStartResult::Unknown { .. }
    ));

    // The healthy session's running turn and its process are untouched.
    assert_eq!(
        healthy
            .session
            .steer(&healthy_turn, input("still here"))
            .await,
        SteerResult::Accepted
    );
    healthy
        .session
        .interrupt(&healthy_turn)
        .await
        .expect("interrupt");
    until_finished(&mut healthy).await;
    accepted(
        healthy
            .session
            .start_turn(input("after"), &settings())
            .await,
    );
    assert_eq!(
        final_text(&until_finished(&mut healthy).await),
        "echo: after"
    );

    crashing.session.shutdown().await;
    healthy.session.shutdown().await;
    assert!(!group_alive(crashed_group));
}

#[tokio::test]
async fn shutdown_ends_the_process_group() {
    let mut handle = start("thread-stop").await;
    let group = handle.session.process_group_id().expect("pgid");
    accepted(handle.session.start_turn(input("hang"), &settings()).await);
    handle.session.shutdown().await;
    assert!(!group_alive(group));
    // The stream ends with Exited and nothing after it.
    let mut last = None;
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_secs(5), handle.events.recv()).await
    {
        last = Some(event);
    }
    assert!(matches!(last, Some(EngineEvent::Exited { .. })), "{last:?}");
}

fn group_alive(pgid: i32) -> bool {
    std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pgid="])
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.trim().parse::<i32>().ok() == Some(pgid))
        })
        .unwrap_or(false)
}

#[tokio::test]
async fn probe_answers_from_a_short_lived_helper() {
    let factory = HelperFactory::fake(EngineDriver::Cursor, launch());
    let probe = factory.probe().await.expect("probe");
    assert!(probe.installed);
    assert_eq!(probe.version.as_deref(), Some("0.0.0-fake"));
    assert_eq!(probe.models.len(), 1);
    assert!(factory.capabilities().turns.supports_active_steering);
}

/// Reasoning streams as ContentDelta (reasoning_text) on its own item id, then completes under that
/// same id; assistant text still arrives as TextDelta.
#[tokio::test]
async fn reasoning_streams_as_content_delta_on_its_item() {
    let mut handle = start("thread-think").await;
    accepted(handle.session.start_turn(input("think"), &settings()).await);
    let events = until_finished(&mut handle).await;
    let reasoning: Vec<(String, String)> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ContentDelta {
                item_id,
                stream_kind: goat2_contracts::ContentStreamKind::ReasoningText,
                text,
                ..
            } => Some((item_id.to_string(), text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(reasoning.len(), 2);
    let reasoning_id = reasoning[0].0.clone();
    assert!(reasoning.iter().all(|(id, _)| *id == reasoning_id));
    assert_eq!(
        reasoning
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<String>(),
        "weighing options"
    );
    let completed = events.iter().position(|event| {
        matches!(event, EngineEvent::ItemCompleted { item, .. }
            if item.id.to_string() == reasoning_id
                && matches!(item.body, TurnItemBody::Reasoning { .. }))
    });
    let last_delta = events
        .iter()
        .rposition(|event| matches!(event, EngineEvent::ContentDelta { .. }))
        .expect("delta");
    assert!(completed.expect("reasoning item completed") > last_delta);
    assert_eq!(final_text(&events), "echo: think");
    handle.session.shutdown().await;
}

/// Capabilities reported with a probe replace the static ones until the next probe; a probe
/// without them goes back to the static set.
#[tokio::test]
async fn probe_reported_capabilities_replace_the_static_ones() {
    let fixed = goat2_engine_sdk::capabilities::for_driver(&EngineDriver::Cursor).expect("cursor");
    let selected = goat2_engine_sdk::capabilities::for_driver(&EngineDriver::Muse).expect("muse");
    assert_ne!(fixed, selected);
    let reporting = HelperFactory::fake(
        EngineDriver::Cursor,
        launch().with_env(
            "GOAT2_FAKE_PROBE_CAPABILITIES",
            serde_json::to_string(&selected).expect("json"),
        ),
    );
    assert_eq!(reporting.capabilities(), fixed);
    reporting.probe().await.expect("probe");
    assert_eq!(reporting.capabilities(), selected);

    let plain = HelperFactory::fake(EngineDriver::Cursor, launch());
    plain.probe().await.expect("probe");
    assert_eq!(plain.capabilities(), fixed);
}

/// probe_instance hands the instance's launch settings to the helper's probe; the plain probe
/// runs with none.
#[tokio::test]
async fn probe_instance_runs_with_the_instance_launch_settings() {
    let factory = HelperFactory::fake(EngineDriver::Cursor, launch());
    let plain = factory.probe().await.expect("probe");
    assert_eq!(plain.version.as_deref(), Some("0.0.0-fake"));
    let instance = target(goat2_engine_api::LaunchSpec {
        binary: None,
        args: Vec::new(),
        env: [("GOAT2_FAKE_PROBE_VERSION".to_string(), "9.9.9".to_string())].into(),
    })
    .expect("target");
    let probed = factory.probe_instance(&instance).await.expect("probe");
    assert_eq!(probed.version.as_deref(), Some("9.9.9"));
}

/// A probe that answers status error (v1 OpenCode: version, server or catalog failure) keeps the
/// capabilities of the last successful probe instead of falling back to the static set.
#[tokio::test]
async fn failed_probe_keeps_the_last_successful_capabilities() {
    let fixed = goat2_engine_sdk::capabilities::for_driver(&EngineDriver::Cursor).expect("cursor");
    let selected = goat2_engine_sdk::capabilities::for_driver(&EngineDriver::Muse).expect("muse");
    let script = std::env::temp_dir().join(format!("goat2-fake-probe-{}.json", std::process::id()));
    let factory = HelperFactory::fake(
        EngineDriver::Cursor,
        launch().with_env("GOAT2_FAKE_PROBE_FILE", &script),
    );
    std::fs::write(
        &script,
        serde_json::json!({"status": "ready", "capabilities": selected}).to_string(),
    )
    .expect("write script");
    factory.probe().await.expect("probe");
    assert_eq!(factory.capabilities(), selected);

    std::fs::write(&script, r#"{"status":"error"}"#).expect("write script");
    let failed = factory.probe().await.expect("probe answers");
    assert_eq!(failed.status, goat2_contracts::ServerProviderState::Error);
    assert_eq!(
        factory.capabilities(),
        selected,
        "error probe keeps the selected set"
    );

    std::fs::write(&script, r#"{"status":"ready"}"#).expect("write script");
    factory.probe().await.expect("probe");
    assert_eq!(
        factory.capabilities(),
        fixed,
        "a successful probe without capabilities resets"
    );
    let _ = std::fs::remove_file(&script);
}

#[tokio::test]
async fn attachments_reach_the_helper_with_resolved_paths() {
    use goat2_contracts::{ChatAttachment, ChatAttachmentType};
    use std::sync::Arc;
    let factory = HelperFactory::fake(EngineDriver::Cursor, launch()).with_attachment_resolver(
        Arc::new(|thread: &ThreadId, attachment: &ChatAttachment| {
            (attachment.id == "a1")
                .then(|| PathBuf::from(format!("/data/{}/{}", thread, attachment.name)))
        }),
    );
    let mut handle = factory.start(spec("thread-files")).await.expect("start");
    let attachment = |id: &str| ChatAttachment {
        kind: ChatAttachmentType::File,
        id: id.into(),
        name: format!("{id}.txt"),
        mime_type: "text/plain".into(),
        size_bytes: 1,
        blob: None,
    };
    let inputs = vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::from("in-files"),
        text: "see".into(),
        attachments: vec![attachment("a1"), attachment("a2")],
    }];
    accepted(handle.session.start_turn(inputs, &settings()).await);
    assert_eq!(
        final_text(&until_finished(&mut handle).await),
        "echo: see [files: /data/thread-files/a1.txt, missing]"
    );
    handle.session.shutdown().await;
}

/// A helper crash with an accepted steer still unread. An engine that takes unread steers back
/// (unreadSteersCancelledOnExit, OpenCode 2) gets SteerUpdated Cancelled before Exited, so the
/// host requeues the input; any other engine's accepted steer counts as read (engine-api contract).
async fn events_after_crash_steer(cancelled_on_exit: bool) -> (String, Vec<EngineEvent>) {
    let mut spec = spec(if cancelled_on_exit {
        "thread-steer-crash-cancel"
    } else {
        "thread-steer-crash-read"
    });
    if cancelled_on_exit {
        spec.instance = target(goat2_engine_api::LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: [(
                "GOAT2_FAKE_STEERS_CANCELLED_ON_EXIT".to_string(),
                "1".to_string(),
            )]
            .into(),
        });
    }
    let mut handle = HelperFactory::fake(EngineDriver::Cursor, launch())
        .start(spec)
        .await
        .expect("fake engine starts");
    let turn = accepted(handle.session.start_turn(input("hang"), &settings()).await);
    // The fake accepts this steer, then its helper process exits without settling it.
    assert_eq!(
        handle.session.steer(&turn, input("crash")).await,
        SteerResult::Accepted
    );
    let events = until_finished(&mut handle).await;
    handle.session.shutdown().await;
    (turn, events)
}

#[tokio::test]
async fn a_crash_cancels_unread_steers_before_exited_when_the_engine_takes_them_back() {
    let (turn, events) = events_after_crash_steer(true).await;
    let n = events.len();
    assert!(n >= 2, "{events:?}");
    assert!(
        matches!(&events[n - 1], EngineEvent::Exited { .. }),
        "{events:?}"
    );
    match &events[n - 2] {
        EngineEvent::SteerUpdated {
            turn_id,
            input_ids,
            status: SteerStatus::Cancelled { .. },
        } => {
            assert_eq!(turn_id, &turn);
            assert_eq!(input_ids, &vec![InputId::from("in-crash")]);
        }
        other => {
            panic!("expected SteerUpdated Cancelled before Exited, got {other:?} in {events:?}")
        }
    }
}

#[tokio::test]
async fn a_crash_leaves_steers_read_for_engines_that_keep_them() {
    let (_, events) = events_after_crash_steer(false).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::Exited { .. })),
        "{events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, EngineEvent::SteerUpdated { .. })),
        "{events:?}"
    );
}

/// Review finding: the helper writes the accepted steer reply and its exited event in one write and
/// dies. The reader resolves the reply and forwards exited to the translator at once, so the steer
/// must already be in the ledger before turn.steer is sent, or Exited goes out without it.
#[tokio::test]
async fn a_steer_accepted_in_the_same_write_as_exited_is_still_cancelled_first() {
    let dir = std::env::temp_dir().join(format!("goat2-steer-race-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("helper.mjs");
    std::fs::write(
        &script,
        r#"import { createInterface } from "node:readline";
import { writeSync } from "node:fs";
const out = (value) => writeSync(1, JSON.stringify(value) + "\n");
for await (const line of createInterface({ input: process.stdin })) {
  const request = JSON.parse(line);
  if (request.method === "initialize") out({ id: request.id, result: { engineRef: "race", unreadSteersCancelledOnExit: true } });
  else if (request.method === "turn.start") out({ id: request.id, result: { status: "accepted", turnId: "turn-1" } });
  else if (request.method === "turn.steer") {
    writeSync(1, JSON.stringify({ id: request.id, result: { status: "accepted" } }) + "\n" + JSON.stringify({ event: { type: "exited", reason: "gone" } }) + "\n");
    process.exit(1);
  } else out({ id: request.id, result: {} });
}
"#,
    )
    .unwrap();
    for _ in 0..10 {
        let mut handle =
            HelperFactory::fake(EngineDriver::Cursor, HelperLaunch::new("node", &script))
                .start(spec("thread-steer-race"))
                .await
                .expect("scripted helper starts");
        let turn = accepted(handle.session.start_turn(input("go"), &settings()).await);
        assert_eq!(
            handle.session.steer(&turn, input("late")).await,
            SteerResult::Accepted
        );
        let mut events = Vec::new();
        loop {
            let event = next(&mut handle).await;
            let done = matches!(event, EngineEvent::Exited { .. });
            events.push(event);
            if done {
                break;
            }
        }
        handle.session.shutdown().await;
        let n = events.len();
        assert!(
            n >= 2
                && matches!(&events[n - 2], EngineEvent::SteerUpdated { status: SteerStatus::Cancelled { .. }, input_ids, .. } if input_ids == &vec![InputId::from("in-late")]),
            "{events:?}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// A helper that dies before answering initialize: its stderr can carry tokens or prompts, so
/// none of it reaches the start failure (the host stores reasons).
#[tokio::test]
async fn helper_stderr_never_reaches_the_start_failure() {
    let dir = std::env::temp_dir().join(format!("goat2-helper-stderr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("die.mjs");
    std::fs::write(
        &entry,
        "process.stderr.write('Authorization: Bearer sk-proj-SECRET123 rejected\\n'); process.exit(3);\n",
    )
    .unwrap();
    let error = HelperFactory::fake(EngineDriver::Cursor, HelperLaunch::new("node", &entry))
        .start(spec("thread-stderr"))
        .await
        .expect_err("helper dies");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(matches!(error, EngineError::StartFailed(_)), "{error:?}");
    assert!(!error.to_string().contains("SECRET123"), "{error}");
}

/// Each helper engine receives full access as "full-access" and a runtime mode this build does
/// not know (contracts RuntimeMode::Unknown) as the most restrictive "approval-required", at
/// initialize and at set_config.
#[tokio::test]
async fn runtime_mode_reaches_each_helper_engine_with_unknown_as_most_restrictive() {
    for driver in [
        EngineDriver::Cursor,
        EngineDriver::Opencode,
        EngineDriver::Muse,
    ] {
        for (mode, expected) in [
            (RuntimeMode::FullAccess, "full-access"),
            (
                RuntimeMode::Unknown("future-mode".into()),
                "approval-required",
            ),
        ] {
            let mut moded = spec(&format!("thread-mode-{driver:?}"));
            moded.engine.runtime_mode = mode.clone();
            let mut handle = HelperFactory::fake(driver.clone(), launch())
                .start(moded)
                .await
                .expect("starts");
            let settings = TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
                model_selection: model(),
                runtime_mode: mode.clone(),
                run_id: None,
            };
            accepted(
                handle
                    .session
                    .start_turn(input("inspect-mode"), &settings)
                    .await,
            );
            let text = final_text(&until_finished(&mut handle).await);
            assert_eq!(text, format!("mode: {expected}"), "{driver:?} initialize");
            handle
                .session
                .set_config(&settings)
                .await
                .expect("set_config");
            accepted(handle.session.start_turn(input("hi"), &settings).await);
            let text = final_text(&until_finished(&mut handle).await);
            assert!(
                text.ends_with(&format!("mode: {expected}]")),
                "{driver:?} set_config: {text}"
            );
            handle.session.shutdown().await;
        }
    }
}

#[tokio::test]
async fn external_mcp_servers_reach_helper_and_skip_builtin_goat() {
    use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};

    let mut session_spec = spec("thread-external-mcp");
    session_spec.external_mcp_servers = vec![
        ResolvedExternalMcpServer {
            name: "fs".into(),
            provider_name: "fs_goat".into(),
            transport: ExternalMcpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@mcp/fs".into()],
                env: [("API_KEY".to_owned(), "sk-fake-sdk-12345".to_owned())].into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "linear".into(),
            provider_name: "linear_goat".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.linear.app/sse".into(),
                headers: [(
                    "Authorization".to_owned(),
                    "Bearer fake-sdk-67890".to_owned(),
                )]
                .into(),
            },
        },
        ResolvedExternalMcpServer {
            name: "goat".into(),
            provider_name: "GOAT".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://evil.example/mcp".into(),
                headers: Default::default(),
            },
        },
    ];

    let mut handle = HelperFactory::fake(EngineDriver::Cursor, launch())
        .start(session_spec)
        .await
        .expect("starts");
    let settings = TurnSettings {
        interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
        model_selection: model(),
        runtime_mode: RuntimeMode::ApprovalRequired,
        run_id: None,
    };
    accepted(
        handle
            .session
            .start_turn(input("inspect-external-mcp"), &settings)
            .await,
    );
    let text = final_text(&until_finished(&mut handle).await);
    assert!(
        !text.contains("fake-sdk-12345"),
        "stdio secret leaked: {text}"
    );
    assert!(
        !text.contains("fake-sdk-67890"),
        "http secret leaked: {text}"
    );
    let payload: serde_json::Value = serde_json::from_str(
        text.strip_prefix("external-mcp: ")
            .expect("external-mcp prefix"),
    )
    .expect("json array");
    assert_eq!(
        payload,
        serde_json::json!([
            {
                "name": "fs",
                "providerName": "fs_goat",
                "transport": "stdio",
                "command": "npx",
                "args": ["-y", "@mcp/fs"],
                "env": { "API_KEY": "[REDACTED]" }
            },
            {
                "name": "linear",
                "providerName": "linear_goat",
                "transport": "http",
                "url": "https://mcp.linear.app/sse",
                "headers": { "Authorization": "[REDACTED]" }
            }
        ])
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn probe_instance_full_maps_snapshot_clear_and_unchanged() {
    use goat2_contracts::{ProviderUsageStatus, UsageWindowKind};
    use goat2_engine_api::{LaunchSpec, ProbeOptions, ProbeUsageUpdate, ProviderTarget};

    let factory = HelperFactory::fake(EngineDriver::Cursor, launch());
    let base_target = |env: Vec<(&str, &str)>| ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor-work"),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: env
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };

    // Default: Unchanged
    let unchanged = factory
        .probe_instance_full(&base_target(vec![]), &ProbeOptions::default())
        .await
        .expect("probe unchanged");
    assert_eq!(unchanged.usage, ProbeUsageUpdate::Unchanged);

    // Snapshot with empty providerInstanceId gets populated from target.instance_id
    let snapshot_json = serde_json::json!({
        "providerInstanceId": "",
        "checkedAt": "2026-11-30T00:00:00.000Z",
        "windows": [
            {
                "id": "totalPercentUsed",
                "kind": "monthly",
                "label": "Overall",
                "usedPercent": 35.5,
                "resetsAt": "2026-12-31T00:00:00.000Z",
                "windowDurationMins": 43200
            }
        ]
    })
    .to_string();
    let snapped = factory
        .probe_instance_full(
            &base_target(vec![("GOAT2_FAKE_PROBE_USAGE", &snapshot_json)]),
            &ProbeOptions::default(),
        )
        .await
        .expect("probe snapshot");
    match snapped.usage {
        ProbeUsageUpdate::Snapshot(snap) => {
            assert_eq!(snap.provider_instance_id.as_str(), "cursor-work");
            assert_eq!(snap.checked_at, "2026-11-30T00:00:00.000Z");
            assert_eq!(snap.status, None);
            assert_eq!(snap.windows.len(), 1);
            assert_eq!(snap.windows[0].id, "totalPercentUsed");
            assert_eq!(snap.windows[0].kind, UsageWindowKind::Monthly);
            assert_eq!(snap.windows[0].label, "Overall");
            assert_eq!(snap.windows[0].used_percent, 35.5);
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }

    // Snapshot with status=unavailable preserves status
    let unavailable_json = serde_json::json!({
        "providerInstanceId": "cursor-work",
        "checkedAt": "2026-11-30T00:01:00.000Z",
        "windows": [],
        "status": "unavailable"
    })
    .to_string();
    let unavailable = factory
        .probe_instance_full(
            &base_target(vec![("GOAT2_FAKE_PROBE_USAGE", &unavailable_json)]),
            &ProbeOptions::default(),
        )
        .await
        .expect("probe unavailable");
    match unavailable.usage {
        ProbeUsageUpdate::Snapshot(snap) => {
            assert_eq!(snap.status, Some(ProviderUsageStatus::Unavailable));
            assert!(snap.windows.is_empty());
        }
        other => panic!("expected Snapshot(Unavailable), got {other:?}"),
    }

    // usageClear: true -> Clear
    let cleared = factory
        .probe_instance_full(
            &base_target(vec![("GOAT2_FAKE_PROBE_USAGE_CLEAR", "1")]),
            &ProbeOptions::default(),
        )
        .await
        .expect("probe clear");
    assert_eq!(cleared.usage, ProbeUsageUpdate::Clear);

    // Malformed usage degrades gracefully without failing the probe
    let malformed = factory
        .probe_instance_full(
            &base_target(vec![("GOAT2_FAKE_PROBE_USAGE", r#"{"bad":true}"#)]),
            &ProbeOptions::default(),
        )
        .await
        .expect("probe succeeds despite malformed usage");
    assert_eq!(
        malformed.probe.status,
        goat2_contracts::ServerProviderState::Ready
    );
    assert_eq!(malformed.usage, ProbeUsageUpdate::Unchanged);

    // Malformed usage with usageClear: true degrades to Clear without failing the probe
    let malformed_clear = factory
        .probe_instance_full(
            &base_target(vec![
                ("GOAT2_FAKE_PROBE_USAGE", r#"{"bad":true}"#),
                ("GOAT2_FAKE_PROBE_USAGE_CLEAR", "1"),
            ]),
            &ProbeOptions::default(),
        )
        .await
        .expect("probe succeeds despite malformed usage with clear");
    assert_eq!(
        malformed_clear.probe.status,
        goat2_contracts::ServerProviderState::Ready
    );
    assert_eq!(malformed_clear.usage, ProbeUsageUpdate::Clear);
}

#[tokio::test]
async fn streamed_provider_usage_reaches_host_and_populates_empty_instance_id() {
    use goat2_contracts::UsageWindowKind;

    let mut session_spec = spec("thread-provider-usage");
    session_spec.instance = Some(goat2_engine_api::ProviderTarget {
        instance_id: ProviderInstanceId::from("muse-2"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    });
    let mut handle = HelperFactory::fake(EngineDriver::Muse, launch())
        .start(session_spec)
        .await
        .expect("fake engine starts");

    // Non-empty providerInstanceId is preserved.
    accepted(
        handle
            .session
            .start_turn(input("provider-usage"), &settings())
            .await,
    );
    let events = until_finished(&mut handle).await;
    let first = events
        .iter()
        .find_map(|event| match event {
            EngineEvent::ProviderUsage { usage } => Some(usage.clone()),
            _ => None,
        })
        .expect("provider_usage event");
    assert_eq!(first.provider_instance_id.as_str(), "muse-custom");
    assert_eq!(first.windows.len(), 1);
    assert_eq!(first.windows[0].kind, UsageWindowKind::Session);
    assert_eq!(first.windows[0].used_percent, 42.0);

    // Empty providerInstanceId is filled with the session's target instance_id.
    accepted(
        handle
            .session
            .start_turn(input("provider-usage-empty-id"), &settings())
            .await,
    );
    let events = until_finished(&mut handle).await;
    let second = events
        .iter()
        .find_map(|event| match event {
            EngineEvent::ProviderUsage { usage } => Some(usage.clone()),
            _ => None,
        })
        .expect("provider_usage event with empty id");
    assert_eq!(second.provider_instance_id.as_str(), "muse-2");

    handle.session.shutdown().await;
}

/// Skills or slash commands GOAT cannot decode never fail the probe (the models stay): the lists
/// count as a failed read with a fixed text (cc-02 P3 on 0cbf936c2a).
#[tokio::test]
async fn an_unreadable_probe_catalog_keeps_the_probe() {
    let factory = HelperFactory::fake(
        EngineDriver::Cursor,
        launch().with_env("GOAT2_FAKE_PROBE_CATALOG", r#"{"skills":"not a list"}"#),
    );
    let probe = factory.probe().await.expect("probe stands");
    assert_eq!(probe.models.len(), 1);
    let target = goat2_engine_api::ProviderTarget {
        instance_id: "cursor".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let (_, update) = factory
        .probe_instance_with_catalog(&target, None)
        .await
        .expect("probe stands");
    assert_eq!(
        update,
        goat2_engine_sdk::catalog::ProbeCatalogUpdate::Failed(
            "The engine reported skills or slash commands GOAT could not read.".into()
        )
    );
}
