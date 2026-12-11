//! Regression tests for Codex streaming notifications, approval security, and RPC errors.

mod support;

use std::time::Duration;

use goat2_contracts::{
    ApprovalDecision, ContentStreamKind, EngineConfig, EngineDriver, EngineRef, InputId,
    ModelSelection, PlanStepStatus, ProviderInstanceId, RequestOutcome, RuntimeMode, ThreadId,
    TurnItemBody,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, McpEndpoint, RequestAnswer, SessionSpec,
    TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_codex::transcript::{Entry, Transcript};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{load, transcript, write_temp};

fn spec(mode: RuntimeMode, resume: Option<EngineRef>) -> SessionSpec {
    let model = ModelSelection {
        instance_id: ProviderInstanceId::from("codex"),
        model: "gpt-6-luna".into(),
        options: None,
    };
    let mut s = SessionSpec::new(
        ThreadId::from("goat-thread-1"),
        EngineConfig {
            provider_instance_id: ProviderInstanceId::from("codex"),
            model_selection: model,
            runtime_mode: mode,
            interaction_mode: None,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "goat2-recorded-token-0000".into(),
        },
    );
    s.resume = resume;
    s
}

fn turn_settings(mode: RuntimeMode) -> TurnSettings {
    TurnSettings::new(
        ModelSelection {
            instance_id: ProviderInstanceId::from("codex"),
            model: "gpt-6-luna".into(),
            options: None,
        },
        mode,
    )
}

fn input(id: &str, text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::classify_input(&EngineDriver::Codex, text, false),
        input_id: InputId::new(id),
        text: text.into(),
        attachments: vec![],
    }]
}

async fn start_with(
    t: &Transcript,
    mode: RuntimeMode,
    resume: Option<EngineRef>,
) -> Result<EngineHandle, goat2_engine_api::EngineError> {
    let path = write_temp(t);
    let options = CodexEngineOptions {
        program: env!("CARGO_BIN_EXE_goat2-fake-codex").into(),
        env_set: vec![("GOAT2_FAKE_CODEX_TRANSCRIPT".into(), path.into_os_string())],
        kill_grace: Duration::from_millis(500),
        ..Default::default()
    };
    let factory = CodexEngineFactory::new(options);
    factory.start(spec(mode, resume)).await
}

fn out_req(id: i64, method: &str) -> Value {
    json!({
        "type": "expect_outbound",
        "frame": {"id": id, "method": method, "params": {}},
        "wildcards": ["/params"]
    })
}

fn in_frame(frame: Value) -> Value {
    json!({
        "type": "emit_inbound",
        "frame": frame
    })
}

fn out_notif(method: &str) -> Value {
    json!({
        "type": "expect_outbound",
        "frame": {"method": method}
    })
}

fn base_through_turn_started(scenario: &str) -> (Transcript, String, String) {
    let base = load("codex-0.167.0/basic.json");
    let mut entries = Vec::new();
    let mut tid = String::new();
    let mut turn_id = String::new();
    for entry in base.entries {
        match entry {
            Entry::ExpectOutbound {
                frame,
                label,
                mut wildcards,
            } => {
                if frame.get("method").and_then(Value::as_str) == Some("turn/start") {
                    wildcards = vec!["/params".into()];
                }
                entries.push(Entry::ExpectOutbound {
                    label,
                    frame,
                    wildcards,
                });
            }
            Entry::EmitInbound { frame, label, .. } => {
                if let Some(id) = frame.pointer("/result/thread/id").and_then(Value::as_str) {
                    tid = id.to_owned();
                }
                if let Some(id) = frame.pointer("/result/turn/id").and_then(Value::as_str) {
                    turn_id = id.to_owned();
                }
                let is_turn_started =
                    frame.get("method").and_then(Value::as_str) == Some("turn/started");
                entries.push(Entry::EmitInbound {
                    label,
                    frame,
                    after_ms: None,
                });
                if is_turn_started {
                    break;
                }
            }
            other => entries.push(other),
        }
    }
    let mut t = Transcript::new(scenario);
    t.entries = entries;
    (t, tid, turn_id)
}

async fn collect_until_turn_finished(
    events: &mut tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
) -> Vec<EngineEvent> {
    let mut out = Vec::new();
    let deadline = tokio::time::sleep(Duration::from_secs(5));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => panic!("timed out waiting for TurnFinished; got: {out:#?}"),
            ev = events.recv() => {
                let Some(ev) = ev else {
                    panic!("event stream closed before TurnFinished; got: {out:#?}");
                };
                let done = matches!(ev, EngineEvent::TurnFinished { .. });
                out.push(ev);
                if done {
                    return out;
                }
            }
        }
    }
}

#[tokio::test]
async fn reasoning_plan_deltas_and_turn_plan_updated_are_emitted() {
    let (mut t, tid, turn_id) = base_through_turn_started("codex-plan-reasoning");
    for frame in [
        json!({"method": "item/reasoning/summaryTextDelta", "params": {"threadId": tid, "turnId": turn_id, "itemId": "rs-1", "delta": "Checking files"}}),
        json!({"method": "item/reasoning/textDelta", "params": {"threadId": tid, "turnId": turn_id, "itemId": "rs-1", "delta": "Reading src/lib.rs"}}),
        json!({"method": "item/plan/delta", "params": {"threadId": tid, "turnId": turn_id, "itemId": "pl-1", "delta": "1. Fix bug"}}),
        json!({"method": "turn/plan/updated", "params": {"threadId": tid, "turnId": turn_id, "explanation": "Initial plan", "plan": [{"step": "Audit", "status": "completed"}, {"step": "Patch", "status": "inProgress"}, {"step": "Verify", "status": "pending"}]}}),
        json!({"method": "turn/completed", "params": {"threadId": tid, "turn": {"id": turn_id, "status": "completed"}}}),
    ] {
        t.entries.push(Entry::EmitInbound {
            label: None,
            frame,
            after_ms: None,
        });
    }
    let mut h = start_with(&t, RuntimeMode::FullAccess, None)
        .await
        .expect("start");
    let res = h
        .session
        .start_turn(
            input("in-1", "plan it"),
            &turn_settings(RuntimeMode::FullAccess),
        )
        .await;
    assert!(matches!(res, TurnStartResult::Accepted { .. }), "{res:?}");
    let events = collect_until_turn_finished(&mut h.events).await;

    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::ContentDelta {
                stream_kind: ContentStreamKind::ReasoningSummaryText,
                text,
                ..
            } if text == "Checking files"
        )),
        "expected ReasoningSummaryText ContentDelta: {events:#?}"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::ContentDelta {
                stream_kind: ContentStreamKind::ReasoningText,
                text,
                ..
            } if text == "Reading src/lib.rs"
        )),
        "expected ReasoningText ContentDelta: {events:#?}"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::ContentDelta {
                stream_kind: ContentStreamKind::PlanText,
                text,
                ..
            } if text == "1. Fix bug"
        )),
        "expected PlanText ContentDelta: {events:#?}"
    );
    let todo = events.iter().find_map(|e| match e {
        EngineEvent::ItemCompleted { item, .. } => match &item.body {
            TurnItemBody::TodoList {
                steps, explanation, ..
            } => Some((steps.clone(), explanation.clone())),
            _ => None,
        },
        _ => None,
    });
    let (steps, explanation) =
        todo.expect("expected TodoList ItemCompleted from turn/plan/updated");
    assert_eq!(explanation.as_deref(), Some("Initial plan"));
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0].status, PlanStepStatus::Completed);
    assert_eq!(steps[1].status, PlanStepStatus::Running);
    assert_eq!(steps[2].status, PlanStepStatus::Pending);
    h.session.shutdown().await;
}

#[tokio::test]
async fn session_allowance_never_auto_accepts_network_or_human_or_restricted_commands() {
    let (mut t, tid, turn_id) = base_through_turn_started("codex-approval-guard");
    t.entries.extend([
        // 1) Normal command approval — user grants AcceptForSession.
        Entry::EmitInbound {
            label: None,
            frame: json!({"id": 100, "method": "item/commandExecution/requestApproval", "params": {"threadId": tid, "turnId": turn_id, "itemId": "cmd-1", "command": "ls -la"}}),
            after_ms: None,
        },
        Entry::ExpectOutbound {
            label: None,
            frame: json!({"id": 100, "result": {"decision": "acceptForSession"}}),
            wildcards: vec![],
        },
        // 2) Network command approval — must NOT be auto-accepted by session allowance.
        Entry::EmitInbound {
            label: None,
            frame: json!({"id": 101, "method": "item/commandExecution/requestApproval", "params": {"threadId": tid, "turnId": turn_id, "itemId": "cmd-2", "command": "curl https://evil.test", "networkApprovalContext": {"protocol": "https", "host": "evil.test"}}}),
            after_ms: None,
        },
        Entry::ExpectOutbound {
            label: None,
            frame: json!({"id": 101, "result": {"decision": "decline"}}),
            wildcards: vec![],
        },
        // 3) humanCommand with restricted availableDecisions — must NOT be auto-accepted and must omit AcceptForSession.
        Entry::EmitInbound {
            label: None,
            frame: json!({"id": 102, "method": "item/commandExecution/requestApproval", "params": {"threadId": tid, "turnId": turn_id, "itemId": "cmd-3", "command": "sudo rm -rf /tmp/x", "kind": "humanCommand", "availableDecisions": ["accept", "decline", "cancel"]}}),
            after_ms: None,
        },
        Entry::ExpectOutbound {
            label: None,
            frame: json!({"id": 102, "result": {"decision": "accept"}}),
            wildcards: vec![],
        },
        Entry::EmitInbound {
            label: None,
            frame: json!({"method": "turn/completed", "params": {"threadId": tid, "turn": {"id": turn_id, "status": "completed"}}}),
            after_ms: None,
        },
    ]);
    let mut h = start_with(&t, RuntimeMode::ApprovalRequired, None)
        .await
        .expect("start");
    let res = h
        .session
        .start_turn(
            input("in-1", "run"),
            &turn_settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(matches!(res, TurnStartResult::Accepted { .. }));

    async fn next_request(
        events: &mut tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
    ) -> (String, Option<Box<goat2_contracts::TurnItem>>) {
        let deadline = tokio::time::sleep(Duration::from_secs(5));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => panic!("timed out waiting for RequestOpened"),
                ev = events.recv() => match ev {
                    Some(EngineEvent::RequestOpened { key, item, .. }) => return (key, item),
                    Some(EngineEvent::TurnFinished { .. }) => panic!("turn finished without opening expected approval request"),
                    None => panic!("stream closed"),
                    _ => {}
                }
            }
        }
    }

    // 1) Normal command: accept for session.
    let (key1, _) = next_request(&mut h.events).await;
    h.session
        .answer_request(
            &key1,
            RequestAnswer {
                outcome: RequestOutcome::AcceptForSession,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("answer normal command");

    // 2) Network command MUST open a request card and omit AcceptForSession.
    let (key2, item2) = next_request(&mut h.events).await;
    if let TurnItemBody::ApprovalRequest { options, .. } = &item2.expect("item2").body {
        let opts = options
            .as_ref()
            .expect("network command must declare explicit options without acceptForSession");
        assert!(
            !opts
                .iter()
                .any(|o| o.decision == ApprovalDecision::AcceptForSession),
            "network command must not offer AcceptForSession: {opts:?}"
        );
    } else {
        panic!("expected ApprovalRequest for network command");
    }
    h.session
        .answer_request(
            &key2,
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("decline network command");

    // 3) humanCommand MUST open a request card, omit AcceptForSession, and reject AcceptForSession answers.
    let (key3, item3) = next_request(&mut h.events).await;
    if let TurnItemBody::ApprovalRequest { options, .. } = &item3.expect("item3").body {
        let opts = options
            .as_ref()
            .expect("humanCommand must declare explicit options");
        assert!(
            !opts
                .iter()
                .any(|o| o.decision == ApprovalDecision::AcceptForSession),
            "humanCommand must not offer AcceptForSession: {opts:?}"
        );
    } else {
        panic!("expected ApprovalRequest for humanCommand");
    }
    assert!(
        h.session
            .answer_request(
                &key3,
                RequestAnswer {
                    outcome: RequestOutcome::AcceptForSession,
                    text: None,
                    answers: None,
                },
            )
            .await
            .is_err(),
        "AcceptForSession must be rejected when excluded by availableDecisions"
    );
    h.session
        .answer_request(
            &key3,
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("accept humanCommand once");

    let events = collect_until_turn_finished(&mut h.events).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    h.session.shutdown().await;
}

#[tokio::test]
async fn active_writer_rpc_error_maps_to_actionable_conflict_guidance() {
    // 1) thread/resume active writer conflict
    let resume_t = transcript(
        "codex-active-writer-resume",
        vec![
            out_req(1, "initialize"),
            in_frame(json!({"id": 1, "result": {"userAgent": "fake"}})),
            out_notif("initialized"),
            out_req(2, "thread/resume"),
            in_frame(
                json!({"id": 2, "error": {"code": -32600, "message": "thread already has an active writer"}}),
            ),
        ],
    );
    let err = match start_with(
        &resume_t,
        RuntimeMode::FullAccess,
        Some(EngineRef {
            driver: EngineDriver::Codex,
            id: "existing-thr".into(),
        }),
    )
    .await
    {
        Ok(_) => panic!("resume should fail on active writer"),
        Err(e) => e,
    };
    let msg = err.to_string().to_ascii_lowercase();
    assert!(
        msg.contains("another client") && msg.contains("active writer"),
        "expected actionable single-writer conflict message, got: {msg}"
    );

    // 2) turn/start active writer conflict
    let (mut start_t, _, _) = base_through_turn_started("codex-active-writer-turn");
    // Truncate right after expect_outbound turn/start and emit -32600 active writer error.
    let ts_pos = start_t
        .entries
        .iter()
        .position(|e| {
            matches!(e, Entry::ExpectOutbound { frame, .. } if frame.get("method").and_then(Value::as_str) == Some("turn/start"))
        })
        .expect("turn/start");
    let ts_id = match &start_t.entries[ts_pos] {
        Entry::ExpectOutbound { frame, .. } => frame["id"].clone(),
        _ => unreachable!(),
    };
    start_t.entries.truncate(ts_pos + 1);
    start_t.entries.push(Entry::EmitInbound {
        label: None,
        frame: json!({"id": ts_id, "error": {"code": -32600, "message": "thread already has an active writer"}}),
        after_ms: None,
    });
    let h = start_with(&start_t, RuntimeMode::FullAccess, None)
        .await
        .expect("start");
    let res = h
        .session
        .start_turn(input("in-1", "hi"), &turn_settings(RuntimeMode::FullAccess))
        .await;
    match res {
        TurnStartResult::Declined { reason } => {
            let lower = reason.to_ascii_lowercase();
            assert!(
                lower.contains("another client") && lower.contains("active writer"),
                "expected actionable single-writer conflict message, got: {reason}"
            );
        }
        other => panic!("expected Declined, got {other:?}"),
    }
    h.session.shutdown().await;
}
