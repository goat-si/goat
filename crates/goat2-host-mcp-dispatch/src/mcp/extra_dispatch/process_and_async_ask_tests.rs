//! End-to-end host handler tests for universal background processes (`process.run`, `process.read`,
//! `process.list`, `process.stop`) and universal non-blocking async questions
//! (`request.ask { nonBlocking: true }`).

use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, InputMode, LogEvent, RequestId, RequestOutcome, RequestResponseMode, RuntimeMode,
};
// Only the Unix process test reads an input source; on Windows the import was unused (Windows cross-lint).
#[cfg(unix)]
use goat2_contracts::InputSource;
use serde_json::json;

use super::test_support::*;
use super::*;
use crate::McpSurface;
use crate::api::AskKind;

async fn wait_for_log_event<F>(host: &Host, tid: &ThreadId, mut pred: F) -> LogEvent
where
    F: FnMut(&LogEvent) -> bool,
{
    let start = Instant::now();
    loop {
        if let Ok(lines) = host.store().read_after(tid, 0) {
            for line in lines {
                if pred(&line.event) {
                    return line.event;
                }
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for expected log event on thread {tid}"
        );
        // discipline-allow: test-fixed-sleep bounded poll interval inside wait_for_log_event (10s deadline)
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn process_run_fast_inline_wait_redacts_secrets_and_suppresses_duplicate_wake() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (tid, caller) =
        start_thread_with_mode(&host, &_codex, "proc-fast", &cwd, RuntimeMode::FullAccess).await;

    let res = handle_host(
        &host,
        &caller,
        "process.run",
        json!({
            "command": "printf 'ok key=sk-proj-ABCDEFGHIJKLMNOP1234\\n'",
            "label": "Fast redacted command",
            "waitMs": 5000,
            "clientRequestId": "fast-1"
        }),
    )
    .await
    .expect("handled");

    let value = match res {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected Ok, got {other:?}"),
    };
    let proc = &value["process"];
    assert_eq!(proc["status"], "completed");
    assert_eq!(proc["exitCode"], 0);
    let output = proc["output"].as_str().unwrap_or_default();
    assert!(output.contains("ok key="), "unexpected output: {output}");
    assert!(
        !output.contains("sk-proj-ABCDEFGHIJKLMNOP1234"),
        "secret must be redacted: {output}"
    );

    // Retry with same clientRequestId must return the exact same processId (idempotent).
    let retry = handle_host(
        &host,
        &caller,
        "process.run",
        json!({
            "command": "printf 'should-not-run\\n'",
            "label": "Retry",
            "clientRequestId": "fast-1"
        }),
    )
    .await
    .expect("handled");
    let retry_val = match retry {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected Ok on retry, got {other:?}"),
    };
    assert_eq!(retry_val["process"]["processId"], proc["processId"]);

    // Give any stray wake a moment, then assert no duplicate completion wake was enqueued.
    // discipline-allow: test-fixed-sleep negative assertion window verifying no stray wake arrives after inline return
    tokio::time::sleep(Duration::from_millis(120)).await;
    let lines = host.store().read_after(&tid, 0).unwrap();
    let wake_key = format!("bgproc:{}:done", proc["processId"].as_str().unwrap());
    assert!(
        !lines.iter().any(|l| matches!(
            &l.event,
            LogEvent::InputAccepted(i) if i.client_request_id == wake_key
        )),
        "inline-completed process must not emit a duplicate wake"
    );

    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn process_run_async_completion_wakes_thread_and_scrubs_host_env() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (tid, caller) =
        start_thread_with_mode(&host, &_codex, "proc-async", &cwd, RuntimeMode::FullAccess).await;
    let gate_file = tmp.path().join("release.gate");
    let ready_file = tmp.path().join("started.ready");

    let cmd = format!(
        "touch '{}'; while [ ! -f '{}' ]; do sleep 0.05; done; printf 'done token=[%s]\\n' \"$GOAT2_HOST_TOKEN\"",
        ready_file.display(),
        gate_file.display()
    );
    let res = handle_host(
        &host,
        &caller,
        "process.run",
        json!({
            "command": cmd,
            "label": "Async gated job",
            "waitMs": 0,
            "clientRequestId": "async-wake-1"
        }),
    )
    .await
    .expect("handled");
    let value = match res {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected Ok, got {other:?}"),
    };
    let pid = value["process"]["processId"].as_str().unwrap().to_owned();
    assert_eq!(value["process"]["status"], "running");

    // Wait until the child proves startup (never assume fixed sleep).
    let start = Instant::now();
    while !ready_file.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "child never started"
        );
        // discipline-allow: test-fixed-sleep bounded poll interval waiting for child startup marker file (10s deadline)
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Active process appears on process.list and on the overlaid ThreadCard.
    let card = host.with_fence(host.store().card(&tid).unwrap());
    let active = card.active_background_processes.unwrap_or_default();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].process_id, pid);
    assert_eq!(active[0].label, "Async gated job");

    // Release child so it exits cleanly and wakes the owning thread.
    std::fs::write(&gate_file, "go").unwrap();
    let wake_key = format!("bgproc:{pid}:done");
    let ev = wait_for_log_event(
        &host,
        &tid,
        |e| matches!(e, LogEvent::InputAccepted(i) if i.client_request_id == wake_key),
    )
    .await;
    match ev {
        LogEvent::InputAccepted(input) => {
            assert_eq!(input.from, InputSource::System);
            assert!(
                input
                    .text
                    .contains("[Background process completed] Async gated job")
            );
            assert!(
                input.text.contains("done token=[]"),
                "host token must be scrubbed: {}",
                input.text
            );
        }
        other => panic!("unexpected event {other:?}"),
    }

    // After completion, active_background_processes clears.
    let card_after = host.with_fence(host.store().card(&tid).unwrap());
    assert!(card_after.active_background_processes.is_none());

    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn process_monitor_emits_matching_events_and_stop_cleans_up() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (tid, caller) =
        start_thread_with_mode(&host, &_codex, "proc-mon", &cwd, RuntimeMode::FullAccess).await;

    let cmd = "printf 'ignore me\\n'; printf 'DEPLOY_READY v1\\n'; sleep 60";
    let res = handle_host(
        &host,
        &caller,
        "process.run",
        json!({
            "command": cmd,
            "label": "Deploy watcher",
            "mode": "monitor",
            "matchPattern": "DEPLOY_READY",
            "clientRequestId": "mon-1"
        }),
    )
    .await
    .expect("handled");
    let pid = match res {
        SurfaceResult::Ok { value, .. } => {
            value["process"]["processId"].as_str().unwrap().to_owned()
        }
        other => panic!("expected Ok, got {other:?}"),
    };

    let ev_key = format!("bgproc:{pid}:ev:1");
    let ev = wait_for_log_event(
        &host,
        &tid,
        |e| matches!(e, LogEvent::InputAccepted(i) if i.client_request_id == ev_key),
    )
    .await;
    match ev {
        LogEvent::InputAccepted(input) => {
            assert!(input.text.contains("DEPLOY_READY v1"));
            assert!(!input.text.contains("ignore me"));
        }
        other => panic!("unexpected {other:?}"),
    }

    // Explicitly stop the long-running monitor and assert clean termination.
    let stop_res = handle_host(
        &host,
        &caller,
        "process.stop",
        json!({ "processId": pid, "clientRequestId": "stop-mon-1" }),
    )
    .await
    .expect("handled");
    match stop_res {
        SurfaceResult::Ok { value, .. } => assert_eq!(value["process"]["status"], "stopped"),
        other => panic!("expected Ok on stop, got {other:?}"),
    }
    let card_after = host.with_fence(host.store().card(&tid).unwrap());
    assert!(card_after.active_background_processes.is_none());

    host.shutdown().await;
}

#[tokio::test]
async fn process_run_requires_approval_in_approval_required_mode() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (_tid, caller) = start_thread_with_mode(
        &host,
        &_codex,
        "proc-gate",
        &cwd,
        RuntimeMode::ApprovalRequired,
    )
    .await;

    assert!(is_approval_gated_write_path("process.run"));
    assert!(is_approval_gated_write_path("process.stop"));
    let auth = authorize_extra_write(
        &host,
        &caller,
        "process.run",
        &json!({
            "command": "echo hi",
            "clientRequestId": "gate-1"
        }),
    )
    .await;
    assert!(
        matches!(auth, Err(SurfaceResult::NeedsHuman { .. })),
        "ApprovalRequired mode must gate process.run behind approval, got {auth:?}"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn request_ask_non_blocking_returns_ok_and_steers_active_turn_on_answer() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (tid, caller) =
        start_thread_with_mode(&host, &_codex, "async-ask", &cwd, RuntimeMode::FullAccess).await;
    let surface = McpSurface(host.clone());

    // Approval must reject nonBlocking: true.
    let bad = surface
        .request_ask(
            &caller,
            api::RequestAskArgs {
                kind: AskKind::Approval,
                summary: "Approve deploy?".into(),
                detail: None,
                options: Vec::new(),
                recommended: None,
                questions: Vec::new(),
                expires_at: None,
                non_blocking: Some(true),
                client_request_id: Some("bad-approval".into()),
            },
        )
        .await;
    assert!(
        matches!(bad, SurfaceResult::Error { .. }),
        "approval cannot be non-blocking: {bad:?}"
    );

    // Non-blocking question returns SurfaceResult::Ok and sets response_mode = Async.
    let ok = surface
        .request_ask(
            &caller,
            api::RequestAskArgs {
                kind: AskKind::Question,
                summary: "Which target region?".into(),
                detail: Some("I will keep compiling while you decide.".into()),
                options: Vec::new(),
                recommended: None,
                questions: Vec::new(),
                expires_at: None,
                non_blocking: Some(true),
                client_request_id: Some("async-q-1".into()),
            },
        )
        .await;
    let request_id = match ok {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["nonBlocking"], true);
            assert_eq!(value["state"], "open");
            value["requestId"].as_str().unwrap().to_owned()
        }
        other => panic!("expected SurfaceResult::Ok for nonBlocking ask, got {other:?}"),
    };

    let open = host.store().fold(&tid).unwrap().open_requests;
    let req = open
        .iter()
        .find(|r| r.request_id.as_str() == request_id)
        .expect("open request recorded");
    assert_eq!(req.response_mode, Some(RequestResponseMode::Async));

    // Answering while the turn is still running must inject the answer with InputMode::Steer.
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "resolve-async-q-1".into(),
        client_request_id: "resolve-async-q-1".into(),
        thread_id: tid.clone(),
        request_id: RequestId::new(&request_id),
        outcome: RequestOutcome::Answered,
        text: Some("us-west-2".into()),
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();

    let answer_key = format!("answer:{request_id}");
    let ev = wait_for_log_event(
        &host,
        &tid,
        |e| matches!(e, LogEvent::InputAccepted(i) if i.client_request_id == answer_key),
    )
    .await;
    match ev {
        LogEvent::InputAccepted(input) => {
            assert_eq!(input.mode, InputMode::Steer);
            assert!(input.text.contains("us-west-2"));
        }
        other => panic!("unexpected event: {other:?}"),
    }

    host.shutdown().await;
}
