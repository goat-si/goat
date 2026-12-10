//! Regression tests for #5526 (Codex state volume / stderr diagnostics), #5531 (Codex hook
//! lifecycle & UserPromptSubmit block surfacing), and #5532 (honest empty command output).

use goat2_engine_codex::protocol::server::{Notification, ThreadItem, parse_notification};
use serde_json::json;
// Every test but the protocol one runs a fake codex shell script, so these imports and the helpers below are Unix
// only: on Windows they were unused and Windows cross-lint (-D warnings) refused the file.
#[cfg(unix)]
use {
    goat2_contracts::{
        EngineConfig, EngineDriver, InputId, ModelSelection, NoticeSeverity, ProviderInstanceId,
        RuntimeMode, ServerProviderState, ThreadId, TurnItemBody,
    },
    goat2_engine_api::{
        EngineEvent, EngineFactory, EngineInput, McpEndpoint, SessionSpec, TurnOutcome,
        TurnSettings, TurnStartResult,
    },
    goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions, engine::CodexDiagnostic},
    std::path::PathBuf,
    std::sync::{Arc, Mutex},
    std::time::Duration,
};

#[cfg(unix)]
fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "goat2-codex-diag-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
fn write_executable(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

#[cfg(unix)]
fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "gpt-6-luna".into(),
        options: None,
    }
}

#[cfg(unix)]
fn base_spec(cwd: &std::path::Path) -> SessionSpec {
    SessionSpec::new(
        ThreadId::from("thr-diag-test"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: selection(),
            cwd: cwd.display().to_string(),
            runtime_mode: RuntimeMode::FullAccess,
        },
        McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "test-secret-bearer-token-99999".into(),
        },
    )
}

#[cfg(unix)]
fn text_input(id: &str, text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::classify_input(&EngineDriver::Codex, text, false),
        input_id: InputId::new(id),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

#[test]
fn protocol_decodes_hook_notifications_and_hook_prompt_fragments() {
    let started = parse_notification(
        "hook/started",
        json!({
            "threadId": "t-1",
            "turnId": "turn-1",
            "run": {
                "id": "hook-1",
                "eventName": "userPromptSubmit",
                "status": "running",
                "entries": []
            }
        }),
    );
    assert!(matches!(started, Notification::HookStarted(ref n) if n.thread_id == "t-1"));

    let completed = parse_notification(
        "hook/completed",
        json!({
            "threadId": "t-1",
            "turnId": "turn-1",
            "run": {
                "id": "hook-1",
                "eventName": "userPromptSubmit",
                "status": "blocked",
                "entries": [
                    {"kind": "stop", "text": "start the chat in a work folder"}
                ]
            }
        }),
    );
    match completed {
        Notification::HookCompleted(n) => {
            assert_eq!(n.run.event_name, "userPromptSubmit");
            assert_eq!(n.run.status, "blocked");
            assert_eq!(n.run.entries.len(), 1);
            assert_eq!(n.run.entries[0].text, "start the chat in a work folder");
        }
        other => panic!("expected HookCompleted, got {other:?}"),
    }

    let item: ThreadItem = serde_json::from_value(json!({
        "type": "hookPrompt",
        "id": "hp-1",
        "fragments": [{"hookRunId": "hook-1", "text": "extra hook text"}]
    }))
    .unwrap();
    match item {
        ThreadItem::HookPrompt { id, fragments } => {
            assert_eq!(id, "hp-1");
            assert_eq!(fragments.len(), 1);
            assert_eq!(fragments[0].hook_run_id, "hook-1");
            assert_eq!(fragments[0].text, "extra hook text");
        }
        other => panic!("expected HookPrompt, got {other:?}"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn start_failure_surfaces_classified_sqlite_volume_error_and_diag_id() {
    let root = scratch_dir("start-volume");
    let script = root.join("fake-codex");
    write_executable(
        &script,
        "#!/bin/sh\necho 'Error: failed to initialize sqlite state runtime under /Volumes/LockedSSD_5526/codex-sqlite: failed to initialize state runtime at /Volumes/LockedSSD_5526/codex-sqlite' >&2\nexit 1\n",
    );
    let seen: Arc<Mutex<Vec<CodexDiagnostic>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_sink = Arc::clone(&seen);
    let opts = CodexEngineOptions {
        program: script,
        diagnostics: Some(Arc::new(move |d| {
            seen_sink.lock().unwrap().push(d);
            true
        })),
        ..Default::default()
    };
    let mut spec = base_spec(&root);
    spec.engine.provider_instance_id =
        goat2_contracts::ProviderInstanceId::new("codex-start-vol-test");
    let err = match CodexEngineFactory::new(opts).start(spec).await {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected start failure"),
    };
    let diags = seen.lock().unwrap().clone();
    assert_eq!(diags.len(), 1);
    assert!(
        err.contains("exited during startup"),
        "expected startup exit classification: {err}"
    );
    assert!(
        err.contains("/Volumes/LockedSSD_5526/codex-sqlite"),
        "expected sqlite volume path in reason: {err}"
    );
    assert!(
        err.contains("external volume locked/unmounted")
            || err.contains("external volume locked or unmounted"),
        "expected actionable volume hint: {err}"
    );
    #[cfg(target_os = "macos")]
    assert!(
        err.contains("Removable Volumes / Full Disk Access"),
        "expected macOS permission hint: {err}"
    );
    assert!(
        err.ends_with(&format!("; details: diag {}", diags[0].id)),
        "expected diag id suffix: {err}"
    );
    assert!(
        goat2_engine_codex::state_volume::active_volume_issues()
            .iter()
            .any(|i| i.path == "/Volumes/LockedSSD_5526/codex-sqlite"),
        "expected active volume issue to be recorded for host_status"
    );
    goat2_engine_codex::state_volume::clear_volume_issue("codex-start-vol-test");
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn probe_fails_fast_when_configured_sqlite_home_volume_is_unmounted() {
    let root = scratch_dir("probe-volume");
    let script = root.join("fake-codex");
    // Returns --version cleanly, but would hang if app-server were spawned.
    write_executable(
        &script,
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'codex-cli 0.177.3'; exit 0; fi\nsleep 30\n",
    );
    let opts = CodexEngineOptions {
        program: script,
        env_set: vec![(
            "CODEX_SQLITE_HOME".into(),
            "/Volumes/UnmountedProbeSSD_5526/codex-sqlite".into(),
        )],
        ..Default::default()
    };
    let started = std::time::Instant::now();
    let result = goat2_engine_codex::probe::probe_with(&opts, Duration::from_secs(10)).await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "probe should fail fast instead of hanging"
    );
    assert_eq!(result.status, ServerProviderState::Error);
    let msg = result.message.unwrap_or_default();
    assert!(
        msg.contains("/Volumes/UnmountedProbeSSD_5526/codex-sqlite"),
        "{msg}"
    );
    assert!(msg.contains("locked or unmounted"), "{msg}");
    goat2_engine_codex::state_volume::clear_volume_issue("codex");
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn user_prompt_submit_hook_block_emits_notice_and_fails_turn_with_reason() {
    let root = scratch_dir("hook-block");
    let script = root.join("fake-codex");
    write_executable(
        &script,
        r#"#!/usr/bin/env python3
import json, sys

for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"userAgent": "codex/0.177.3"}}), flush=True)
    elif method == "thread/start":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"thread": {"id": "ct-1", "status": {"type": "idle"}}}}), flush=True)
    elif method == "turn/start":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"turn": {"id": "turn-1", "status": "inProgress"}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "turn/started", "params": {"threadId": "ct-1", "turn": {"id": "turn-1", "status": "inProgress"}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "hook/started", "params": {"threadId": "ct-1", "turnId": "turn-1", "run": {"id": "hk-1", "eventName": "userPromptSubmit", "status": "running", "entries": []}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "hook/completed", "params": {"threadId": "ct-1", "turnId": "turn-1", "run": {"id": "hk-1", "eventName": "userPromptSubmit", "status": "blocked", "entries": [{"kind": "stop", "text": "start the chat in a work folder (token test-secret-bearer-token-99999)"}]}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "ct-1", "turn": {"id": "turn-1", "status": "completed"}}}), flush=True)
    elif rid is not None:
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}), flush=True)
"#,
    );
    let opts = CodexEngineOptions {
        program: script,
        ..Default::default()
    };
    let mut handle = CodexEngineFactory::new(opts)
        .start(base_spec(&root))
        .await
        .expect("start");
    let started = handle
        .session
        .start_turn(
            text_input("u-1", "hello from $HOME"),
            &TurnSettings::new(selection(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );

    let mut notice_msg: Option<String> = None;
    let mut finished_outcome: Option<TurnOutcome> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let Some(event) = tokio::time::timeout(Duration::from_secs(2), handle.events.recv())
            .await
            .ok()
            .flatten()
        else {
            break;
        };
        match event {
            EngineEvent::ItemCompleted { item, .. } => {
                if let TurnItemBody::SystemNotice { message, severity } = item.body {
                    assert_eq!(severity, Some(NoticeSeverity::Warning));
                    notice_msg = Some(message);
                }
            }
            EngineEvent::TurnFinished { outcome, .. } => {
                finished_outcome = Some(outcome);
                break;
            }
            _ => {}
        }
    }

    let notice = notice_msg.expect("expected visible SystemNotice for blocked hook");
    assert!(
        notice.contains("userPromptSubmit") && notice.contains("start the chat in a work folder"),
        "{notice}"
    );
    assert!(
        !notice.contains("test-secret-bearer-token-99999"),
        "bearer token must be redacted from hook notice: {notice}"
    );
    match finished_outcome {
        Some(TurnOutcome::Failed { reason }) => {
            assert!(
                reason.contains("start the chat in a work folder"),
                "{reason}"
            );
            assert!(
                !reason.contains("test-secret-bearer-token-99999"),
                "{reason}"
            );
        }
        other => panic!("hook-blocked empty turn must fail with reason, got {other:?}"),
    }

    let _ = handle.session.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn empty_command_output_in_live_turn_is_empty_string_not_omitted() {
    let root = scratch_dir("empty-cmd");
    let script = root.join("fake-codex");
    write_executable(
        &script,
        r#"#!/usr/bin/env python3
import json, sys

for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"userAgent": "codex/0.177.3"}}), flush=True)
    elif method == "thread/start":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"thread": {"id": "ct-2", "status": {"type": "idle"}}}}), flush=True)
    elif method == "turn/start":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"turn": {"id": "turn-2", "status": "inProgress"}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "turn/started", "params": {"threadId": "ct-2", "turn": {"id": "turn-2", "status": "inProgress"}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "item/completed", "params": {"threadId": "ct-2", "turnId": "turn-2", "item": {"type": "commandExecution", "id": "cmd-1", "command": "mkdir -p /tmp/x && (echo ok > /tmp/x/a) &", "status": "completed", "exitCode": 0, "aggregatedOutput": None}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "ct-2", "turn": {"id": "turn-2", "status": "completed"}}}), flush=True)
    elif rid is not None:
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}), flush=True)
"#,
    );
    let opts = CodexEngineOptions {
        program: script,
        ..Default::default()
    };
    let mut handle = CodexEngineFactory::new(opts)
        .start(base_spec(&root))
        .await
        .expect("start");
    let started = handle
        .session
        .start_turn(
            text_input("u-1", "run bg"),
            &TurnSettings::new(selection(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );

    let mut cmd_item = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let Some(event) = tokio::time::timeout(Duration::from_secs(2), handle.events.recv())
            .await
            .ok()
            .flatten()
        else {
            break;
        };
        match event {
            EngineEvent::ItemCompleted { item, .. } => {
                if matches!(item.body, TurnItemBody::CommandExecution { .. }) {
                    cmd_item = Some(item.body);
                }
            }
            EngineEvent::TurnFinished { .. } => break,
            _ => {}
        }
    }
    match cmd_item {
        Some(TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        }) => {
            assert_eq!(output.as_deref(), Some(""));
            assert_eq!(output_omitted, None);
        }
        other => panic!("expected CommandExecution, got {other:?}"),
    }
    let _ = handle.session.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn early_turnless_hook_completed_is_buffered_and_blocks_turn() {
    let root = scratch_dir("hook-early-null-turn");
    let script = root.join("fake-codex");
    write_executable(
        &script,
        r#"#!/usr/bin/env python3
import json, sys

for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"userAgent": "codex/0.177.3"}}), flush=True)
    elif method == "thread/start":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"thread": {"id": "ct-3", "status": {"type": "idle"}}}}), flush=True)
    elif method == "turn/start":
        # Send turnId: null hook/completed BEFORE the turn/start response arrives.
        print(json.dumps({
            "jsonrpc": "2.0",
            "method": "hook/completed",
            "params": {
                "threadId": "ct-3",
                "turnId": None,
                "run": {
                    "id": "userPromptSubmit:0:/hooks/guard.sh",
                    "eventName": "userPromptSubmit",
                    "status": "blocked",
                    "entries": [{"kind": "stop", "text": "Early $HOME hook block"}]
                }
            }
        }), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"turn": {"id": "turn-3", "status": "inProgress"}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "turn/started", "params": {"threadId": "ct-3", "turn": {"id": "turn-3", "status": "inProgress"}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "ct-3", "turn": {"id": "turn-3", "status": "completed"}}}), flush=True)
    elif rid is not None:
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}), flush=True)
"#,
    );
    let opts = CodexEngineOptions {
        program: script,
        ..Default::default()
    };
    let mut handle = CodexEngineFactory::new(opts)
        .start(base_spec(&root))
        .await
        .expect("start");
    let started = handle
        .session
        .start_turn(
            text_input("u-1", "hello"),
            &TurnSettings::new(selection(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let mut notices = Vec::new();
    let mut outcome = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let Some(event) = tokio::time::timeout(Duration::from_secs(2), handle.events.recv())
            .await
            .ok()
            .flatten()
        else {
            break;
        };
        match event {
            EngineEvent::ItemCompleted { item, .. } => {
                if let TurnItemBody::SystemNotice { message, .. } = item.body {
                    notices.push(message);
                }
            }
            EngineEvent::TurnFinished { outcome: o, .. } => {
                outcome = Some(o);
                break;
            }
            _ => {}
        }
    }
    assert!(
        notices.iter().any(|m| m.contains("Early $HOME hook block")),
        "expected buffered early hook notice, got {notices:?}"
    );
    match outcome {
        Some(TurnOutcome::Failed { reason }) => {
            assert!(reason.contains("Early $HOME hook block"), "{reason}");
        }
        other => panic!("expected TurnOutcome::Failed, got {other:?}"),
    }
    let _ = handle.session.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn streamed_command_output_with_empty_aggregated_output_stays_omitted() {
    let root = scratch_dir("streamed-empty-agg");
    let script = root.join("fake-codex");
    write_executable(
        &script,
        r#"#!/usr/bin/env python3
import json, sys

for raw in sys.stdin:
    msg = json.loads(raw)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"userAgent": "codex/0.177.3"}}), flush=True)
    elif method == "thread/start":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"thread": {"id": "ct-4", "status": {"type": "idle"}}}}), flush=True)
    elif method == "turn/start":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"turn": {"id": "turn-4", "status": "inProgress"}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "turn/started", "params": {"threadId": "ct-4", "turn": {"id": "turn-4", "status": "inProgress"}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "item/commandExecution/outputDelta", "params": {"threadId": "ct-4", "turnId": "turn-4", "itemId": "cmd-stream", "delta": "streamed line\n"}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "item/completed", "params": {"threadId": "ct-4", "turnId": "turn-4", "item": {"type": "commandExecution", "id": "cmd-stream", "command": "echo streamed", "status": "completed", "exitCode": 0, "aggregatedOutput": ""}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "ct-4", "turn": {"id": "turn-4", "status": "completed"}}}), flush=True)
    elif rid is not None:
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}), flush=True)
"#,
    );
    let opts = CodexEngineOptions {
        program: script,
        ..Default::default()
    };
    let mut handle = CodexEngineFactory::new(opts)
        .start(base_spec(&root))
        .await
        .expect("start");
    let started = handle
        .session
        .start_turn(
            text_input("u-1", "run cmd"),
            &TurnSettings::new(selection(), RuntimeMode::FullAccess),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let mut cmd_item = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let Some(event) = tokio::time::timeout(Duration::from_secs(2), handle.events.recv())
            .await
            .ok()
            .flatten()
        else {
            break;
        };
        match event {
            EngineEvent::ItemCompleted { item, .. } => {
                if matches!(item.body, TurnItemBody::CommandExecution { .. }) {
                    cmd_item = Some(item.body);
                }
            }
            EngineEvent::TurnFinished { .. } => break,
            _ => {}
        }
    }
    match cmd_item {
        Some(TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        }) => {
            assert_eq!(output, None);
            assert_eq!(output_omitted, Some(true));
        }
        other => panic!("expected CommandExecution, got {other:?}"),
    }
    let _ = handle.session.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}
