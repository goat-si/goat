//! End-to-end integration tests for Pi pre-turn compaction readiness, opt-out respect,
//! unsupported-version latching, and P0-01.8 send-gate enforcement against `goat2-fake-pi`.

mod send_gate_support;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineDriver, InputId, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, Instructions, LaunchSpec, McpEndpoint,
    SEND_REFUSED_MEMORY_WITHDRAWN, SessionSpec, TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_sdk::pi::{PiFactory, PiProfile};
use send_gate_support::{TestGate, received, record_file};
use serde_json::Value;

const MEMORY: &str = "<goat_memory>pi pre-compaction gate fact</goat_memory>";

fn model(instance_id: &str) -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::from(instance_id),
        model: "fake/fake-model".into(),
        options: None,
    }
}

fn settings(instance_id: &str) -> TurnSettings {
    TurnSettings::new(model(instance_id), RuntimeMode::FullAccess)
}

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::classify_input(&EngineDriver::Pi, text, false),
        input_id: InputId::from("input"),
        text: text.into(),
        attachments: vec![],
    }]
}

fn spec_with(
    thread_id: &str,
    instance_id: &str,
    record: &Path,
    args: Vec<String>,
    extra_env: BTreeMap<String, String>,
) -> SessionSpec {
    let mut env = extra_env;
    env.insert(
        "FAKE_PI_RECORD".to_owned(),
        record.to_string_lossy().into_owned(),
    );
    SessionSpec {
        instructions: Some(Instructions {
            append_system_prompt: Some(format!("GOAT instructions\n{MEMORY}")),
            first_message_preamble: None,
        }),
        instance: Some(goat2_engine_api::ProviderTarget {
            instance_id: instance_id.into(),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
                args,
                env,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }),
        ..SessionSpec::new(
            ThreadId::from(thread_id),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from(instance_id),
                model_selection: model(instance_id),
                runtime_mode: RuntimeMode::FullAccess,
                cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "test-token".into(),
            },
        )
    }
}

fn accepted(result: TurnStartResult) -> String {
    match result {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("expected Accepted, got {other:?}"),
    }
}

async fn finish_turn(handle: &mut EngineHandle) -> Vec<EngineEvent> {
    let mut events = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(event) = handle.events.recv().await {
            let done = matches!(
                event,
                EngineEvent::TurnFinished { .. } | EngineEvent::Exited { .. }
            );
            events.push(event);
            if done {
                break;
            }
        }
    })
    .await
    .expect("turn should finish within timeout");
    events
}

fn compact_count(record: &Path) -> usize {
    received(record)
        .unwrap_or_default()
        .into_iter()
        .filter(|v| v.get("type").and_then(Value::as_str) == Some("compact"))
        .count()
}

#[tokio::test]
async fn pre_compacts_at_85_percent_and_avoids_stale_usage_loop() {
    let (dir, record) = record_file("pi-precompact-happy");
    let factory = PiFactory::new(PiProfile::Pi).with_cache_dir(dir.path().join("pi-cache"));
    let mut handle = factory
        .start(spec_with(
            "thr-precompact-1",
            "pi-happy",
            &record,
            vec![],
            BTreeMap::new(),
        ))
        .await
        .expect("start Pi");

    // Turn 1: report 900/1000 (90% >= 85%). No pre-compaction before Turn 1.
    let _ = accepted(
        handle
            .session
            .start_turn(input("high-usage"), &settings("pi-happy"))
            .await,
    );
    let events1 = finish_turn(&mut handle).await;
    assert!(matches!(
        events1.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    assert_eq!(compact_count(&record), 0);

    // Turn 2: usage is 90% -> pre-compaction fires once before the prompt, then turn finishes.
    let _ = accepted(
        handle
            .session
            .start_turn(input("hello"), &settings("pi-happy"))
            .await,
    );
    let events2 = finish_turn(&mut handle).await;
    assert!(matches!(
        events2.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    assert_eq!(compact_count(&record), 1);

    // Turn 3: compaction_end dropped tracked usage to 10/1000 -> MUST NOT re-compact.
    let _ = accepted(
        handle
            .session
            .start_turn(input("hello-again"), &settings("pi-happy"))
            .await,
    );
    let events3 = finish_turn(&mut handle).await;
    assert!(matches!(
        events3.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    assert_eq!(compact_count(&record), 1);

    handle.session.shutdown().await;
}

#[tokio::test]
async fn opt_out_env_and_flag_skip_pre_compaction_even_after_child_goat_env_strip() {
    for (name, args, env_pairs) in [
        (
            "pi-optout-env",
            vec![],
            vec![("GOAT_PI_DISABLE_PRE_COMPACTION", "1")],
        ),
        (
            "pi-optout-flag",
            vec!["--no-auto-compact".to_owned()],
            vec![],
        ),
    ] {
        let (dir, record) = record_file(name);
        let factory = PiFactory::new(PiProfile::Pi).with_cache_dir(dir.path().join("pi-cache"));
        let env: BTreeMap<String, String> = env_pairs
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let mut handle = factory
            .start(spec_with(name, name, &record, args, env))
            .await
            .expect("start Pi");

        let _ = accepted(
            handle
                .session
                .start_turn(input("high-usage"), &settings(name))
                .await,
        );
        let _ = finish_turn(&mut handle).await;

        let _ = accepted(
            handle
                .session
                .start_turn(input("hello"), &settings(name))
                .await,
        );
        let _ = finish_turn(&mut handle).await;
        assert_eq!(compact_count(&record), 0, "opt-out {name} must not compact");

        handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn unsupported_compact_latches_per_instance_and_degrades_silently() {
    let (dir1, record1) = record_file("pi-latch-1");
    let (_dir2, record2) = record_file("pi-latch-2");
    let factory = PiFactory::new(PiProfile::Pi).with_cache_dir(dir1.path().join("pi-cache"));
    let mut env = BTreeMap::new();
    env.insert("FAKE_PI_COMPACT_UNSUPPORTED".to_owned(), "1".to_owned());

    // Session 1 on instance "pi-old": Turn 2 attempts compact, receives unsupported, degrades to
    // normal Turn 2, and latches "pi-old".
    let mut h1 = factory
        .start(spec_with(
            "thr-latch-1",
            "pi-old",
            &record1,
            vec![],
            env.clone(),
        ))
        .await
        .expect("start Pi 1");
    let _ = accepted(
        h1.session
            .start_turn(input("high-usage"), &settings("pi-old"))
            .await,
    );
    let _ = finish_turn(&mut h1).await;
    let _ = accepted(
        h1.session
            .start_turn(input("hello"), &settings("pi-old"))
            .await,
    );
    let events = finish_turn(&mut h1).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    assert_eq!(compact_count(&record1), 1);
    h1.session.shutdown().await;

    // Session 2 on the SAME factory & provider_instance_id "pi-old": latch suppresses compact RPC.
    let mut h2 = factory
        .start(spec_with("thr-latch-2", "pi-old", &record2, vec![], env))
        .await
        .expect("start Pi 2");
    let _ = accepted(
        h2.session
            .start_turn(input("high-usage"), &settings("pi-old"))
            .await,
    );
    let _ = finish_turn(&mut h2).await;
    let _ = accepted(
        h2.session
            .start_turn(input("hello"), &settings("pi-old"))
            .await,
    );
    let events2 = finish_turn(&mut h2).await;
    assert!(matches!(
        events2.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    assert_eq!(
        compact_count(&record2),
        0,
        "latched instance must skip compact"
    );
    h2.session.shutdown().await;
}

#[tokio::test]
async fn send_gate_refusal_blocks_pre_compaction_with_zero_bytes_written() {
    let (dir, record) = record_file("pi-precompact-gate");
    let factory = PiFactory::new(PiProfile::Pi).with_cache_dir(dir.path().join("pi-cache"));
    let gate = TestGate::open();
    let mut handle = factory
        .start_gated(
            spec_with("thr-gate-1", "pi-gated", &record, vec![], BTreeMap::new()),
            Some(gate.as_gate()),
        )
        .await
        .expect("start gated Pi");

    let _ = accepted(
        handle
            .session
            .start_turn_gated(
                input("high-usage"),
                &settings("pi-gated"),
                Some(gate.as_gate()),
            )
            .await,
    );
    let _ = finish_turn(&mut handle).await;
    let before_refusal_count = received(&record).unwrap_or_default().len();

    // Withdraw memory gate: Turn 2 must decline immediately without writing compact or prompt.
    gate.set_refuse(true);
    let result = handle
        .session
        .start_turn_gated(
            input("after-withdrawal"),
            &settings("pi-gated"),
            Some(gate.as_gate()),
        )
        .await;
    assert_eq!(
        result,
        TurnStartResult::Declined {
            reason: SEND_REFUSED_MEMORY_WITHDRAWN.into(),
        }
    );
    assert_eq!(compact_count(&record), 0);
    let after = received(&record).unwrap_or_default();
    assert!(
        !after[before_refusal_count..].iter().any(|v| matches!(
            v.get("type").and_then(Value::as_str),
            Some("compact" | "prompt")
        )),
        "neither compact nor prompt may be written after send-gate refusal"
    );

    handle.session.shutdown().await;
}
