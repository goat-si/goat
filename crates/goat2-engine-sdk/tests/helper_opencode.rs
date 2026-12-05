//! Offline OpenCode SDK replay through the real helper and Rust driver.
use goat2_contracts::{
    EngineConfig, EngineDriver, InputId, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
    TurnItemBody,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, McpEndpoint, SessionSpec, TurnOutcome, TurnSettings,
    TurnStartResult,
};
use goat2_engine_sdk::{HelperFactory, HelperLaunch};
use std::{path::PathBuf, time::Duration};

mod support;

#[tokio::test]
async fn opencode_turn_projects_valid_items() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    support::helper_dependencies();
    let launch = HelperLaunch::new("node", root.join("apps/engine-helper/src/main.ts")).with_env(
        "GOAT2_ENGINE_HELPER_SDK_OPENCODE",
        root.join("apps/engine-helper/test/fakes/opencode-sdk.ts")
            .to_string_lossy()
            .into_owned(),
    );
    let factory = HelperFactory::new(EngineDriver::Opencode, launch).expect("OpenCode driver");
    let model = ModelSelection {
        instance_id: ProviderInstanceId::from("opencode"),
        model: "test/model".into(),
        options: None,
    };
    let spec = SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: ThreadId::from("opencode-test"),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("opencode"),
            model_selection: model.clone(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: format!("{}", std::process::id()),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    };
    let mut handle = factory.start(spec).await.expect("session starts");
    let input = vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::from("input"),
        text: "hello".into(),
        attachments: vec![],
    }];
    let settings = TurnSettings {
        interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
        run_id: None,
        model_selection: model,
        runtime_mode: RuntimeMode::FullAccess,
    };
    assert!(matches!(
        handle.session.start_turn(input, &settings).await,
        TurnStartResult::Accepted { .. }
    ));
    let mut text = false;
    let mut tool = false;
    let mut usage_received = false;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream closed");
        match event {
            EngineEvent::ItemCompleted { item, .. } => match item.body {
                TurnItemBody::AssistantMessage { text: body, .. } => {
                    assert_eq!(body, "Hello world");
                    text = true;
                }
                TurnItemBody::CommandExecution { .. } => tool = true,
                _ => {}
            },
            EngineEvent::TurnFinished { outcome, .. } => {
                assert!(matches!(outcome, TurnOutcome::Done));
                assert!(usage_received, "usage precedes the turn terminal");
                break;
            }
            EngineEvent::TokenUsage { usage, .. } => {
                assert_eq!(usage.used_tokens, 22);
                assert_eq!(usage.input_tokens, Some(14));
                assert_eq!(usage.cached_input_tokens, Some(3));
                assert_eq!(usage.output_tokens, Some(8));
                assert_eq!(usage.reasoning_output_tokens, Some(2));
                usage_received = true;
            }
            EngineEvent::Exited { reason } => panic!("helper exited: {reason}"),
            _ => {}
        }
    }
    assert!(text && tool, "validated message and tool items received");
    assert!(matches!(
        handle
            .session
            .start_turn(
                vec![EngineInput {
                    authored_text: None,
                    authored_range: None,
                    source_range: None,
                    native_skills: None,
                    kind: goat2_engine_api::EngineInputKind::Prompt,
                    input_id: InputId::from("reasoning"),
                    text: "reasoning-turn".into(),
                    attachments: vec![]
                }],
                &settings,
            )
            .await,
        TurnStartResult::Accepted { .. }
    ));
    let mut streamed = String::new();
    let mut reasoning_id = None;
    let mut completed = false;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream closed");
        match event {
            EngineEvent::ContentDelta {
                item_id,
                stream_kind: goat2_contracts::ContentStreamKind::ReasoningText,
                text,
                ..
            } => {
                assert!(!completed, "reasoning deltas precede completion");
                if let Some(id) = &reasoning_id {
                    assert_eq!(id, &item_id);
                } else {
                    reasoning_id = Some(item_id);
                }
                streamed.push_str(&text);
            }
            EngineEvent::ItemCompleted { item, .. }
                if matches!(item.body, TurnItemBody::Reasoning { .. }) =>
            {
                assert_eq!(reasoning_id.as_ref(), Some(&item.id));
                completed = true;
            }
            EngineEvent::TurnFinished { outcome, .. } => {
                assert!(matches!(outcome, TurnOutcome::Done));
                break;
            }
            EngineEvent::Exited { reason } => panic!("helper exited: {reason}"),
            _ => {}
        }
    }
    assert!(completed);
    assert_eq!(streamed, "Thinking carefully");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn compaction_item_crosses_helper_before_turn_completion() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    support::helper_dependencies();
    let launch = HelperLaunch::new("node", root.join("apps/engine-helper/src/main.ts")).with_env(
        "GOAT2_ENGINE_HELPER_SDK_OPENCODE",
        root.join("apps/engine-helper/test/fakes/opencode-sdk.ts"),
    );
    let factory = HelperFactory::new(EngineDriver::Opencode, launch).expect("OpenCode driver");
    let model = ModelSelection {
        instance_id: ProviderInstanceId::from("opencode"),
        model: "test/model".into(),
        options: None,
    };
    let spec = SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: ThreadId::from("opencode-compaction"),
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("opencode"),
            model_selection: model.clone(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        resume: None,
        mcp: McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "synthetic".into(),
        },
        host_generation: 1,
        process_generation: 1,
        instructions: None,
        instance: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
    };
    let mut handle = factory.start(spec).await.expect("session starts");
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
                text: "compact-turn".into(),
                attachments: vec![],
            }],
            &TurnSettings {
                interaction_mode: goat2_contracts::ProviderInteractionMode::Default,
                run_id: None,
                model_selection: model,
                runtime_mode: RuntimeMode::FullAccess,
            },
        )
        .await;
    assert!(matches!(result, TurnStartResult::Accepted { .. }));
    let mut compacted = false;
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), handle.events.recv())
            .await
            .expect("event timeout")
            .expect("event stream closed");
        match event {
            EngineEvent::ItemCompleted { item, .. } => {
                if let TurnItemBody::Compaction {
                    driver,
                    summary,
                    before_token_count,
                    after_token_count,
                } = item.body
                {
                    assert_eq!(driver.as_deref(), Some("opencode"));
                    assert_eq!(summary.as_deref(), Some("Context compacted"));
                    assert_eq!((before_token_count, after_token_count), (None, None));
                    compacted = true;
                }
            }
            EngineEvent::TurnFinished { outcome, .. } => {
                assert!(matches!(outcome, TurnOutcome::Done));
                assert!(compacted);
                break;
            }
            EngineEvent::Exited { reason } => panic!("helper exited: {reason}"),
            _ => {}
        }
    }
    handle.session.shutdown().await;
}
