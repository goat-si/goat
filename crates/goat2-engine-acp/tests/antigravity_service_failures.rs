//! Failures of Google's service that are not the account's quota, through a whole turn against the
//! offline ACP mock: what the person reads, what the host hears about the account, and whether the
//! process stays.
use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
use goat2_engine_acp::agents::antigravity::Antigravity;
use goat2_engine_acp::{AcpEngineFactory, McpBridgeCommand};
use goat2_engine_api::{
    AccountErrorCode, EngineEvent, EngineFactory, EngineInput, LaunchSpec, McpEndpoint,
    ProviderTarget, SessionSpec, TurnOutcome, TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

struct Failed {
    reason: String,
    usage_limited: bool,
    account_codes: Vec<(Option<AccountErrorCode>, Option<u16>)>,
    restarted: bool,
}

/// Runs one turn whose prompt fails with `error`.
async fn failed_turn(error: Value) -> Failed {
    failed_turn_of(&[json!({"error": error})]).await
}

/// Runs one turn whose prompt plays `steps`, and which fails.
async fn failed_turn_of(steps: &[Value]) -> Failed {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("script.jsonl");
    let lines: Vec<String> = steps.iter().map(Value::to_string).collect();
    std::fs::write(&script, lines.join("\n")).unwrap();
    let selection = ModelSelection {
        instance_id: "agent".into(),
        model: "gemini-test-low".into(),
        options: None,
    };
    let spec = SessionSpec {
        instance: Some(ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("test"),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-acp-mock-agent").into()),
                args: vec![],
                env: BTreeMap::from([
                    ("GOAT_ACP_ANTIGRAVITY".into(), "1".into()),
                    ("GOAT_ACP_SCRIPT".into(), script.display().to_string()),
                ]),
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
                provider_instance_id: "agent".into(),
                model_selection: selection.clone(),
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "fake".into(),
            },
        )
    };
    let factory = AcpEngineFactory::new(Arc::new(Antigravity::default())).with_mcp_bridge(
        McpBridgeCommand::new("/goat2-test/bin/goat2-acp-mcp-bridge", Vec::<String>::new()),
    );
    let mut handle = factory.start(spec).await.expect("start");
    let input = vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: "i".into(),
        text: "go".into(),
        attachments: vec![],
    }];
    let settings = TurnSettings::new(selection, RuntimeMode::FullAccess);
    let started = handle.session.start_turn(input, &settings).await;
    assert!(matches!(started, TurnStartResult::Accepted { .. }));
    let mut seen = Failed {
        reason: String::new(),
        usage_limited: false,
        account_codes: Vec::new(),
        restarted: false,
    };
    loop {
        let event = tokio::time::timeout(Duration::from_secs(30), handle.events.recv())
            .await
            .expect("the turn ends")
            .expect("events");
        match event {
            EngineEvent::UsageLimited { .. } => seen.usage_limited = true,
            EngineEvent::AccountSignal { signal } => {
                seen.account_codes.push((signal.code, signal.http_status));
            }
            EngineEvent::TurnFinished { outcome, .. } => {
                let TurnOutcome::Failed { reason } = outcome else {
                    panic!("{outcome:?}");
                };
                seen.reason = reason;
                break;
            }
            _ => {}
        }
    }
    // A restart is marked before the turn's end is sent.
    seen.restarted = handle.session.is_exited();
    handle.session.shutdown().await;
    seen
}

#[tokio::test]
async fn a_full_model_neither_uses_up_nor_pauses_the_account() {
    let failed = failed_turn(json!({
        "code": -32603,
        "message": "RESOURCE_EXHAUSTED (code 429): No capacity available for model gemini-test-low on the server",
        "data": {"error": {"code": 429, "status": "RESOURCE_EXHAUSTED", "details": [
            {"@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "MODEL_CAPACITY_EXHAUSTED"},
            {"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "30s"}
        ]}}
    }))
    .await;
    assert!(!failed.usage_limited, "{}", failed.reason);
    assert_eq!(failed.account_codes, [], "{}", failed.reason);
    assert!(!failed.restarted);
    assert!(
        failed.reason.contains("out of capacity"),
        "{}",
        failed.reason
    );
}

#[tokio::test]
async fn a_refused_model_is_not_retried_and_leaves_the_account_alone() {
    let failed = failed_turn(json!({
        "code": -32603,
        "message": "403 PERMISSION_DENIED: Organization policy constraints/vertexai.allowedModels blocks model gemini-test-low"
    }))
    .await;
    assert!(!failed.usage_limited, "{}", failed.reason);
    assert_eq!(failed.account_codes, [], "{}", failed.reason);
    assert!(!failed.restarted, "a new process is refused the same way");
    assert!(
        failed.reason.contains("refused this model"),
        "{}",
        failed.reason
    );
}

#[tokio::test]
async fn an_untrusted_certificate_is_not_a_dropped_connection() {
    let failed = failed_turn(json!({
        "code": -32603,
        "message": "rpc error: transport is closing: tls: failed to verify certificate: x509: certificate signed by unknown authority"
    }))
    .await;
    assert!(!failed.usage_limited, "{}", failed.reason);
    assert_eq!(failed.account_codes, [], "{}", failed.reason);
    assert!(
        failed.reason.contains("TLS certificate"),
        "{}",
        failed.reason
    );
    assert!(
        !failed.reason.contains("connection dropped"),
        "{}",
        failed.reason
    );
}

#[tokio::test]
async fn the_accounts_own_quota_still_limits_it() {
    let failed = failed_turn(json!({
        "code": -32603,
        "message": "RESOURCE_EXHAUSTED: You have exhausted your capacity on this model. Your quota will reset after 2h.",
        "data": {"error": {"details": [{"reason": "QUOTA_EXHAUSTED"}]}}
    }))
    .await;
    assert!(failed.usage_limited, "{}", failed.reason);
    assert_eq!(
        failed.account_codes,
        [(Some(AccountErrorCode::UsageLimit), None)]
    );
}

/// agy can write the failure as its answer and then end the prompt as if it were done.
#[tokio::test]
async fn a_full_model_written_as_the_answer_fails_the_turn() {
    for error in [
        "Error 429, Message: No capacity available for model x, Status: RESOURCE_EXHAUSTED, Details: []",
        "Error 503, Message: Overloaded., Status: UNAVAILABLE, Details: []",
    ] {
        let text = format!("\n\u{26a0} agent executor error: generating and executing: {error}\n");
        let failed = failed_turn_of(&[
            json!({"update": {"sessionUpdate": "agent_message_chunk", "messageId": "step-1",
                "content": {"type": "text", "text": text}}}),
            json!({"respond": {"stopReason": "end_turn"}}),
        ])
        .await;
        assert!(
            failed.reason.contains("out of capacity"),
            "{}",
            failed.reason
        );
        assert!(!failed.usage_limited, "{error}");
        assert_eq!(failed.account_codes, [], "{error}");
    }
}
