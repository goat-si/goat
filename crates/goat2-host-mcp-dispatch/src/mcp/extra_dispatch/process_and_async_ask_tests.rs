//! End-to-end host handler tests for universal background processes (`process.run`, `process.read`,
//! `process.list`, `process.stop`) and universal non-blocking async questions
//! (`request.ask { nonBlocking: true }`).

use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, DecisionStatus, HandoffLocation, HandoffTarget, HandoffTargetId,
    HandoffTargetKnown, HandoffTitle, InputMode, ItemId, LogEvent, RequestHandoff, RequestId,
    RequestKind, RequestOpened, RequestOrigin, RequestOutcome, RequestResponseMode, RuntimeMode,
    UserInputOption, UserInputQuestion,
};
// Only the Unix process test reads an input source; on Windows the import was unused (Windows cross-lint).
#[cfg(unix)]
use goat2_contracts::InputSource;
use serde_json::json;

use super::test_support::*;
use super::*;
use crate::McpSurface;
use crate::api::{AskKind, DecisionOption, ErrorCode, HandoffWithdrawArgs};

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

fn sample_questions() -> Vec<UserInputQuestion> {
    vec![UserInputQuestion {
        id: "region".into(),
        header: "Region".into(),
        question: "Which region should we deploy to?".into(),
        options: vec![
            UserInputOption {
                label: "us-west-2 (Recommended)".into(),
                description: "Lowest latency".into(),
                value: None,
                preview: None,
            },
            UserInputOption {
                label: "eu-central-1".into(),
                description: "EU residency".into(),
                value: None,
                preview: None,
            },
        ],
        multi_select: None,
        allow_custom_answer: None,
        initial_answer: None,
        required: None,
    }]
}

#[tokio::test]
async fn handoff_withdraw_closes_agent_question_with_item_id_blocking_and_non_blocking() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (tid, caller) =
        start_thread_with_mode(&host, &_codex, "withdraw-q", &cwd, RuntimeMode::FullAccess).await;
    let surface = McpSurface(host.clone());

    // 1. Blocking agent-opened Question with questions (attaches item_id).
    let blocking_ask = surface
        .request_ask(
            &caller,
            api::RequestAskArgs {
                kind: AskKind::Question,
                summary: "Pick deploy region".into(),
                detail: Some("Blocking multi-choice question.".into()),
                options: Vec::new(),
                recommended: None,
                questions: sample_questions(),
                expires_at: None,
                non_blocking: None,
                client_request_id: Some("blocking-q-1".into()),
            },
        )
        .await;
    let blocking_id = match blocking_ask {
        SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id,
        other => panic!("expected NeedsHuman for blocking question, got {other:?}"),
    };
    let opened = host
        .store()
        .fold(&tid)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.request_id.as_str() == blocking_id)
        .expect("blocking question open");
    assert!(opened.item_id.is_some(), "question must carry item_id");
    assert_eq!(opened.origin, Some(RequestOrigin::Agent));

    let card = host.store().card(&tid).unwrap();
    assert_eq!(
        goat2_host_core::bot::decisions::items_of(&host, &card, None)
            .unwrap()
            .len(),
        1
    );

    let inputs_before = host
        .store()
        .read_after(&tid, 0)
        .unwrap()
        .iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();

    let withdrawn = surface
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: blocking_id.clone(),
            },
        )
        .await;
    match withdrawn {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["handoff"]["handoffId"], blocking_id);
            assert_eq!(value["handoff"]["kind"], "question");
            assert_eq!(value["handoff"]["state"], "cancelled");
            assert_eq!(value["handoff"]["targetPath"], "request.ask");
        }
        other => panic!("expected Ok withdrawing blocking agent question, got {other:?}"),
    }

    assert!(host.store().fold(&tid).unwrap().open_requests.is_empty());
    let card_after = host.store().card(&tid).unwrap();
    assert_eq!(card_after.open_asks, 0);
    assert!(card_after.needs_you.is_none());
    assert!(
        goat2_host_core::bot::decisions::items_of(&host, &card_after, None)
            .unwrap()
            .is_empty()
    );
    let closed = goat2_host_core::bot::decisions::closed(&host, &card_after).unwrap();
    assert!(
        closed
            .iter()
            .any(|item| item.id.ends_with(&format!(":{blocking_id}"))
                && item.status == DecisionStatus::Withdrawn),
        "withdrawn question must appear in closed history as Withdrawn: {closed:?}"
    );
    let lines = host.store().read_after(&tid, 0).unwrap();
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::RequestResolved(r)
            if r.request_id.as_str() == blocking_id && r.outcome == RequestOutcome::Withdrawn
    )));
    let inputs_after = lines
        .iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(
        inputs_before, inputs_after,
        "withdrawing a question must not inject a wake input"
    );

    // Second withdraw returns Conflict (not InvalidRequest).
    let second = surface
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: blocking_id.clone(),
            },
        )
        .await;
    assert!(matches!(
        second,
        SurfaceResult::Error { error } if error.code == ErrorCode::Conflict
    ));

    // 2. Non-blocking agent-opened Question with questions (attaches item_id + response_mode=Async).
    let async_ask = surface
        .request_ask(
            &caller,
            api::RequestAskArgs {
                kind: AskKind::Question,
                summary: "Async deploy region".into(),
                detail: Some("Continuing local build while waiting.".into()),
                options: Vec::new(),
                recommended: None,
                questions: sample_questions(),
                expires_at: None,
                non_blocking: Some(true),
                client_request_id: Some("async-q-items-1".into()),
            },
        )
        .await;
    let async_id = match async_ask {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["nonBlocking"], true);
            assert_eq!(value["state"], "open");
            value["requestId"].as_str().unwrap().to_owned()
        }
        other => panic!("expected Ok for nonBlocking question, got {other:?}"),
    };
    let async_open = host
        .store()
        .fold(&tid)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.request_id.as_str() == async_id)
        .expect("async question open");
    assert!(async_open.item_id.is_some());
    assert_eq!(async_open.response_mode, Some(RequestResponseMode::Async));

    let withdrawn_async = surface
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: async_id.clone(),
            },
        )
        .await;
    match withdrawn_async {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["handoff"]["handoffId"], async_id);
            assert_eq!(value["handoff"]["kind"], "question");
            assert_eq!(value["handoff"]["state"], "cancelled");
        }
        other => panic!("expected Ok withdrawing nonBlocking agent question, got {other:?}"),
    }
    assert!(host.store().fold(&tid).unwrap().open_requests.is_empty());

    // 3. Withdrawing after the user already answered returns Conflict.
    let answered_ask = surface
        .request_ask(
            &caller,
            api::RequestAskArgs {
                kind: AskKind::Question,
                summary: "Answered before withdraw".into(),
                detail: None,
                options: Vec::new(),
                recommended: None,
                questions: sample_questions(),
                expires_at: None,
                non_blocking: Some(true),
                client_request_id: Some("async-q-answered-1".into()),
            },
        )
        .await;
    let answered_id = match answered_ask {
        SurfaceResult::Ok { value, .. } => value["requestId"].as_str().unwrap().to_owned(),
        other => panic!("expected Ok, got {other:?}"),
    };
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "resolve-answered-1".into(),
        client_request_id: "resolve-answered-1".into(),
        thread_id: tid.clone(),
        request_id: RequestId::new(&answered_id),
        outcome: RequestOutcome::Answered,
        text: None,
        answers: Some(
            serde_json::json!({ "region": "us-west-2 (Recommended)" })
                .as_object()
                .unwrap()
                .clone(),
        ),
        option_id: None,
    })
    .await
    .unwrap();
    let late_withdraw = surface
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: answered_id,
            },
        )
        .await;
    assert!(matches!(
        late_withdraw,
        SurfaceResult::Error { error } if error.code == ErrorCode::Conflict
    ));

    host.shutdown().await;
}

#[tokio::test]
async fn handoff_withdraw_rejects_engine_host_and_handoff_requests() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (tid, caller) = start_thread_with_mode(
        &host,
        &_codex,
        "withdraw-guards",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;
    let surface = McpSurface(host.clone());

    let base = |id: &str, kind: RequestKind| RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: RequestId::new(id),
        run_id: None,
        item_id: None,
        kind,
        summary: format!("req {id}"),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    };

    // 1. In-turn engine question (run_id: Some, item_id: Some, origin: None).
    let mut engine_in_turn = base("eng_in_turn", RequestKind::Question);
    engine_in_turn.run_id = Some(caller.run_id.clone());
    engine_in_turn.item_id = Some(ItemId::new("item_eng_1"));

    // 2. Runless engine session question (run_id: None, item_id: Some, origin: None).
    let mut engine_runless = base("eng_runless", RequestKind::Question);
    engine_runless.item_id = Some(ItemId::new("item_eng_2"));

    // 3. Recovered restart message question (resumed_after_restart: Some(true), response_mode: Message).
    let mut restarted = base("eng_restarted", RequestKind::Question);
    restarted.item_id = Some(ItemId::new("item_eng_3"));
    restarted.response_mode = Some(RequestResponseMode::Message);
    restarted.resumed_after_restart = Some(true);

    // 4. Host-opened Engine approval (origin: Some(Engine), run_id: None).
    let mut host_approval = base("host_engine_app", RequestKind::Approval);
    host_approval.origin = Some(RequestOrigin::Engine);

    // 5. Untyped origin: None question (owner ruling I-8: absent origin means engine).
    let untyped_engine = base("eng_untyped", RequestKind::Question);

    // 6. Browser tab handoff (RequestKind::Handoff).
    let mut browser_handoff = base("ho_browser", RequestKind::Handoff);
    browser_handoff.handoff = Some(RequestHandoff {
        target: HandoffTarget::Known(HandoffTargetKnown::Browser {
            tab_id: HandoffTargetId::parse("tab-1").unwrap(),
        }),
        title: HandoffTitle::parse("Finish sign-in").unwrap(),
        location: HandoffLocation::parse("Browser tab").unwrap(),
    });

    // 7. Computer use handoff (RequestKind::Handoff).
    let mut cua_handoff = base("ho_cua", RequestKind::Handoff);
    cua_handoff.handoff = Some(RequestHandoff {
        target: HandoffTarget::Known(HandoffTargetKnown::Desktop {
            control_id: HandoffTargetId::parse("ctl-1").unwrap(),
        }),
        title: HandoffTitle::parse("Approve OS dialog").unwrap(),
        location: HandoffLocation::parse("Desktop window").unwrap(),
    });

    let all = vec![
        engine_in_turn,
        engine_runless,
        restarted,
        host_approval,
        untyped_engine,
        browser_handoff,
        cua_handoff,
    ];
    let ids: Vec<String> = all.iter().map(|r| r.request_id.to_string()).collect();
    host.append(&tid, all.into_iter().map(LogEvent::RequestOpened).collect())
        .unwrap();

    for id in &ids {
        let res = surface
            .handoff_withdraw(
                &caller,
                HandoffWithdrawArgs {
                    handoff_id: id.clone(),
                },
            )
            .await;
        assert!(
            matches!(
                res,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_request"
            ),
            "expected InvalidRequest refusing withdraw of {id}, got {res:?}"
        );
    }

    // All non-withdrawable requests remain open.
    let remaining: Vec<String> = host
        .store()
        .fold(&tid)
        .unwrap()
        .open_requests
        .into_iter()
        .map(|r| r.request_id.to_string())
        .collect();
    assert_eq!(remaining.len(), ids.len());

    host.shutdown().await;
}

#[tokio::test]
async fn request_ask_non_blocking_concurrent_retry_and_expiry_steer() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (tid, caller) =
        start_thread_with_mode(&host, &_codex, "async-edges", &cwd, RuntimeMode::FullAccess).await;
    let surface = McpSurface(host.clone());

    // Open two concurrent non-blocking asks: one Decision and one Question with questions.
    let dec_args = api::RequestAskArgs {
        kind: AskKind::Decision,
        summary: "Ship behind feature flag?".into(),
        detail: Some("We can continue wiring tests while you choose.".into()),
        options: vec![
            DecisionOption {
                id: "flag".into(),
                label: "Behind flag".into(),
                consequence: "Safer rollout".into(),
            },
            DecisionOption {
                id: "direct".into(),
                label: "Enable directly".into(),
                consequence: "Immediate launch".into(),
            },
        ],
        recommended: Some("flag".into()),
        questions: Vec::new(),
        expires_at: None,
        non_blocking: Some(true),
        client_request_id: Some("conc-dec-1".into()),
    };
    let dec_id = match surface.request_ask(&caller, dec_args.clone()).await {
        SurfaceResult::Ok { value, .. } => value["requestId"].as_str().unwrap().to_owned(),
        other => panic!("expected Ok for nonBlocking decision, got {other:?}"),
    };

    let q_id = match surface
        .request_ask(
            &caller,
            api::RequestAskArgs {
                kind: AskKind::Question,
                summary: "Which target region?".into(),
                detail: None,
                options: Vec::new(),
                recommended: None,
                questions: sample_questions(),
                expires_at: None,
                non_blocking: Some(true),
                client_request_id: Some("conc-q-1".into()),
            },
        )
        .await
    {
        SurfaceResult::Ok { value, .. } => value["requestId"].as_str().unwrap().to_owned(),
        other => panic!("expected Ok for nonBlocking question, got {other:?}"),
    };

    // Both remain open concurrently (non-blocking question does not supersede earlier asks).
    assert_eq!(host.store().fold(&tid).unwrap().open_requests.len(), 2);
    assert_eq!(host.store().card(&tid).unwrap().open_asks, 2);

    // Withdraw the decision; the question remains open in fold and Inbox.
    let w = surface
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: dec_id.clone(),
            },
        )
        .await;
    assert!(matches!(w, SurfaceResult::Ok { .. }), "{w:?}");
    let open_after = host.store().fold(&tid).unwrap().open_requests;
    assert_eq!(open_after.len(), 1);
    assert_eq!(open_after[0].request_id.as_str(), q_id);
    assert_eq!(host.store().card(&tid).unwrap().open_asks, 1);

    // Idempotent retry on direct McpSurface with same clientRequestId after withdraw reports
    // state="resolved" with accurate message and does NOT duplicate the card.
    let retry_after_withdraw = surface.request_ask(&caller, dec_args.clone()).await;
    match retry_after_withdraw {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["requestId"], dec_id);
            assert_eq!(value["state"], "resolved");
            assert_eq!(value["nonBlocking"], true);
            assert!(
                value["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("already resolved"),
                "resolved retry message should not claim freshly posted: {value}"
            );
        }
        other => panic!("expected Ok(resolved) on idempotent retry, got {other:?}"),
    }
    assert_eq!(host.store().fold(&tid).unwrap().open_requests.len(), 1);

    // Mismatched arguments with the same clientRequestId return Conflict / idempotency_mismatch.
    let mut mismatch_args = dec_args;
    mismatch_args.summary = "Different summary for reused key".into();
    let mismatch = surface.request_ask(&caller, mismatch_args).await;
    assert!(
        matches!(
            mismatch,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::Conflict && error.reason == "idempotency_mismatch"
        ),
        "expected idempotency_mismatch on reused key with different args, got {mismatch:?}"
    );

    // Withdraw the remaining question too.
    assert!(matches!(
        surface
            .handoff_withdraw(&caller, HandoffWithdrawArgs { handoff_id: q_id })
            .await,
        SurfaceResult::Ok { .. }
    ));

    // Expiry on an active non-blocking ask: backdate a fresh async ask and run expiry::sweep ->
    // delivers expiry notice via InputMode::Steer.
    let exp_id = RequestId::new("ask_expiring_async_1");
    let past = (chrono::Utc::now() - chrono::Duration::seconds(5))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    host.append(
        &tid,
        vec![LogEvent::RequestOpened(RequestOpened {
            response_mode: Some(RequestResponseMode::Async),
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: exp_id.clone(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Question,
            summary: "Expiring async question".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Agent),
            expires_at: Some(past.clone()),
            secret: None,
            handoff: None,
            code_cell_approval: None,
        })],
    )
    .unwrap();
    let swept = goat2_host_core::bot::expiry::sweep(&host).await;
    assert_eq!(swept, 1);
    let exp_key = format!("answer:{exp_id}");
    let ev = wait_for_log_event(
        &host,
        &tid,
        |e| matches!(e, LogEvent::InputAccepted(i) if i.client_request_id == exp_key),
    )
    .await;
    match ev {
        LogEvent::InputAccepted(input) => {
            assert_eq!(input.mode, InputMode::Steer);
            assert!(input.text.contains("Decision expired:"));
        }
        other => panic!("expected Steer expiry wake, got {other:?}"),
    }

    // Withdrawing an expiring ask BEFORE sweep prevents any expiry wake.
    let withdrawn_exp_id = RequestId::new("ask_withdrawn_before_expiry_1");
    host.append(
        &tid,
        vec![LogEvent::RequestOpened(RequestOpened {
            response_mode: Some(RequestResponseMode::Async),
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: withdrawn_exp_id.clone(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Question,
            summary: "Withdrawn before expiry".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Agent),
            expires_at: Some(past),
            secret: None,
            handoff: None,
            code_cell_approval: None,
        })],
    )
    .unwrap();
    assert!(matches!(
        surface
            .handoff_withdraw(
                &caller,
                HandoffWithdrawArgs {
                    handoff_id: withdrawn_exp_id.to_string(),
                },
            )
            .await,
        SurfaceResult::Ok { .. }
    ));
    assert_eq!(goat2_host_core::bot::expiry::sweep(&host).await, 0);

    host.shutdown().await;
}

#[tokio::test]
async fn handoff_withdraw_and_resolve_request_are_mutually_exclusive_under_concurrency() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (tid, caller) = start_thread_with_mode(
        &host,
        &_codex,
        "race-withdraw",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;
    let surface = McpSurface(host.clone());

    for round in 0..16 {
        let ask = surface
            .request_ask(
                &caller,
                api::RequestAskArgs {
                    kind: AskKind::Question,
                    summary: format!("Race question {round}"),
                    detail: None,
                    options: Vec::new(),
                    recommended: None,
                    questions: sample_questions(),
                    expires_at: None,
                    non_blocking: Some(true),
                    client_request_id: Some(format!("race-q-{round}")),
                },
            )
            .await;
        let req_id = match ask {
            SurfaceResult::Ok { value, .. } => value["requestId"].as_str().unwrap().to_owned(),
            other => panic!("round {round}: expected Ok, got {other:?}"),
        };

        let withdraw_fut = surface.handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: req_id.clone(),
            },
        );
        let resolve_fut = host.command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: format!("race-resolve-{round}"),
            client_request_id: format!("race-resolve-{round}"),
            thread_id: tid.clone(),
            request_id: RequestId::new(&req_id),
            outcome: RequestOutcome::Answered,
            text: None,
            answers: Some(
                serde_json::json!({ "region": "us-west-2 (Recommended)" })
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            option_id: None,
        });

        let (w_res, r_res) = tokio::join!(withdraw_fut, resolve_fut);
        let withdraw_won = matches!(w_res, SurfaceResult::Ok { .. });
        let resolve_won = r_res.is_ok();
        assert_ne!(
            withdraw_won, resolve_won,
            "round {round}: exactly one of withdraw ({w_res:?}) or resolve ({r_res:?}) must succeed"
        );

        let lines = host.store().read_after(&tid, 0).unwrap();
        let resolutions: Vec<&goat2_contracts::RequestResolved> = lines
            .iter()
            .filter_map(|l| match &l.event {
                LogEvent::RequestResolved(r) if r.request_id.as_str() == req_id => Some(r),
                _ => None,
            })
            .collect();
        assert_eq!(
            resolutions.len(),
            1,
            "round {round}: expected exactly 1 RequestResolved in log, got {resolutions:?}"
        );

        let answer_key = format!("answer:{req_id}");
        let answer_inputs = lines
            .iter()
            .filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id == answer_key))
            .count();
        if withdraw_won {
            assert_eq!(resolutions[0].outcome, RequestOutcome::Withdrawn);
            assert_eq!(
                answer_inputs, 0,
                "round {round}: winning withdraw must not emit an answer wake"
            );
        } else {
            assert_eq!(resolutions[0].outcome, RequestOutcome::Answered);
            assert_eq!(
                answer_inputs, 1,
                "round {round}: winning resolve must emit exactly 1 answer wake"
            );
        }
    }

    host.shutdown().await;
}

#[tokio::test]
async fn worker_withdrawing_non_blocking_ask_before_routing_emits_no_parent_wake() {
    let (host, _codex, tmp) = make_host_with_desk_and_engine(None, None).await;
    let cwd = tmp.path().to_string_lossy().to_string();
    let (parent_id, _parent_caller) =
        start_thread_with_mode(&host, &_codex, "parent", &cwd, RuntimeMode::FullAccess).await;

    let worker_card = goat2_host_core::core::commands::create_thread(
        &host,
        None,
        goat2_host_core::core::commands::NewThread {
            project_id: None,
            kind: goat2_contracts::ThreadKind::Worker,
            side_chat_of: None,
            title: "worker".into(),
            bot_id: None,
            parent: Some(goat2_contracts::ParentRef {
                thread_id: parent_id.clone(),
                by_item_id: ItemId::new("spawn_worker_1"),
                wake_policy: goat2_contracts::ParentWakePolicy::Always,
            }),
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd,
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    let worker_run = goat2_contracts::RunId::new("run_worker_1");
    host.runtime_update(&worker_card.id, |rt| {
        rt.kind = Some(goat2_contracts::ThreadKind::Worker);
        rt.active_run = Some(worker_run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let worker_caller = api::Caller {
        process_generation: 1,
        thread_id: worker_card.id.clone(),
        run_id: worker_run,
        kind: goat2_contracts::ThreadKind::Worker,
    };

    let req_id = RequestId::new("ask_fast_withdraw_1");
    let opened = RequestOpened {
        response_mode: Some(RequestResponseMode::Async),
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: req_id.clone(),
        run_id: None,
        item_id: None,
        kind: RequestKind::Question,
        summary: "Fast withdrawn worker ask".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    };
    host.append(
        &worker_card.id,
        vec![LogEvent::RequestOpened(opened.clone())],
    )
    .unwrap();

    // Worker withdraws before the spawned `bot::routing::opened` task runs.
    let surface = McpSurface(host.clone());
    assert!(matches!(
        surface
            .handoff_withdraw(
                &worker_caller,
                HandoffWithdrawArgs {
                    handoff_id: req_id.to_string(),
                },
            )
            .await,
        SurfaceResult::Ok { .. }
    ));

    let parent_inputs_before = host
        .store()
        .read_after(&parent_id, 0)
        .unwrap()
        .iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();

    goat2_host_core::bot::routing::opened(host.clone(), worker_card.id.clone(), opened).await;

    let parent_inputs_after = host
        .store()
        .read_after(&parent_id, 0)
        .unwrap()
        .iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(
        parent_inputs_before, parent_inputs_after,
        "withdrawn worker ask must not wake parent thread"
    );

    host.shutdown().await;
}
