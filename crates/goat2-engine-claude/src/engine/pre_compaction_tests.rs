//! End-to-end tests for Claude `precomputeCompactionEnabled` wiring and per-instance failure latch.

use super::*;
use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode};
use goat2_engine_api::{EngineInput, McpEndpoint};

fn make_spec(cwd: &str, instance_id: &str) -> SessionSpec {
    SessionSpec::new(
        ThreadId::from(format!("thr-precompact-{}", util::uuid())),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from(instance_id),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from(instance_id),
                model: "claude-sonnet-4-5".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: cwd.into(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "goat-session-token-0123456789".into(),
        },
    )
}

#[tokio::test]
async fn pre_compaction_flag_rejection_latches_per_instance_and_recovers_turn_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("repo");
    let config_dir = dir.path().join("claude-home");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&config_dir).unwrap();
    let log_file = dir.path().join("invocations.jsonl");
    let fake_cli = dir.path().join("fake-claude-legacy");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys

args = sys.argv[1:]
if "--version" in args:
    sys.stdout.write("2.1.100 (Claude Code)\n")
    sys.stdout.flush()
    sys.exit(0)

settings = {{}}
for i, a in enumerate(args):
    if a == "--settings" and i + 1 < len(args):
        settings = json.loads(args[i + 1])

with open({log_file:?}, "a", encoding="utf-8") as f:
    f.write(json.dumps({{"precompute": settings.get("precomputeCompactionEnabled")}}) + "\n")

if settings.get("precomputeCompactionEnabled") is True:
    sys.stderr.write("Invalid --settings JSON: Unrecognized key(s) in object: 'precomputeCompactionEnabled'\n")
    sys.stderr.flush()
    sys.exit(1)

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    if msg.get("type") == "control_request":
        rid = msg["request_id"]
        sub = msg["request"]["subtype"]
        resp = {{}} if sub == "initialize" else {{"errors": {{}}}}
        sys.stdout.write(json.dumps({{
            "type": "control_response",
            "response": {{"subtype": "success", "request_id": rid, "response": resp}}
        }}) + "\n")
        sys.stdout.flush()
    elif msg.get("type") == "user":
        sys.stdout.write(json.dumps({{
            "type": "assistant",
            "message": {{"id": "msg_1", "content": [{{"type": "text", "text": "recovered ok"}}]}}
        }}) + "\n")
        sys.stdout.write(json.dumps({{
            "type": "result",
            "subtype": "success",
            "is_error": False,
            "result": "recovered ok"
        }}) + "\n")
        sys.stdout.flush()
"#,
        log_file = log_file.to_string_lossy(),
    );
    crate::test_script::write_script(&fake_cli, &script);

    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = fake_cli;
    options.launch.env.push((
        "CLAUDE_CONFIG_DIR".to_owned(),
        config_dir.to_string_lossy().into_owned(),
    ));
    let factory = ClaudeEngineFactory::new(options);

    // Session 1 on "claude-legacy": attempt 1 injects flag -> rejected -> latches off -> attempt 2 succeeds.
    let (session1, mut events1, _) = factory
        .start_claude_session(make_spec(&cwd.to_string_lossy(), "claude-legacy"))
        .await
        .expect("session 1 recovers cleanly after rejection");
    let started = session1
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::from("in-1"),
                text: "hello".into(),
                attachments: Vec::new(),
            }],
            &TurnSettings::new(
                ModelSelection {
                    instance_id: ProviderInstanceId::from("claude-legacy"),
                    model: "claude-sonnet-4-5".into(),
                    options: None,
                },
                RuntimeMode::ApprovalRequired,
            ),
        )
        .await;
    assert!(matches!(started, TurnStartResult::Accepted { .. }));
    let mut saw_exited = false;
    loop {
        match tokio::time::timeout(Duration::from_secs(15), events1.recv()).await {
            Ok(Some(EngineEvent::Exited { .. })) => saw_exited = true,
            Ok(Some(EngineEvent::TurnFinished { outcome, .. })) => {
                assert!(matches!(outcome, TurnOutcome::Done), "{outcome:?}");
                break;
            }
            Ok(Some(_)) => {}
            other => panic!("unexpected event stream state: {other:?}"),
        }
    }
    assert!(
        !saw_exited,
        "speculative pre-compaction rejection must not emit spurious Exited event"
    );
    session1.shutdown().await;

    let lines_after_s1: Vec<Value> = std::fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines_after_s1.len(), 2);
    assert_eq!(lines_after_s1[0]["precompute"], json!(true));
    assert_eq!(lines_after_s1[1]["precompute"], Value::Null);

    // Session 2 on SAME instance: latch already off -> only 1 spawn, never sends flag.
    let (session2, _events2, _) = factory
        .start_claude_session(make_spec(&cwd.to_string_lossy(), "claude-legacy"))
        .await
        .expect("session 2 succeeds without retry");
    session2.shutdown().await;

    let lines_after_s2: Vec<Value> = std::fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines_after_s2.len(), 3);
    assert_eq!(lines_after_s2[2]["precompute"], Value::Null);

    // Session 3 on DIFFERENT instance ("claude-other"): independent latch, tries flag first.
    let (session3, _events3, _) = factory
        .start_claude_session(make_spec(&cwd.to_string_lossy(), "claude-other"))
        .await
        .expect("session 3 on other instance recovers independently");
    session3.shutdown().await;

    let lines_after_s3: Vec<Value> = std::fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines_after_s3.len(), 5);
    assert_eq!(lines_after_s3[3]["precompute"], json!(true));
    assert_eq!(lines_after_s3[4]["precompute"], Value::Null);
}
