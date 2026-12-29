//! Regression tests for #5526 (Codex state volume / stderr diagnostics), #5531 (Codex hook
//! lifecycle & UserPromptSubmit block surfacing), and #5532 (honest empty command output).

mod support;

use goat2_contracts::{NoticeSeverity, RuntimeMode, TurnItemBody};
use goat2_engine_api::{EngineEvent, EngineFactory, TurnOutcome};
use goat2_engine_codex::CodexEngineFactory;
use goat2_engine_codex::protocol::server::{Notification, ThreadItem, parse_notification};
use serde_json::{Value, json};
use support::fake::{
    accepted, basic_settings, basic_spec, emit, entries_until, fake_options, is_finished, load,
    method_of, recorded_thread, recorded_turn, synthetic, text_input, turn_completed, until_event,
};

#[cfg(unix)]
use {
    goat2_contracts::{ProviderInstanceId, ServerProviderState},
    goat2_engine_codex::{CodexEngineOptions, engine::CodexDiagnostic},
    std::sync::{Arc, Mutex},
    std::time::Duration,
};

#[cfg(unix)]
fn write_executable(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

async fn run_live_turn(
    scenario: &str,
    early_before_start_reply: Option<Value>,
    turn_events: impl FnOnce(&str, &str) -> Vec<Value>,
) -> Vec<EngineEvent> {
    let base = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&base);
    let turn = recorded_turn(&base);
    let mut entries = entries_until(&base, |e| method_of(e) == Some("turn/started"));
    if let Some(early) = early_before_start_reply {
        let start_pos = entries
            .iter()
            .position(|e| method_of(e) == Some("turn/start"))
            .expect("turn/start");
        entries.insert(start_pos + 1, emit(early));
    }
    entries.extend(turn_events(&thread, &turn).into_iter().map(emit));
    entries.push(turn_completed(&thread, &turn, "completed"));
    let t = synthetic(scenario, entries);
    let mut handle = CodexEngineFactory::new(fake_options(&t))
        .start(basic_spec(RuntimeMode::ApprovalRequired, None))
        .await
        .expect("start");
    accepted(
        handle
            .session
            .start_turn(
                text_input("goat-input-1", "Reply with exactly: GOAT2-OK"),
                &basic_settings(RuntimeMode::ApprovalRequired),
            )
            .await,
    );
    let events = until_event(&mut handle, is_finished).await;
    handle.session.shutdown().await;
    events
}

#[test]
fn protocol_decodes_hook_notifications_and_hook_prompt_fragments() {
    let started = parse_notification(
        "hook/started",
        json!({"threadId": "t-1", "turnId": "turn-1", "run": {"id": "hook-1", "eventName": "userPromptSubmit", "status": "running", "entries": []}}),
    );
    assert!(matches!(started, Notification::HookStarted(ref n) if n.thread_id == "t-1"));

    let completed = parse_notification(
        "hook/completed",
        json!({"threadId": "t-1", "turnId": "turn-1", "run": {"id": "hook-1", "eventName": "userPromptSubmit", "status": "blocked", "entries": [{"kind": "stop", "text": "start the chat in a work folder"}]}}),
    );
    let Notification::HookCompleted(n) = completed else {
        panic!("expected HookCompleted, got {completed:?}");
    };
    assert_eq!(n.run.event_name, "userPromptSubmit");
    assert_eq!(n.run.status, "blocked");
    assert_eq!(n.run.entries[0].text, "start the chat in a work folder");

    let item: ThreadItem = serde_json::from_value(json!({
        "type": "hookPrompt",
        "id": "hp-1",
        "fragments": [{"hookRunId": "hook-1", "text": "extra hook text"}]
    }))
    .unwrap();
    let ThreadItem::HookPrompt { id, fragments } = item else {
        panic!("expected HookPrompt, got {item:?}");
    };
    assert_eq!(
        (
            id.as_str(),
            fragments[0].hook_run_id.as_str(),
            fragments[0].text.as_str()
        ),
        ("hp-1", "hook-1", "extra hook text")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn start_failure_surfaces_classified_sqlite_volume_error_and_diag_id() {
    let root = tempfile::tempdir().unwrap();
    let script = root.path().join("fake-codex");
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
    let mut spec = basic_spec(RuntimeMode::FullAccess, None);
    spec.engine.provider_instance_id = ProviderInstanceId::new("codex-start-vol-test");
    let err = match CodexEngineFactory::new(opts).start(spec).await {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected start failure"),
    };
    let diags = seen.lock().unwrap().clone();
    assert_eq!(diags.len(), 1);
    assert!(err.contains("exited during startup"), "{err}");
    assert!(
        err.contains("/Volumes/LockedSSD_5526/codex-sqlite"),
        "{err}"
    );
    assert!(
        err.contains("external volume locked/unmounted")
            || err.contains("external volume locked or unmounted"),
        "{err}"
    );
    #[cfg(target_os = "macos")]
    assert!(
        err.contains("Removable Volumes / Full Disk Access"),
        "{err}"
    );
    assert!(
        err.ends_with(&format!("; details: diag {}", diags[0].id)),
        "{err}"
    );
    assert!(
        goat2_engine_codex::state_volume::active_volume_issues()
            .iter()
            .any(|i| i.path == "/Volumes/LockedSSD_5526/codex-sqlite")
    );
    goat2_engine_codex::state_volume::clear_volume_issue("codex-start-vol-test");
}

#[cfg(unix)]
#[tokio::test]
async fn probe_fails_fast_when_configured_sqlite_home_volume_is_unmounted() {
    let root = tempfile::tempdir().unwrap();
    let script = root.path().join("fake-codex");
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
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        goat2_engine_codex::probe::probe_with(&opts, Duration::from_secs(10)),
    )
    .await
    .expect("probe should fail fast instead of hanging");
    assert_eq!(result.status, ServerProviderState::Error);
    let msg = result.message.unwrap_or_default();
    assert!(
        msg.contains("/Volumes/UnmountedProbeSSD_5526/codex-sqlite"),
        "{msg}"
    );
    assert!(msg.contains("locked or unmounted"), "{msg}");
    goat2_engine_codex::state_volume::clear_volume_issue("codex");
}

#[tokio::test]
async fn user_prompt_submit_hook_block_emits_notice_and_fails_turn_with_reason() {
    let token = "test-token-0123456789abcdef";
    let events = run_live_turn("hook-block", None, |tid, turn| {
        vec![
            json!({"method": "hook/started", "params": {"threadId": tid, "turnId": turn, "run": {"id": "hk-1", "eventName": "userPromptSubmit", "status": "running", "entries": []}}}),
            json!({"method": "hook/completed", "params": {"threadId": tid, "turnId": turn, "run": {"id": "hk-1", "eventName": "userPromptSubmit", "status": "blocked", "entries": [{"kind": "stop", "text": format!("start the chat in a work folder (token {token})")}]}}}),
        ]
    })
    .await;
    let notice = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::SystemNotice { message, severity } => {
                    assert_eq!(*severity, Some(NoticeSeverity::Warning));
                    Some(message.as_str())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("expected visible SystemNotice for blocked hook");
    assert!(
        notice.contains("userPromptSubmit") && notice.contains("start the chat in a work folder"),
        "{notice}"
    );
    assert!(!notice.contains(token), "bearer token leaked: {notice}");
    match events.last() {
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { reason },
            ..
        }) => {
            assert!(
                reason.contains("start the chat in a work folder"),
                "{reason}"
            );
            assert!(!reason.contains(token), "{reason}");
        }
        other => panic!("hook-blocked empty turn must fail with reason, got {other:?}"),
    }
}

#[tokio::test]
async fn early_turnless_hook_completed_is_buffered_and_blocks_turn() {
    let base = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&base);
    let early = json!({
        "method": "hook/completed",
        "params": {
            "threadId": thread,
            "turnId": null,
            "run": {
                "id": "userPromptSubmit:0:/hooks/guard.sh",
                "eventName": "userPromptSubmit",
                "status": "blocked",
                "entries": [{"kind": "stop", "text": "Early $HOME hook block"}]
            }
        }
    });
    let events = run_live_turn("hook-early-null-turn", Some(early), |_, _| Vec::new()).await;
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::ItemCompleted { item, .. }
            if matches!(&item.body, TurnItemBody::SystemNotice { message, .. } if message.contains("Early $HOME hook block"))
    )));
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason }, .. })
            if reason.contains("Early $HOME hook block")
    ));
}

#[tokio::test]
async fn command_output_empty_vs_streamed_omission_in_live_turns() {
    // 1. Null aggregatedOutput without prior deltas is honest empty string (not omitted).
    let empty_events = run_live_turn("empty-cmd", None, |tid, turn| {
        vec![json!({"method": "item/completed", "params": {"threadId": tid, "turnId": turn, "item": {"type": "commandExecution", "id": "cmd-1", "command": "mkdir -p /tmp/x && (echo ok > /tmp/x/a) &", "status": "completed", "exitCode": 0, "aggregatedOutput": null}}})]
    })
    .await;
    let empty_cmd = empty_events.iter().find_map(|e| match e {
        EngineEvent::ItemCompleted { item, .. }
            if matches!(item.body, TurnItemBody::CommandExecution { .. }) =>
        {
            Some(&item.body)
        }
        _ => None,
    });
    assert!(matches!(
        empty_cmd,
        Some(TurnItemBody::CommandExecution { output: Some(s), output_omitted: None, .. }) if s.is_empty()
    ));

    // 2. Prior outputDelta + empty aggregatedOutput stays omitted so streamed output is not masked.
    let streamed_events = run_live_turn("streamed-empty-agg", None, |tid, turn| {
        vec![
            json!({"method": "item/commandExecution/outputDelta", "params": {"threadId": tid, "turnId": turn, "itemId": "cmd-stream", "delta": "streamed line\n"}}),
            json!({"method": "item/completed", "params": {"threadId": tid, "turnId": turn, "item": {"type": "commandExecution", "id": "cmd-stream", "command": "echo streamed", "status": "completed", "exitCode": 0, "aggregatedOutput": ""}}}),
        ]
    })
    .await;
    let streamed_cmd = streamed_events.iter().find_map(|e| match e {
        EngineEvent::ItemCompleted { item, .. }
            if matches!(item.body, TurnItemBody::CommandExecution { .. }) =>
        {
            Some(&item.body)
        }
        _ => None,
    });
    assert!(matches!(
        streamed_cmd,
        Some(TurnItemBody::CommandExecution {
            output: None,
            output_omitted: Some(true),
            ..
        })
    ));
}
