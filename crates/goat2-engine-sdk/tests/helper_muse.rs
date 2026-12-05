//! Muse adapter through the actual JSONL helper and a scripted, offline SDK.
use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, InputId, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
    TurnItemBody,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, McpEndpoint, SessionSpec, TurnOutcome, TurnSettings,
    TurnStartResult,
};
use goat2_engine_sdk::{HelperFactory, HelperLaunch};

#[tokio::test]
async fn muse_fake_turn_crosses_helper_and_validates_items() {
    // Under approval-required, the workflow child approval reaches the host as a session
    // request; under full access the helper accepts it itself (v1 adapter.ts:1183-1199).
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let launch = HelperLaunch::new("node", root.join("apps/engine-helper/src/main.ts")).with_env(
        "GOAT2_ENGINE_HELPER_SDK_MUSE",
        root.join("apps/engine-helper/test/fakes/muse-sdk.ts"),
    );
    let factory = HelperFactory::new(EngineDriver::Muse, launch).expect("Muse helper");
    let model = ModelSelection {
        instance_id: ProviderInstanceId::from("muse"),
        model: "muse-example".into(),
        options: None,
    };
    let spec = SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: ThreadId::from("muse-thread"),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("muse"),
            model_selection: model.clone(),
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "fake".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    };
    let mut handle = factory.start(spec).await.expect("Muse starts");
    let result = handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::from("input"),
                text: "background".into(),
                attachments: Vec::new(),
            }],
            &TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
                run_id: None,
                model_selection: model,
                runtime_mode: RuntimeMode::ApprovalRequired,
            },
        )
        .await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    let mut reasoning_delta = false;
    let mut delta = String::new();
    let mut message = false;
    let mut tool = false;
    let mut finished = false;
    let mut request: Option<String> = None;
    let mut continuation: Option<String> = None;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream");
        match event {
            EngineEvent::TextDelta { text, .. } => delta.push_str(&text),
            EngineEvent::ContentDelta {
                stream_kind: goat2_contracts::ContentStreamKind::ReasoningText,
                text,
                ..
            } => {
                reasoning_delta |= text == "think";
            }
            EngineEvent::ItemCompleted { item, .. } => match item.body {
                TurnItemBody::AssistantMessage { text, .. } => message = text == "hello",
                TurnItemBody::DynamicTool { tool_name, .. } => {
                    tool = tool_name.as_deref() == Some("goat_call");
                }
                _ => {}
            },
            EngineEvent::TurnFinished { outcome, .. } => {
                assert!(matches!(outcome, TurnOutcome::Done));
                finished = true;
            }
            // Keys are opaque handles: the child approval is found by its content, and its key
            // carries no part of the native ID.
            EngineEvent::SessionRequestOpened {
                key, kind, summary, ..
            } if kind == goat2_contracts::RequestKind::Approval && summary == "ls" => {
                assert!(key.starts_with("approval:"), "{key}");
                assert!(!key.contains("background"), "{key}");
                request = Some(key);
            }
            // The held wake is offered under a GOAT handle, never Muse's wake turn ID.
            EngineEvent::ContinuationRequested { key, .. } => {
                assert!(key.starts_with("continuation:"), "{key}");
                assert!(
                    !key.contains("background") && !key.contains("wake"),
                    "{key}"
                );
                continuation = Some(key);
            }
            EngineEvent::Exited { reason } => panic!("unexpected exit: {reason}"),
            _ => {}
        }
        if finished && request.is_some() && continuation.is_some() {
            break;
        }
    }
    assert!(reasoning_delta, "reasoning must stream to Rust");
    assert_eq!(delta, "hello");
    assert!(message && tool, "both items must deserialize through Rust");
    let continuation = continuation.expect("background events reach Rust");
    // Answering that exact key reaches Muse as approval/decide for native ID
    // "background-approval": the fake resolves the ID it was sent, which closes this key.
    let key = request.expect("child approval");
    handle
        .session
        .answer_request(
            &key,
            goat2_engine_api::RequestAnswer {
                outcome: goat2_contracts::RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("answer");
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream");
        if matches!(&event, EngineEvent::RequestClosed { key: closed } if *closed == key) {
            break;
        }
    }
    // Starting the continuation with exactly that handle resumes the held wake: its buffered
    // reply is replayed and the continuation turn finishes.
    let started = handle
        .session
        .start_continuation(
            &continuation,
            Vec::new(),
            &TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
                model_selection: ModelSelection {
                    instance_id: ProviderInstanceId::from("muse"),
                    model: "muse-example".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                run_id: None,
            },
        )
        .await;
    let TurnStartResult::Accepted { turn_id } = started else {
        panic!("continuation must start: {started:?}")
    };
    let mut replayed = false;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream");
        match event {
            EngineEvent::ItemCompleted {
                turn_id: on, item, ..
            } if on == turn_id => {
                replayed |= matches!(&item.body, TurnItemBody::AssistantMessage { text, .. } if text == "wake reply");
            }
            EngineEvent::TurnFinished { turn_id: on, .. } if on == turn_id => break,
            _ => {}
        }
    }
    assert!(
        replayed,
        "the held wake's events are replayed in the continuation"
    );
    handle.session.shutdown().await;
}

// A sign-in the helper reports while initialize fails reaches the host in the start failure.
#[tokio::test]
async fn muse_start_sign_in_failure_reaches_the_host() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let launch = HelperLaunch::new("node", root.join("apps/engine-helper/src/main.ts"))
        .with_env(
            "GOAT2_ENGINE_HELPER_SDK_MUSE",
            root.join("apps/engine-helper/test/fakes/muse-sdk.ts"),
        )
        .with_env("GOAT2_MUSE_FAKE_FAIL", "auth");
    let factory = HelperFactory::new(EngineDriver::Muse, launch).expect("Muse helper");
    let model = ModelSelection {
        instance_id: ProviderInstanceId::from("muse"),
        model: "muse-example".into(),
        options: None,
    };
    let spec = SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: ThreadId::from("muse-auth"),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("muse"),
            model_selection: model,
            runtime_mode: RuntimeMode::FullAccess,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "fake".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    };
    let Err(error) = factory.start(spec).await else {
        panic!("Muse start must fail")
    };
    let reason = error.to_string();
    assert!(reason.contains("sign-in"), "{reason}");
    assert!(!reason.contains("SECRET123"), "{reason}");
}

// A shown approval whose requirement changes reaches the host as a new request: the old key is
// closed, the new key carries the new command, and an answer to the old key decides nothing.
#[tokio::test]
async fn muse_updated_approval_reaches_the_host_under_a_new_key() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let launch = HelperLaunch::new("node", root.join("apps/engine-helper/src/main.ts")).with_env(
        "GOAT2_ENGINE_HELPER_SDK_MUSE",
        root.join("apps/engine-helper/test/fakes/muse-sdk.ts"),
    );
    let factory = HelperFactory::new(EngineDriver::Muse, launch).expect("Muse helper");
    let model = ModelSelection {
        instance_id: ProviderInstanceId::from("muse"),
        model: "muse-example".into(),
        options: None,
    };
    let spec = SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: ThreadId::from("muse-update"),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("muse"),
            model_selection: model.clone(),
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "fake".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    };
    let mut handle = factory.start(spec).await.expect("Muse starts");
    let result = handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::from("input"),
                text: "child-update".into(),
                attachments: Vec::new(),
            }],
            &TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
                model_selection: model,
                runtime_mode: RuntimeMode::ApprovalRequired,
                run_id: None,
            },
        )
        .await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    let mut sequence = Vec::new();
    while sequence.len() < 3 {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream");
        match event {
            EngineEvent::SessionRequestOpened { key, summary, .. } => {
                sequence.push(("open", key, summary))
            }
            EngineEvent::RequestClosed { key } => sequence.push(("close", key, String::new())),
            _ => {}
        }
    }
    // Opaque handles: no part of the native ID "c-up" in any key.
    assert!(
        sequence
            .iter()
            .all(|(_, key, _)| key.starts_with("approval:") && !key.contains("c-up")),
        "{sequence:?}"
    );
    let (old, current) = (sequence[0].1.clone(), sequence[2].1.clone());
    assert_eq!(
        sequence,
        vec![
            ("open", old.clone(), "ls".to_owned()),
            ("close", old.clone(), String::new()),
            ("open", current.clone(), "rm -rf build".to_owned()),
        ]
    );
    assert_ne!(old, current);
    let decline = || goat2_engine_api::RequestAnswer {
        outcome: goat2_contracts::RequestOutcome::Decline,
        text: None,
        answers: None,
    };
    // An answer to the superseded handle decides nothing and closes it again; the current one
    // answers (the fake then resolves c-up, which closes the current handle).
    handle
        .session
        .answer_request(&old, decline())
        .await
        .expect("an old handle closes cleanly");
    handle
        .session
        .answer_request(&current, decline())
        .await
        .expect("the current handle answers");
    let mut closed = Vec::new();
    while !closed.contains(&current) {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream");
        if let EngineEvent::RequestClosed { key } = event {
            closed.push(key);
        }
    }
    assert_eq!(closed, vec![old, current]);
    handle.session.shutdown().await;
}
