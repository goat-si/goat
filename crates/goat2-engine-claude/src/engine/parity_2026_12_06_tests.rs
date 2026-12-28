use super::*;

/// `#49438` parity + `track_background_commands` bugfix:
/// - active background commands/subagents pin idle cleanup even past 4 hours because closing
///   Claude's process would kill process-bound background work;
/// - `task_updated` with terminal status (`completed`/`failed`/`killed`) or
///   `is_backgrounded: false` clears `background_commands` so idle cleanup is unblocked.
#[test]
fn four_hour_idle_cleanup_protects_live_background_work_and_clears_on_terminal_task_update() {
    assert_eq!(MAX_IDLE_PIN, Duration::from_secs(4 * 60 * 60));

    let inner = Arc::new(tool_redaction_tests::test_inner("goat-tok-123", &[]));
    let session = ClaudeSession {
        inner: Arc::clone(&inner),
    };
    assert!(session.background_tasks_end_with_process());
    assert!(!session.has_pending_background_work());
    assert!(!session.should_defer_idle_cleanup(Duration::from_secs(60), MAX_IDLE_PIN));

    // Background command starts -> pins idle cleanup even beyond 4 hours.
    {
        let mut state = inner.state.lock().unwrap();
        inner.on_system(
            &mut state,
            &json!({
                "type": "system",
                "subtype": "task_started",
                "task_id": "cmd-bg-1",
                "task_type": "local_bash",
                "is_backgrounded": true
            }),
        );
    }
    assert!(session.has_pending_background_work());
    assert!(
        session.should_defer_idle_cleanup(Duration::from_secs(5 * 60 * 60), MAX_IDLE_PIN),
        "process-bound Claude background command must not be killed after 4 hours"
    );

    // Terminal `task_updated` clears the background command (bugfix: previously leaked in set).
    {
        let mut state = inner.state.lock().unwrap();
        inner.on_system(
            &mut state,
            &json!({
                "type": "system",
                "subtype": "task_updated",
                "task_id": "cmd-bg-1",
                "task_type": "local_bash",
                "patch": { "status": "completed" }
            }),
        );
    }
    assert!(
        !session.has_pending_background_work(),
        "terminal task_updated must clear background_commands"
    );
    assert!(!session.should_defer_idle_cleanup(Duration::from_secs(5 * 60 * 60), MAX_IDLE_PIN));

    // Foreground command later backgrounded via `task_updated { is_backgrounded: true }`.
    {
        let mut state = inner.state.lock().unwrap();
        inner.on_system(
            &mut state,
            &json!({
                "type": "system",
                "subtype": "task_started",
                "task_id": "cmd-bg-2",
                "task_type": "local_bash",
                "is_backgrounded": false
            }),
        );
        assert!(!state.background_commands.contains("cmd-bg-2"));
        inner.on_system(
            &mut state,
            &json!({
                "type": "system",
                "subtype": "task_updated",
                "task_id": "cmd-bg-2",
                "task_type": "local_bash",
                "patch": { "is_backgrounded": true }
            }),
        );
    }
    assert!(session.has_pending_background_work());
}

/// Claude `2.1.337` non-chat `control_request` parity: `stop_task`, `rewind_files`,
/// `get_context_usage`, and defensively-gated `set_proactivity_level` (`#74` internal guard).
#[cfg(unix)]
#[tokio::test]
async fn claude_2_1_337_non_chat_control_requests_round_trip_redact_and_gate_unsupported() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-ctrl-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let captured = dir.join("captured.jsonl");
    let fake_cli = dir.join("fake-claude");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys
out = open({captured:?}, "a", encoding="utf-8")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    out.write(line + "\n")
    out.flush()
    frame = json.loads(line)
    if frame.get("type") == "control_request":
        rid = frame["request_id"]
        req = frame["request"]
        sub = req.get("subtype")
        if sub == "stop_task":
            resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{"stopped": True, "task_id": req.get("task_id")}}}}}}
        elif sub == "rewind_files":
            resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{"canRewind": True, "dryRun": req.get("dry_run"), "token": "secret-leak"}}}}}}
        elif sub == "get_context_usage":
            resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{"rawMaxTokens": 200000, "detail": req.get("detail"), "note": "contains goat-ctrl-tok-987654"}}}}}}
        elif sub == "set_proactivity_level":
            if req.get("level") == "unsupported_cli_sim":
                resp = {{"type": "control_response", "response": {{"subtype": "error", "request_id": rid, "error": "Unsupported control request subtype: set_proactivity_level"}}}}
            else:
                resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{"level": req.get("level"), "offer_bypass": req.get("offer_bypass")}}}}}}
        else:
            resp = {{"type": "control_response", "response": {{"subtype": "success", "request_id": rid, "response": {{}}}}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
        captured = captured.to_string_lossy()
    );
    crate::test_script::write_script(&fake_cli, &script);

    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = fake_cli;
    let factory = ClaudeEngineFactory::new(options);

    let spec = SessionSpec::new(
        ThreadId::from("thr-claude-ctrl"),
        goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::from("claudeAgent"),
                model: "claude-sonnet-4-5".into(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
            cwd: dir.to_string_lossy().into_owned(),
        },
        goat2_engine_api::McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "goat-ctrl-tok-987654".into(),
        },
    );

    let (session, _events, _ref) = factory
        .start_claude_session(spec)
        .await
        .expect("start claude session");

    // Empty required ids are rejected locally without touching the wire.
    assert!(session.stop_task("   ").await.is_err());
    assert!(session.rewind_files("", Some(true)).await.is_err());
    assert!(session.set_proactivity_level("", None).await.is_err());

    // 1. stop_task
    let stopped = session.stop_task("task-42").await.expect("stop_task");
    assert_eq!(stopped["stopped"], json!(true));
    assert_eq!(stopped["task_id"], json!("task-42"));

    // 2. rewind_files (with dry_run + response redaction)
    let rewound = session
        .rewind_files("msg-uuid-7", Some(true))
        .await
        .expect("rewind_files");
    assert_eq!(rewound["canRewind"], json!(true));
    assert_eq!(rewound["dryRun"], json!(true));
    assert_eq!(rewound["token"], json!("[REDACTED]"));

    // 3. get_context_usage (with detail + session bearer token redaction)
    let usage = session
        .get_context_usage(Some(protocol::ContextUsageDetail::Full))
        .await
        .expect("get_context_usage");
    assert_eq!(usage["rawMaxTokens"], json!(200000));
    assert_eq!(usage["detail"], json!("full"));
    assert!(
        !usage["note"]
            .as_str()
            .unwrap()
            .contains("goat-ctrl-tok-987654")
    );

    // 4. set_proactivity_level (defensively gated internal CLI extension per #74)
    let pro = session
        .set_proactivity_level("high", Some(false))
        .await
        .expect("set_proactivity_level");
    assert_eq!(pro["level"], json!("high"));
    assert_eq!(pro["offer_bypass"], json!(false));

    // Unsupported CLI rejection maps cleanly to EngineError::Unsupported and keeps session alive!
    let err = session
        .set_proactivity_level("unsupported_cli_sim", None)
        .await
        .unwrap_err();
    assert!(matches!(err, EngineError::Unsupported(_)), "{err:?}");
    assert!(
        !session.is_exited(),
        "unsupported internal control must not tear down the session"
    );

    // Verify exact wire frames sent (zero chat `user` frames injected!).
    let raw = std::fs::read_to_string(&captured).unwrap();
    let frames: Vec<Value> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        frames.iter().all(|f| f["type"] != "user"),
        "non-chat control requests must never inject user chat frames"
    );
    assert!(
        frames
            .iter()
            .any(|f| f["request"] == json!({"subtype": "stop_task", "task_id": "task-42"}))
    );
    assert!(frames.iter().any(|f| f["request"]
        == json!({"subtype": "rewind_files", "user_message_id": "msg-uuid-7", "dry_run": true})));
    assert!(
        frames
            .iter()
            .any(|f| f["request"] == json!({"subtype": "get_context_usage", "detail": "full"}))
    );
    assert!(frames.iter().any(|f| f["request"]
        == json!({"subtype": "set_proactivity_level", "level": "high", "offer_bypass": false})));

    session.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Round 2 P1: `redact_control_response` must scrub secret-named objects/arrays and
/// secret-bearing map keys (keeping colliding redacted keys apart), while preserving numeric
/// token counts like `rawMaxTokens`.
#[test]
fn redact_control_response_scrubs_secret_containers_and_keys_while_preserving_token_counts() {
    let inner = tool_redaction_tests::test_inner("goat-tok-secret-999", &[]);
    let scrubbed = inner.redact_control_response(json!({
        "rawMaxTokens": 200000,
        "totalTokens": 42000,
        "credentials": { "raw": "plain-secret-inside-object" },
        "authToken": ["plain-secret-inside-array"],
        "token": "plain-secret-string",
        "note goat-tok-secret-999": "v1",
        "note [redacted]": "v_collide",
        "header sk-proj-ABCDEFGHIJKLMNOP1234": "v2",
        "nested": {
            "note": "session goat-tok-secret-999"
        }
    }));
    assert_eq!(scrubbed["rawMaxTokens"], json!(200000));
    assert_eq!(scrubbed["totalTokens"], json!(42000));
    assert_eq!(scrubbed["credentials"], json!("[REDACTED]"));
    assert_eq!(scrubbed["authToken"], json!("[REDACTED]"));
    assert_eq!(scrubbed["token"], json!("[REDACTED]"));
    let obj = scrubbed.as_object().unwrap();
    assert!(obj.contains_key("note [redacted]"), "{scrubbed}");
    assert!(
        obj.contains_key("note [redacted] 2"),
        "colliding redacted keys must be kept apart via insert_apart: {scrubbed}"
    );
    assert_eq!(obj.get("header [REDACTED]"), Some(&json!("v2")));
    let serialized = scrubbed.to_string();
    assert!(
        !serialized.contains("plain-secret-inside-object"),
        "{serialized}"
    );
    assert!(
        !serialized.contains("plain-secret-inside-array"),
        "{serialized}"
    );
    assert!(!serialized.contains("goat-tok-secret-999"), "{serialized}");
    assert!(
        !serialized.contains("sk-proj-ABCDEFGHIJKLMNOP1234"),
        "{serialized}"
    );
}

#[tokio::test]
async fn claude_mcp_elicitation_bridges_interactively_and_tells_decline_from_cancel() {
    use goat2_engine_api::EngineSession as _;
    let (inner, mut events_rx, mut writer_rx) =
        tool_redaction_tests::setup_can_use_tool_inner(PermissionMode::Default);
    let session = ClaudeSession {
        inner: Arc::new(inner),
    };
    let written = Arc::new(Mutex::new(Vec::<Value>::new()));
    let written_bg = Arc::clone(&written);
    let drain_task = tokio::spawn(async move {
        while let Some(out) = writer_rx.recv().await {
            written_bg
                .lock()
                .unwrap()
                .push(serde_json::from_str(&out.line).expect("valid json frame"));
            if let Some(ack) = out.ack {
                let _ = ack.send(Ok(()));
            }
        }
    });

    // 1. URL elicitation opens as Approval request (NOT auto-declined!).
    session.inner.on_control_request(
        "elicit-url-1",
        &json!({
            "subtype": "elicitation",
            "mode": "url",
            "mcp_server_name": "github",
            "message": "Authorize GitHub access",
            "url": "https://github.com/login/oauth/authorize"
        }),
    );
    let evs = tool_redaction_tests::drain_events(&mut events_rx);
    assert!(
        evs.iter().any(|ev| matches!(
            ev,
            EngineEvent::RequestOpened { key, kind, .. }
                if key == "elicit-url-1" && *kind == RequestKind::Approval
        )),
        "expected RequestOpened Approval for URL elicitation, got {evs:?}"
    );
    tokio::task::yield_now().await;
    assert!(
        written.lock().unwrap().is_empty(),
        "elicitation must wait for user instead of auto-declining"
    );
    session
        .answer_request(
            "elicit-url-1",
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        written.lock().unwrap()[0]["response"]["response"]["action"],
        json!("decline")
    );

    // 2. Form elicitation opens as Question and encodes typed content on Answered.
    session.inner.on_control_request(
            "elicit-form-2",
            &json!({
                "subtype": "elicitation",
                "mode": "form",
                "mcp_server_name": "deploy",
                "message": "Choose target environment",
                "requested_schema": {
                    "type": "object",
                    "properties": {
                        "env": { "type": "string", "title": "Environment", "enum": ["staging", "prod"] },
                        "dryRun": { "type": "boolean", "title": "Dry run" }
                    },
                    "required": ["env"]
                }
            }),
        );
    let evs2 = tool_redaction_tests::drain_events(&mut events_rx);
    assert!(
        evs2.iter().any(|ev| matches!(
            ev,
            EngineEvent::RequestOpened { key, kind, .. }
                if key == "elicit-form-2" && *kind == RequestKind::Question
        )),
        "expected RequestOpened Question for form elicitation, got {evs2:?}"
    );
    let mut answers = serde_json::Map::new();
    answers.insert("env".into(), json!("staging"));
    answers.insert("dryRun".into(), json!("true"));
    session
        .answer_request(
            "elicit-form-2",
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: None,
                answers: Some(answers),
            },
        )
        .await
        .unwrap();
    let frame2 = written.lock().unwrap()[1].clone();
    assert_eq!(frame2["response"]["response"]["action"], json!("accept"));
    assert_eq!(
        frame2["response"]["response"]["content"],
        json!({"env": "staging", "dryRun": true})
    );

    // 3. "No" is a decline and a dismissal is a cancel, for both shapes.
    let mut answered = 2;
    for request in [
        json!({"subtype": "elicitation", "mode": "url", "mcp_server_name": "github",
            "message": "Authorize", "url": "https://github.com/login/oauth/authorize"}),
        json!({"subtype": "elicitation", "mode": "form", "mcp_server_name": "deploy",
            "message": "Choose", "requested_schema": {"type": "object",
                "properties": {"env": {"type": "string", "title": "Environment"}}}}),
    ] {
        for (outcome, action) in [
            (RequestOutcome::Decline, "decline"),
            (RequestOutcome::Cancel, "cancel"),
            (RequestOutcome::Expired, "cancel"),
        ] {
            let key = format!("elicit-{answered}");
            session.inner.on_control_request(&key, &request);
            session
                .answer_request(
                    &key,
                    RequestAnswer {
                        outcome,
                        text: None,
                        answers: None,
                    },
                )
                .await
                .unwrap();
            assert_eq!(
                written.lock().unwrap()[answered]["response"]["response"],
                json!({"action": action}),
                "{request}"
            );
            answered += 1;
        }
    }
    drop(session);
    let _ = drain_task.await;
}

#[cfg(unix)]
#[tokio::test]
async fn claude_session_survives_non_utf8_stdout_line() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!(
        "goat2-claude-nonutf8-{}-{}",
        std::process::id(),
        util::uuid()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        if sub == "initialize":
            # Emit a raw non-UTF-8 byte line before the valid initialize control_response.
            sys.stdout.buffer.write(b"noise \xff\xfe bytes\n")
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
        sys.stdout.buffer.write((json.dumps(resp) + "\n").encode("utf-8"))
        sys.stdout.buffer.flush()
"#;
    std::fs::write(&fake_cli, script).unwrap();
    std::fs::set_permissions(&fake_cli, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut opts = ClaudeEngineOptions::default();
    opts.launch.binary = fake_cli;
    opts.boot_timeout = Duration::from_secs(5);
    opts.mcp_registration_timeout = Duration::from_secs(5);
    let factory = ClaudeEngineFactory::new(opts);
    let spec = SessionSpec::new(
        ThreadId::from("thread-nonutf8"),
        goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("claudeAgent"),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: ProviderInstanceId::from("claudeAgent"),
                model: "claude-sonnet-5-5".into(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            cwd: dir.display().to_string(),
        },
        goat2_engine_api::McpEndpoint {
            url: "http://127.0.0.1:4555/mcp".into(),
            bearer_token: "test-token".into(),
        },
    );
    let started = factory.start(spec).await;
    let err = match started {
        Ok(handle) => {
            handle.session.shutdown().await;
            None
        }
        Err(err) => Some(err),
    };
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        err.is_none(),
        "Claude session must survive a non-UTF-8 byte line on stdout: {err:?}"
    );
}

#[tokio::test]
async fn bounded_stdout_reader_drops_oversized_lines_and_handles_invalid_utf8() {
    let mut payload = Vec::new();
    // 1. Oversized line (> 64 bytes) spanning multiple chunks, terminated by \n.
    payload.extend_from_slice(&[b'x'; 200]);
    payload.push(b'\n');
    // 2. Valid JSON line after oversized line (with CRLF).
    payload.extend_from_slice(b"{\"type\":\"system\",\"ok\":1}\r\n");
    // 3. Valid-length line containing invalid UTF-8 bytes.
    payload.extend_from_slice(b"{\"raw\":\"hi\xff\xfethere\"}\n");
    // 4. Trailing valid line without final newline.
    payload.extend_from_slice(b"{\"type\":\"result\",\"ok\":2}");

    let mut lines = Vec::new();
    let mut oversized = Vec::new();
    read_bounded_lines(
        std::io::Cursor::new(payload),
        64,
        |line| lines.push(line.to_owned()),
        |dropped| oversized.push(dropped),
    )
    .await
    .unwrap();

    assert_eq!(oversized, vec![200]);
    assert_eq!(
        lines,
        vec![
            "{\"type\":\"system\",\"ok\":1}",
            "{\"raw\":\"hi\u{FFFD}\u{FFFD}there\"}",
            "{\"type\":\"result\",\"ok\":2}",
        ]
    );
}

#[tokio::test]
async fn steer_ack_timeout_clears_stale_steer_and_releases_held_result() {
    let (mut inner, mut events) = tool_redaction_tests::test_inner_with_events("tok", &[]);
    inner.options.steer_ack_timeout = Duration::from_millis(30);
    let inner = Arc::new(inner);
    let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<Outgoing>();
    tokio::spawn(async move {
        while let Some(msg) = writer_rx.recv().await {
            if let Some(ack) = msg.ack {
                let _ = ack.send(Ok(()));
            }
        }
    });
    *inner.writer.lock().unwrap() = Some(writer_tx);
    {
        let mut state = inner.state.lock().unwrap();
        state.lifecycle = Lifecycle::Reported;
        let mut turn = Turn::new("turn-1".into(), None, Some("prompt-1".into()), None);
        turn.confirmed = true;
        turn.prompt_started = true;
        state.turn = Some(turn);
    }
    let session = ClaudeSession {
        inner: Arc::clone(&inner),
    };
    let steer_fut = session.steer(
        "turn-1",
        vec![EngineInput {
            input_id: InputId::new("in-steer"),
            text: "follow up".into(),
            authored_text: None,
            authored_range: None,
            attachments: Vec::new(),
            kind: goat2_engine_api::EngineInputKind::Prompt,
            source_range: None,
            native_skills: None,
        }],
    );
    // While steer waits for ack, Claude returns result for prompt-1 (which gets held because steer is Sent).
    let inner_for_result = Arc::clone(&inner);
    let result_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        let mut state = inner_for_result.state.lock().unwrap();
        inner_for_result.on_result(
            &mut state,
            &json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "user_message_uuids": ["prompt-1"],
                "result": "Done with prompt 1"
            }),
        );
    });
    let res = steer_fut.await;
    result_task.await.unwrap();
    assert!(
        matches!(res, SteerResult::Unknown { .. }),
        "timed-out steer must return Unknown, got {res:?}"
    );
    let mut finished = false;
    while let Ok(ev) = events.try_recv() {
        if matches!(
            ev,
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            }
        ) {
            finished = true;
        }
    }
    assert!(
        finished,
        "timed-out steer must clean up turn.steers and release held_result instead of stalling forever"
    );
}

#[test]
fn late_aborted_streaming_after_steers_settled_finishes_turn() {
    let (inner, mut events) = tool_redaction_tests::test_inner_with_events("tok", &[]);
    {
        let mut state = inner.state.lock().unwrap();
        let mut turn = Turn::new("turn-1".into(), None, Some("prompt-1".into()), None);
        turn.confirmed = true;
        turn.steered = true;
        // All steers already consumed (none outstanding).
        turn.steers.insert(
            "steer-1".into(),
            Steer {
                phase: SteerPhase::Consumed,
                input_ids: vec![InputId::new("in-2")],
                accepted: true,
                completed_sent: true,
            },
        );
        state.turn = Some(turn);
        inner.on_result(
            &mut state,
            &json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "terminal_reason": "aborted_streaming"
            }),
        );
    }
    let mut saw_interrupted = false;
    while let Ok(ev) = events.try_recv() {
        if matches!(
            ev,
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Interrupted,
                ..
            }
        ) {
            saw_interrupted = true;
        }
    }
    assert!(
        saw_interrupted,
        "aborted_streaming after all steers settled must finish turn as Interrupted instead of stalling"
    );
}

#[test]
fn ui_push_and_ui_request_control_subtypes_succeed_without_protocol_error() {
    let inner = Arc::new(tool_redaction_tests::test_inner("goat-tok-ui", &[]));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Outgoing>();
    *inner.writer.lock().unwrap() = Some(tx);
    inner.on_control_request(
        "req-push-1",
        &json!({ "subtype": "ui_push", "kind": "toast", "message": "ok" }),
    );
    inner.on_control_request(
        "req-ui-2",
        &json!({ "subtype": "ui_request", "kind": "dialog", "title": "Confirm" }),
    );
    let push_frame: Value =
        serde_json::from_str(&rx.try_recv().expect("ui_push reply").line).unwrap();
    assert_eq!(push_frame["type"], "control_response");
    assert_eq!(push_frame["response"]["subtype"], "success");
    assert_eq!(push_frame["response"]["request_id"], "req-push-1");

    let req_frame: Value =
        serde_json::from_str(&rx.try_recv().expect("ui_request reply").line).unwrap();
    assert_eq!(req_frame["type"], "control_response");
    assert_eq!(req_frame["response"]["subtype"], "success");
    assert_eq!(req_frame["response"]["request_id"], "req-ui-2");
    assert_eq!(req_frame["response"]["response"]["action"], "decline");
    assert_eq!(
        req_frame["response"]["response"]["error"],
        "ui_request_ineligible"
    );
}

#[test]
fn scheduled_cron_tasks_hold_background_work_and_block_generation_bump() {
    let inner = Arc::new(tool_redaction_tests::test_inner("goat-tok-cron", &[]));
    let session = ClaudeSession {
        inner: Arc::clone(&inner),
    };
    {
        let mut state = inner.state.lock().unwrap();
        inner.on_system(
            &mut state,
            &json!({
                "type": "system",
                "subtype": "task_started",
                "task_id": "cron-job-1",
                "task_type": "cron"
            }),
        );
    }
    assert!(
        session.has_pending_background_work(),
        "active cron task must count as pending background work"
    );
    assert!(
        inner.bump_generation_unless_background().is_none(),
        "active cron task must prevent generation bump"
    );
    {
        let mut state = inner.state.lock().unwrap();
        inner.on_system(
            &mut state,
            &json!({
                "type": "system",
                "subtype": "task_updated",
                "task_id": "cron-job-1",
                "task_type": "cron",
                "patch": { "status": "completed" }
            }),
        );
    }
    assert!(!session.has_pending_background_work());
    assert!(inner.bump_generation_unless_background().is_some());
}

#[test]
fn cross_account_resume_refusal_surfaces_actionable_guidance() {
    let (inner, mut events) = tool_redaction_tests::test_inner_with_events("goat-tok-acct", &[]);
    {
        let mut state = inner.state.lock().unwrap();
        state.turn = Some(Turn::new("turn-acct".into(), None, None, None));
        inner.finish(
            &mut state,
            &json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "result": "Cannot resume session created by a different account. Pass --allow-account-switch to continue."
            }),
        );
    }
    let reason = std::iter::from_fn(|| events.try_recv().ok())
        .find_map(|ev| match ev {
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { reason },
                ..
            } => Some(reason),
            _ => None,
        })
        .expect("TurnFinished::Failed");
    let lower = reason.to_ascii_lowercase();
    assert!(
        lower.contains("another claude account") && lower.contains("new thread"),
        "expected actionable cross-account guidance, got: {reason}"
    );
}

/// Drains the events a finished turn sent: whether an AuthRequired came, and the failure reason.
fn auth_and_failure(events: &mut mpsc::UnboundedReceiver<EngineEvent>) -> (Option<String>, String) {
    let mut auth = None;
    let mut failed = None;
    while let Ok(ev) = events.try_recv() {
        match ev {
            EngineEvent::AuthRequired { message, .. } => auth = Some(message),
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { reason },
                ..
            } => failed = Some(reason),
            _ => {}
        }
    }
    (auth, failed.expect("TurnFinished::Failed"))
}

fn finish_with_result(inner: &Inner, result: &str) {
    let mut state = inner.state.lock().unwrap();
    state.turn = Some(Turn::new("turn-acct".into(), None, None, None));
    inner.finish(
        &mut state,
        &json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "result": result,
        }),
    );
}

/// The Claude CLI refuses a session's login when the machine is signed in to another account
/// (2.1.319: "OAuth 401: ... may be a different account"). The turn asks for sign-in, so the host
/// opens a sign-in request and re-probes the provider, and fails with account-switch guidance.
#[test]
fn different_account_login_refusal_asks_for_sign_in_with_account_guidance() {
    for result in [
        "OAuth 401: the login this session is using was refused. The login saved on this machine was not used because it may be a different account. Sign in again in the app that started this session, or run /login.",
        "Error: the host's token is for a different account than this machine's (claude /logout)",
        "Cannot resume session created by a different account. Pass --allow-account-switch to continue.",
    ] {
        let (inner, mut events) =
            tool_redaction_tests::test_inner_with_events("goat-tok-acct", &[]);
        finish_with_result(&inner, result);
        let (auth, reason) = auth_and_failure(&mut events);
        let auth = auth.unwrap_or_else(|| panic!("no AuthRequired for: {result}"));
        assert_eq!(
            auth, reason,
            "sign-in request and failure carry one message"
        );
        let lower = reason.to_ascii_lowercase();
        assert!(
            lower.contains("another claude account")
                && lower.contains("sign in")
                && lower.contains("new thread"),
            "expected actionable account-switch guidance for {result:?}, got: {reason}"
        );
    }
}

/// An ordinary failure that names an account in passing is not an account switch, even one about
/// another service's token, login or session.
#[test]
fn an_unrelated_error_is_not_an_account_switch() {
    for result in [
        "Tool failed: the account settings file is missing",
        "gh: the token belongs to a different account; log in again for this session",
        "Deploy failed: the session token is for a different account in the cloud console",
    ] {
        let (inner, mut events) =
            tool_redaction_tests::test_inner_with_events("goat-tok-acct", &[]);
        finish_with_result(&inner, result);
        let (auth, reason) = auth_and_failure(&mut events);
        assert!(auth.is_none(), "{result}");
        assert!(
            !reason
                .to_ascii_lowercase()
                .contains("another claude account")
        );
    }
}

fn tool_use_message(message_id: &str, tool_id: &str, command: &str) -> Value {
    json!({
        "type": "assistant",
        "message": {
            "id": message_id,
            "model": "claude-test",
            "content": [{
                "type": "tool_use",
                "id": tool_id,
                "name": "Bash",
                "input": {"command": command, "description": "check"}
            }]
        }
    })
}

fn repeat_notices(
    events: &mut mpsc::UnboundedReceiver<EngineEvent>,
) -> Vec<(String, Option<goat2_contracts::NoticeSeverity>)> {
    let mut notices = Vec::new();
    while let Ok(ev) = events.try_recv() {
        assert!(
            !matches!(ev, EngineEvent::TurnFinished { .. }),
            "a repeated call must never end the turn"
        );
        if let EngineEvent::ItemCompleted { item, .. } = ev
            && let TurnItemBody::SystemNotice { message, severity } = item.body
        {
            notices.push((message, severity));
        }
    }
    notices
}

/// The same tool call with the same input, made again and again in one turn (a stuck loop), gets
/// one warning notice at the 8th call in a row; the turn keeps running (a polling loop may be
/// legitimate). A different call starts a new streak; a repeated frame of one call id counts once.
#[test]
fn eight_identical_tool_calls_in_a_row_raise_one_warning_and_keep_the_turn() {
    let (inner, mut events) = tool_redaction_tests::test_inner_with_events("goat-tok-loop", &[]);
    let mut state = inner.state.lock().unwrap();
    state.turn = Some(Turn::new("turn-loop".into(), None, None, None));
    for n in 1..=7 {
        let message = tool_use_message(&format!("msg-{n}"), &format!("toolu-{n}"), "git status");
        inner.on_assistant(&mut state, &message);
        // The same frame again (a re-sent message) is not another call.
        inner.on_assistant(&mut state, &message);
    }
    assert!(
        repeat_notices(&mut events).is_empty(),
        "no notice before the 8th call"
    );
    inner.on_assistant(
        &mut state,
        &tool_use_message("msg-8", "toolu-8", "git status"),
    );
    let notices = repeat_notices(&mut events);
    assert_eq!(
        notices.len(),
        1,
        "one notice at the 8th identical call: {notices:?}"
    );
    let (message, severity) = &notices[0];
    assert_eq!(*severity, Some(goat2_contracts::NoticeSeverity::Warning));
    assert!(
        message.contains("`Bash`") && message.contains('8'),
        "{message}"
    );
    for n in 9..=12 {
        inner.on_assistant(
            &mut state,
            &tool_use_message(&format!("msg-{n}"), &format!("toolu-{n}"), "git status"),
        );
    }
    assert!(
        repeat_notices(&mut events).is_empty(),
        "one notice per streak"
    );
    inner.on_assistant(
        &mut state,
        &tool_use_message("msg-13", "toolu-13", "git log -1"),
    );
    for n in 14..=20 {
        inner.on_assistant(
            &mut state,
            &tool_use_message(&format!("msg-{n}"), &format!("toolu-{n}"), "git status"),
        );
    }
    assert!(
        repeat_notices(&mut events).is_empty(),
        "a different call reset the streak"
    );
    inner.on_assistant(
        &mut state,
        &tool_use_message("msg-21", "toolu-21", "git status"),
    );
    assert_eq!(
        repeat_notices(&mut events).len(),
        1,
        "a new streak warns again at 8"
    );
    assert!(state.turn.is_some(), "the turn keeps running");
}

#[test]
fn claude_2_1_346_not_text_skips_file_change_patch_and_scrubs_read_summary() {
    // 1. FileChange `create` with `notText` must NOT synthesize a text diff or bogus line counts.
    let body = items::tool_body(
        "Write",
        &json!({"file_path": "/tmp/image.bin", "content": "raw\nlines\nhere"}),
        Some(&json!({
            "type": "create",
            "filePath": "/tmp/image.bin",
            "content": "raw\nlines\nhere",
            "notText": "binary file"
        })),
        false,
    );
    match body {
        TurnItemBody::FileChange {
            patch,
            patch_omitted,
            additions,
            deletions,
            ..
        } => {
            assert_eq!(patch, None, "notText result must not synthesize a patch");
            assert_eq!(patch_omitted, None);
            assert_eq!(
                additions, None,
                "notText result must not count bogus additions"
            );
            assert_eq!(deletions, None);
        }
        other => panic!("expected FileChange, got {other:?}"),
    }

    // 2. DynamicTool `Read` with `notText` surfaces a scrubbed, VT-stripped, bounded tool_summary.
    let (inner, mut events) =
        tool_redaction_tests::test_inner_with_events("goat-secret-tok-77", &[]);
    let mut state = inner.state.lock().unwrap();
    state.turn = Some(Turn::new("turn-not-text".into(), None, None, None));
    inner.on_assistant(
        &mut state,
        &json!({
            "type": "assistant",
            "message": {
                "id": "msg-read-1",
                "content": [{
                    "type": "tool_use",
                    "id": "toolu-read-1",
                    "name": "Read",
                    "input": {"file_path": "/tmp/archive.zip"}
                }]
            }
        }),
    );
    inner.on_user(
        &mut state,
        &json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu-read-1",
                    "content": "cannot read binary"
                }]
            },
            "tool_use_result": {
                "file": {
                    "filePath": "/tmp/archive.zip",
                    "notText": "\u{1b}[31mbinary archive\u{1b}[0m goat-secret-tok-77 sk-proj-ABCDEFGHIJKLMNOP1234"
                }
            }
        }),
    );
    drop(state);

    let mut summary = None;
    while let Ok(ev) = events.try_recv() {
        if let EngineEvent::ItemCompleted { item, .. } = ev
            && let TurnItemBody::DynamicTool { tool_summary, .. } = item.body
        {
            summary = tool_summary;
        }
    }
    let summary = summary.expect("Read with notText should populate tool_summary");
    assert!(summary.starts_with("Not text: "), "{summary}");
    assert!(summary.contains("binary archive"), "{summary}");
    assert!(
        !summary.contains("\u{1b}"),
        "VT escape must be stripped: {summary}"
    );
    assert!(
        !summary.contains("goat-secret-tok-77"),
        "session secret must be scrubbed: {summary}"
    );
    assert!(
        !summary.contains("sk-proj-ABCDEFGHIJKLMNOP1234"),
        "API key must be scrubbed: {summary}"
    );
}

#[test]
fn claude_2_1_346_cache_miss_telemetry_parses_real_nested_and_flat_shapes_and_dedups() {
    let inner = Arc::new(tool_redaction_tests::test_inner("goat-tok-123", &[]));
    let session = ClaudeSession {
        inner: Arc::clone(&inner),
    };
    {
        let mut state = inner.state.lock().unwrap();
        state.turn = Some(Turn::new("turn-cache".into(), None, None, None));

        // 1. Real Claude 2.1.346 stream_event(message_start) nested diagnostics shape.
        let msg_start = json!({
            "type": "stream_event",
            "event": {
                "type": "message_start",
                "message": {
                    "id": "msg_cache_1",
                    "model": "claude-sonnet-4-6",
                    "usage": {
                        "input_tokens": 3,
                        "cache_creation_input_tokens": 11897,
                        "cache_read_input_tokens": 24699,
                        "cache_creation": {
                            "ephemeral_5m_input_tokens": 0,
                            "ephemeral_1h_input_tokens": 11897
                        },
                        "output_tokens": 8
                    },
                    "diagnostics": {
                        "cache_miss_reason": {
                            "type": "messages_changed",
                            "cache_missed_input_tokens": 12220
                        }
                    }
                }
            }
        });
        inner.on_stream_event(&mut state, &msg_start);

        // 2. Subsequent `assistant` snapshot for the SAME message_id must deduplicate (no double count).
        inner.on_assistant(
            &mut state,
            &json!({
                "type": "assistant",
                "message": {
                    "id": "msg_cache_1",
                    "model": "claude-sonnet-4-6",
                    "content": [{"type": "text", "text": "hello"}],
                    "usage": {
                        "input_tokens": 3,
                        "cache_creation_input_tokens": 11897,
                        "cache_read_input_tokens": 24699,
                        "output_tokens": 8
                    },
                    "diagnostics": {
                        "cache_miss_reason": {
                            "type": "messages_changed",
                            "cache_missed_input_tokens": 12220
                        }
                    }
                }
            }),
        );

        // 3. Flat string + camelCase sibling shape on a second message_id, even after message_start
        //    already reported input_tokens > 0 (bypasses track_snapshot_usage early return).
        inner.on_stream_event(
            &mut state,
            &json!({
                "type": "stream_event",
                "event": {
                    "type": "message_start",
                    "message": {
                        "id": "msg_cache_2",
                        "model": "claude-sonnet-4-6",
                        "usage": { "input_tokens": 100, "output_tokens": 5 },
                        "diagnostics": null
                    }
                }
            }),
        );
        inner.on_assistant(
            &mut state,
            &json!({
                "type": "assistant",
                "message": {
                    "id": "msg_cache_2",
                    "model": "claude-sonnet-4-6",
                    "content": [{"type": "text", "text": "world"}],
                    "usage": { "input_tokens": 100, "cache_creation_input_tokens": 500, "output_tokens": 5 },
                    "diagnostics": {
                        "cacheMissReason": "tools_changed",
                        "cacheMissedInputTokens": 450
                    }
                }
            }),
        );

        // 4. `<synthetic>` frames are ignored.
        inner.on_assistant(
            &mut state,
            &json!({
                "type": "assistant",
                "message": {
                    "id": "msg_synth",
                    "model": "<synthetic>",
                    "content": [],
                    "diagnostics": { "cache_miss_reason": { "type": "synthetic" } }
                }
            }),
        );
    }

    let misses = session.cache_miss_telemetry();
    assert_eq!(misses.len(), 2, "{misses:?}");
    assert_eq!(misses[0].message_id.as_deref(), Some("msg_cache_1"));
    assert_eq!(misses[0].reason_type, "messages_changed");
    assert_eq!(misses[0].cache_missed_input_tokens, Some(12220));
    assert_eq!(misses[0].cache_creation_input_tokens, Some(11897));
    assert_eq!(misses[0].cache_read_input_tokens, Some(24699));
    assert_eq!(misses[0].ephemeral_5m_input_tokens, Some(0));
    assert_eq!(misses[0].ephemeral_1h_input_tokens, Some(11897));

    assert_eq!(misses[1].message_id.as_deref(), Some("msg_cache_2"));
    assert_eq!(misses[1].reason_type, "tools_changed");
    assert_eq!(misses[1].cache_missed_input_tokens, Some(450));
}

/// A mode pinned by the launch arguments stays within the thread's mode when a running session
/// takes new settings: nothing changes here, so no new process is asked for.
#[tokio::test]
async fn a_pinned_mode_never_widens_a_running_session() {
    use goat2_engine_api::EngineSession as _;
    let selection = goat2_contracts::ModelSelection {
        instance_id: ProviderInstanceId::from("claudeAgent"),
        model: "claude-sonnet-5-5".into(),
        options: None,
    };
    let (inner, _events, mut written) =
        tool_redaction_tests::setup_can_use_tool_inner(PermissionMode::Default);
    {
        let mut state = inner.state.lock().unwrap();
        state.turn = None;
        state.pinned_mode = Some(PermissionMode::BypassPermissions);
        state.model = CompiledModel::compile(&selection);
    }
    let session = ClaudeSession {
        inner: Arc::new(inner),
    };
    let settings = TurnSettings::new(selection, goat2_contracts::RuntimeMode::ApprovalRequired);
    session.set_config(&settings).await.unwrap();
    session.inner.apply_settings(&settings).await.unwrap();
    assert_eq!(
        session.inner.state.lock().unwrap().permission_mode,
        PermissionMode::Default
    );
    assert!(written.try_recv().is_err(), "nothing was changed");
}
