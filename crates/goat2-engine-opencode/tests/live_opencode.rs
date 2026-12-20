//! Live check against a real `opencode` on PATH (ignored by default; needs network for the turn).
//!
//! `cargo test -p goat2-engine-opencode --test live_opencode -- --ignored --nocapture` with
//! `GOAT2_OPENCODE_LIVE_MODEL=<provider/model>` (a model the installed OpenCode can run) and, for
//! another install (an OpenCode 2.x), `GOAT2_OPENCODE_LIVE_BINARY=<path>`. OpenCode
//! keeps its data in scratch XDG folders the test makes and removes, never the person's own.

use std::collections::BTreeMap;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode, ServerProviderState, ThreadId,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineInput, EngineInputKind, LaunchSpec, McpEndpoint,
    ProbeOptions, ProviderTarget, SessionSpec, TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_opencode::OpencodeFactory;

fn scratch_launch(root: &std::path::Path) -> LaunchSpec {
    let mut env = BTreeMap::new();
    for (name, folder) in [
        ("XDG_DATA_HOME", "data"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_CACHE_HOME", "cache"),
    ] {
        let path = root.join(folder);
        std::fs::create_dir_all(&path).unwrap();
        env.insert(name.to_owned(), path.to_string_lossy().into_owned());
    }
    LaunchSpec {
        binary: std::env::var_os("GOAT2_OPENCODE_LIVE_BINARY").map(Into::into),
        args: Vec::new(),
        env,
    }
}

fn target(launch: LaunchSpec) -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::from("opencode"),
        launch: Some(launch),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

#[tokio::test]
#[ignore = "needs a real opencode on PATH and GOAT2_OPENCODE_LIVE_MODEL"]
async fn live_probe_and_one_turn() {
    let model = std::env::var("GOAT2_OPENCODE_LIVE_MODEL").expect("GOAT2_OPENCODE_LIVE_MODEL");
    let scratch = tempfile::tempdir().unwrap();
    let workspace = scratch.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();
    let launch = scratch_launch(scratch.path());
    let factory = OpencodeFactory::new();

    let outcome = factory
        .probe_instance_full(&target(launch.clone()), &ProbeOptions::default())
        .await
        .expect("probe");
    println!(
        "probe: installed={} version={:?} status={:?} models={} message={:?}",
        outcome.probe.installed,
        outcome.probe.version,
        outcome.probe.status,
        outcome.probe.models.len(),
        outcome.probe.message
    );
    assert!(outcome.probe.installed);
    assert!(matches!(
        outcome.probe.status,
        ServerProviderState::Ready | ServerProviderState::Warning
    ));

    let selection = ModelSelection {
        instance_id: ProviderInstanceId::from("opencode"),
        model: model.clone(),
        options: None,
    };
    let mut spec = SessionSpec::new(
        ThreadId::from("thr_live"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("opencode"),
            model_selection: selection.clone(),
            runtime_mode: RuntimeMode::FullAccess,
            cwd: workspace.to_string_lossy().into_owned(),
        },
        // No GOAT MCP in this check: an empty URL leaves GOAT's entry out.
        McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
    );
    spec.instance = Some(target(launch));
    let mut handle = factory.start(spec).await.expect("start");
    println!("engine ref: {}", handle.engine_ref.id);
    let group = handle.session.process_group_id();
    println!("server process group: {group:?}");

    let started = handle
        .session
        .start_turn(
            vec![EngineInput {
                kind: EngineInputKind::Prompt,
                input_id: "in_1".into(),
                text: "Reply with exactly the word: pong".into(),
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                attachments: Vec::new(),
            }],
            &TurnSettings::new(selection, RuntimeMode::FullAccess),
        )
        .await;
    println!("start: {started:?}");
    let TurnStartResult::Accepted { turn_id } = started else {
        panic!("turn not accepted: {started:?}");
    };
    let mut text = String::new();
    let mut items = 0;
    let finished = tokio::time::timeout(Duration::from_secs(180), async {
        while let Some(event) = handle.events.recv().await {
            match event {
                EngineEvent::TextDelta { text: delta, .. } => text.push_str(&delta),
                EngineEvent::ItemCompleted { item, .. } => {
                    items += 1;
                    println!("item {} {:?}", item.ordinal, item.status);
                }
                EngineEvent::TokenUsage { usage, .. } => println!("usage: {}", usage.used_tokens),
                EngineEvent::TurnFinished {
                    turn_id: done,
                    outcome,
                } if done == turn_id => {
                    return Some(outcome);
                }
                EngineEvent::Exited { reason } => panic!("exited: {reason}"),
                _ => {}
            }
        }
        None
    })
    .await
    .expect("turn finished in time");
    println!("outcome: {finished:?} items={items} text={text:?}");
    assert_eq!(finished, Some(TurnOutcome::Done));
    assert!(items > 0);
    assert!(text.to_lowercase().contains("pong"), "{text}");

    handle.session.shutdown().await;
    if let Some(pgid) = group {
        assert!(
            !goat2_engine_sdk::process::group_exists(pgid as u32),
            "the owned server's process group is gone after shutdown"
        );
    }
}
