//! Aside takes a message into the running turn when its bridge says that it can.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode};
use goat2_engine_acp::{AcpEngineFactory, McpBridgeCommand, agents::aside::Aside};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, EngineInputKind, LaunchSpec, McpEndpoint,
    ProviderTarget, SessionSpec, SteerResult, SteerStatus, TurnOutcome, TurnSettings,
};

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("aside"),
        model: "default".into(),
        options: None,
    }
}

fn input(id: &str, text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: id.into(),
        text: text.into(),
        attachments: vec![],
    }]
}

#[tokio::test]
async fn aside_steers_with_a_prompt_when_the_bridge_advertises_it() {
    for (meta, steers) in [(r#"{"steerWithPrompt":true}"#, true), ("{}", false)] {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("requests.log");
        let env = [
            ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
            ("GOAT_ACP_CAPABILITIES_META_JSON", meta),
            ("GOAT_ACP_STEERS_WITH_PROMPT", "1"),
            ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
        ];
        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("aside"),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-acp-mock-agent").into()),
                args: vec![],
                env: BTreeMap::from(env.map(|(key, value)| (key.to_owned(), value.to_owned()))),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        };
        let spec = SessionSpec {
            instance: Some(target),
            ..SessionSpec::new(
                "t".into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "aside".into(),
                    model_selection: model(),
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().to_string_lossy().into_owned(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:9/mcp".into(),
                    bearer_token: "fake".into(),
                },
            )
        };
        let mut handle = AcpEngineFactory::new(Arc::new(Aside::default()))
            .with_mcp_bridge(McpBridgeCommand::new(
                "/goat2-test/bin/goat2-acp-mcp-bridge",
                Vec::<String>::new(),
            ))
            .start(spec)
            .await
            .unwrap();
        let turns = handle.session.live_capabilities().unwrap().turns;
        assert_eq!(turns.supports_active_steering, steers, "{meta}");

        let settings = TurnSettings::new(model(), RuntimeMode::FullAccess);
        handle.session.set_goat_turn(Some("goat-turn-1".into()));
        handle
            .session
            .start_turn(input("first", "start"), &settings)
            .await;
        let turn_id = loop {
            if let EngineEvent::TextDelta { turn_id, .. } = handle.events.recv().await.unwrap() {
                break turn_id;
            }
        };
        let steered = handle
            .session
            .steer(&turn_id, input("steer", "also this"))
            .await;
        if !steers {
            assert!(
                matches!(steered, SteerResult::Declined { .. }),
                "{steered:?}"
            );
            handle.session.shutdown().await;
            continue;
        }
        assert_eq!(steered, SteerResult::Accepted);
        let read = tokio::time::timeout(Duration::from_secs(10), async {
            let mut read = false;
            loop {
                match handle.events.recv().await.unwrap() {
                    EngineEvent::SteerUpdated {
                        status: SteerStatus::Completed,
                        input_ids,
                        ..
                    } => read = input_ids == ["steer".into()],
                    EngineEvent::TurnFinished { outcome, .. } => {
                        assert_eq!(outcome, TurnOutcome::Done);
                        break read;
                    }
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        assert!(read, "the steer was read");
        // Both messages belong to the same GOAT turn, and Aside has to know which.
        let log = std::fs::read_to_string(&log).unwrap();
        let named = (log.lines())
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter(|request| request["method"] == "session/prompt")
            .map(|request| request["params"]["_meta"]["goatTurn"].clone());
        assert_eq!(named.collect::<Vec<_>>(), ["goat-turn-1", "goat-turn-1"]);
        handle.session.shutdown().await;
    }
}
