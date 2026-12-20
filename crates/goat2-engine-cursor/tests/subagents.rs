//! Cursor's subagents end to end over the offline fixture: the driver asks cursor-agent for the child
//! stream (`clientCapabilities._meta.subagents`), projects the task tool call as a subagent, binds
//! the child session from `subagent_spawned` and keeps the child's own updates off the parent
//! timeline (shapes: src/subagents.rs).
use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode, TurnItemBody, TurnItemStatus};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, EngineInputKind, LaunchSpec, McpEndpoint,
    ProviderTarget, SessionSpec, TurnOutcome, TurnSettings,
};
use goat2_engine_cursor::factory::CursorFactory;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

const FAKE: &str = env!("CARGO_BIN_EXE_goat2-fake-cursor-acp");

fn model() -> ModelSelection {
    ModelSelection {
        instance_id: "cursor".into(),
        model: "test-model".into(),
        options: None,
    }
}

/// One full-access turn of the fixture's subagent scenario: (events, outcome, logged requests).
async fn subagent_turn(env: &[(&str, &str)]) -> (Vec<EngineEvent>, TurnOutcome, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let mut vars: BTreeMap<String, String> = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    vars.insert("FAKE_CURSOR_SCENARIO".into(), "subagent".into());
    vars.insert("FAKE_CURSOR_LOG".into(), log.to_string_lossy().into_owned());
    let spec = SessionSpec {
        instance: Some(ProviderTarget {
            instance_id: "cursor".into(),
            launch: Some(LaunchSpec {
                binary: Some(FAKE.into()),
                args: vec![],
                env: vars,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            "t".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "cursor".into(),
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
    let factory =
        CursorFactory::new(None).with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
            "/goat2-test/bin/goat2-acp-mcp-bridge",
            Vec::<String>::new(),
        ));
    let mut handle = factory.start(spec).await.expect("start");
    handle
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: EngineInputKind::Prompt,
                input_id: "i".into(),
                text: "explore".into(),
                attachments: vec![],
            }],
            &TurnSettings::new(model(), RuntimeMode::FullAccess),
        )
        .await;
    let mut events = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let event = handle.events.recv().await.expect("event");
            if let EngineEvent::TurnFinished { outcome, .. } = &event {
                let outcome = outcome.clone();
                events.push(event);
                return outcome;
            }
            events.push(event);
        }
    })
    .await
    .expect("turn finishes");
    handle.session.shutdown().await;
    let logged = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    (events, outcome, logged)
}

#[tokio::test]
async fn a_task_call_and_its_child_session_become_one_completed_subagent() {
    for order in [&[][..], &[("FAKE_CURSOR_SPAWN_FIRST", "1")][..]] {
        let (events, outcome, logged) = subagent_turn(order).await;
        assert_eq!(outcome, TurnOutcome::Done, "{order:?}");
        let init = logged
            .iter()
            .find(|l| l["method"] == "initialize")
            .expect("initialize logged");
        assert_eq!(
            init["params"]["clientCapabilities"]["_meta"]["subagents"],
            serde_json::json!({}),
            "{order:?}"
        );
        let completed: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => match &item.body {
                    TurnItemBody::Subagent {
                        child_session_id, ..
                    } => Some((item.status.clone(), child_session_id.clone())),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(
            completed,
            vec![(TurnItemStatus::Completed, Some("agent-1".to_owned()))],
            "{order:?}: {events:#?}"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, EngineEvent::SubagentUpdate { .. })),
            "{order:?}: {events:#?}"
        );
        // The child's reply and tool belong to the subagent, never to the parent timeline.
        let parent_text: String = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            parent_text.contains("parent done"),
            "{order:?}: {parent_text:?}"
        );
        assert!(
            !parent_text.contains("child found"),
            "{order:?}: {parent_text:?}"
        );
        assert!(
            !events.iter().any(|e| matches!(e, EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. }
                if !matches!(item.body, TurnItemBody::Subagent { .. })
                    && serde_json::to_string(&item.body).unwrap_or_default().contains("Read main.rs"))),
            "{order:?}"
        );
    }
}
