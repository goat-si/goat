//! Person grants for agent tools (owner 2026-12-01, terminal.* as GOAT 1 and computer use): a
//! run asks on the needs-you card, only a person's answer counts, Approve holds for that run, and
//! the run's end closes an unanswered request.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ApprovalDecision, ClientFrame, DecisionAnswerInput, InputMode, ProviderRequestKind,
    RequestOrigin, RequestOutcome, RuntimeMode, ThreadId, ThreadStartMcpInput, TurnItemBody,
};
use goat2_host::api::{Caller, ErrorCode, HandoffWithdrawArgs, McpHost, SurfaceResult, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::grants::Grant;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

#[path = "support/start_thread.rs"]
mod start_thread;
use start_thread::start_thread;

async fn host() -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let factories: std::collections::BTreeMap<String, Arc<dyn goat2_host::engine::EngineFactory>> =
        [(
            "codex".to_owned(),
            Arc::new(codex.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
        )]
        .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, codex, dir)
}

/// A person-started thread with an active run, and the MCP caller of that run.
async fn person_run(
    host: &Host,
    codex: &FakeEngine,
    key: &str,
    mode: RuntimeMode,
) -> (ThreadId, Caller) {
    let id = host
        .command(start_thread(
            key,
            serde_json::json!({
                "modelSelection": {"instanceId": "codex", "model": "gpt-6.1-terra"},
                "runtimeMode": mode, "text": "hello"
            }),
        ))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let caller = wait_for_caller(host, codex, &id).await;
    (id, caller)
}

/// Terminal read for this caller. It waits while a person decides.
async fn read(host: &Host, caller: &Caller) -> Result<(), SurfaceResult> {
    host.require_grant(caller, Grant::TerminalRead, "terminal.read")
        .await
}

/// [read] that answers at once with the open request.
async fn read_now(host: &Host, caller: &Caller) -> Result<(), SurfaceResult> {
    host.require_grant_with_timeout(caller, Grant::TerminalRead, "terminal.read", Duration::ZERO)
        .await
}

/// [read] in a task of its own.
fn waiting_read(
    host: &Host,
    caller: &Caller,
) -> tokio::task::JoinHandle<Result<(), SurfaceResult>> {
    let (host, caller) = (host.clone(), caller.clone());
    tokio::spawn(async move { read(&host, &caller).await })
}

#[track_caller]
fn assert_refused(result: Result<(), SurfaceResult>, code: ErrorCode, reason: &str) {
    match result {
        Err(SurfaceResult::Error { error }) => {
            assert_eq!((error.code, error.reason.as_str()), (code, reason));
            assert!(!error.retryable);
        }
        other => panic!("expected {reason}, got {other:?}"),
    }
}

async fn resolve(
    host: &Host,
    thread: &ThreadId,
    request: &str,
    key: &str,
    outcome: RequestOutcome,
) {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        request_id: request.into(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
}

/// A person's next message.
async fn say(host: &Host, thread: &ThreadId, key: &str, text: &str) {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        text: text.into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
}

async fn set_mode(host: &Host, thread: &ThreadId, key: &str, mode: RuntimeMode) {
    host.command(ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: thread.clone(),
        model_selection: None,
        runtime_mode: Some(mode),
        follow_up_mode: None,
    })
    .await
    .unwrap();
}

fn pending_id(result: Result<(), SurfaceResult>) -> String {
    match result {
        Err(SurfaceResult::NeedsHuman { handoff, next, .. }) => {
            assert_eq!(handoff.kind, "approval");
            assert_eq!(handoff.target_path, "terminal.read");
            assert_eq!(next.unwrap().path, "terminal.read");
            handoff.handoff_id
        }
        other => panic!("{other:?}"),
    }
}

fn open_requests(host: &Host, id: &ThreadId) -> Vec<String> {
    host.store()
        .fold(id)
        .map(|f| {
            f.open_requests
                .iter()
                .map(|r| r.request_id.to_string())
                .collect()
        })
        .unwrap_or_default()
}

async fn wait_for_open_request(host: &Host, id: &ThreadId) -> String {
    let start = Instant::now();
    loop {
        let open = open_requests(host, id);
        if let Some(first) = open.into_iter().next() {
            return first;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "grant request never opened"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_person_approves_a_terminal_read_for_the_run() {
    let (host, codex, _dir) = host().await;
    let (id, me) = person_run(&host, &codex, "t1", RuntimeMode::Auto).await;
    let first = pending_id(read_now(&host, &me).await);
    // A second call while it is open names the same request and opens no other.
    let again = pending_id(read_now(&host, &me).await);
    assert_eq!(first, again);
    assert_eq!(open_requests(&host, &id), vec![first.clone()]);
    resolve(&host, &id, &first, "approve", RequestOutcome::Accept).await;
    assert!(read(&host, &me).await.is_ok());
    // A read approval is not an operate approval, and operate needs full access first.
    match host
        .require_grant(&me, Grant::TerminalOperate, "terminal.write")
        .await
    {
        Err(SurfaceResult::Error { error }) => {
            assert_eq!(error.reason, "capability_denied");
            assert_eq!(
                error.message,
                "Terminal operations require full access mode."
            );
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_runs_end_closes_an_unanswered_grant_request() {
    let (host, codex, _dir) = host().await;
    let (id, me) = person_run(&host, &codex, "t2", RuntimeMode::Auto).await;
    let request = pending_id(read_now(&host, &me).await);
    assert_eq!(open_requests(&host, &id), vec![request.clone()]);
    codex.finish_turn(&id, "done");
    let start = Instant::now();
    while !open_requests(&host, &id).is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "request still open after the run"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_for_caller(host: &Host, codex: &FakeEngine, id: &ThreadId) -> Caller {
    let start = Instant::now();
    let token = loop {
        let token = codex.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == *id => Some(mcp_token),
            _ => None,
        });
        if let Some(token) = token {
            break token;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "engine never started"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    loop {
        match host.mcp().caller(&grant).await {
            Ok(caller) => return caller,
            Err(_) if start.elapsed() < Duration::from_secs(30) => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("no active run: {err:?}"),
        }
    }
}

async fn wait_for_idle(host: &Host, id: &ThreadId) {
    let start = Instant::now();
    while host
        .store()
        .fold(id)
        .and_then(|f| f.active_run_id)
        .is_some()
    {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "run never finished"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_for_next_run(
    host: &Host,
    codex: &FakeEngine,
    id: &ThreadId,
    prev_run: &goat2_contracts::RunId,
) -> Caller {
    let start = Instant::now();
    loop {
        let caller = wait_for_caller(host, codex, id).await;
        if caller.run_id != *prev_run {
            return caller;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "next run never started"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn full_access_runs_terminal_grants_directly_and_auto_carries_live_dock_item() {
    let (host, codex, _dir) = host().await;
    let (full_id, full) = person_run(&host, &codex, "t-full", RuntimeMode::FullAccess).await;

    // In full-access mode, terminal:read and terminal:operate run directly with no dock card.
    for (grant, path) in [
        (Grant::TerminalRead, "terminal.read"),
        (Grant::TerminalOperate, "terminal.write"),
    ] {
        assert!(
            host.require_grant_with_timeout(&full, grant, path, Duration::ZERO)
                .await
                .is_ok(),
            "{path} must run directly in full-access mode"
        );
    }
    assert!(open_requests(&host, &full_id).is_empty());

    // Outside full-access, terminal:read still asks a person on the dock.
    let (id, me) = person_run(&host, &codex, "t-auto", RuntimeMode::Auto).await;
    let req_id = match read_now(&host, &me).await {
        Err(SurfaceResult::NeedsHuman { handoff, next, .. }) => {
            assert_eq!(handoff.kind, "approval");
            assert_eq!(handoff.target_path, "terminal.read");
            assert_eq!(next.unwrap().path, "terminal.read");
            handoff.handoff_id
        }
        other => panic!("expected NeedsHuman in auto mode, got {other:?}"),
    };

    // Inspect the opened RequestOpened: must have item_id = None, origin = Engine, and a live
    // ApprovalRequest TurnItem with Approve / Always allow / Decline for a person-started run.
    let fold = host.store().fold(&id).unwrap();
    assert_eq!(fold.open_requests.len(), 1);
    let opened = &fold.open_requests[0];
    assert_eq!(opened.request_id.as_str(), req_id);
    assert_eq!(opened.origin, Some(RequestOrigin::Engine));
    assert!(opened.item_id.is_none());
    let item = opened
        .item
        .as_ref()
        .expect("grant request must carry approval_request item for live dock buttons");
    match &item.body {
        TurnItemBody::ApprovalRequest {
            request_id,
            request_kind,
            options,
            ..
        } => {
            assert_eq!(request_id.as_str(), req_id);
            assert_eq!(*request_kind, ProviderRequestKind::Permission);
            let decisions: Vec<ApprovalDecision> = options
                .as_ref()
                .expect("options present")
                .iter()
                .map(|o| o.decision.clone())
                .collect();
            assert_eq!(
                decisions,
                vec![
                    ApprovalDecision::Accept,
                    ApprovalDecision::AcceptForSession,
                    ApprovalDecision::Decline,
                ]
            );
        }
        other => panic!("expected ApprovalRequest body, got {other:?}"),
    }

    // The agent cannot withdraw a host-opened grant request via handoff.withdraw.
    match host
        .mcp()
        .handoff_withdraw(
            &me,
            HandoffWithdrawArgs {
                handoff_id: req_id.clone(),
            },
        )
        .await
    {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::InvalidRequest);
        }
        other => panic!("agent must not withdraw grant request: {other:?}"),
    }

    // Decision inbox marks it human_required and populates pending.approval.
    let card = host.store().card(&id).unwrap();
    let items = goat2_host::bot::decisions::items_of(&host, &card, None).unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0].human_required);
    assert!(items[0].pending.as_ref().unwrap().approval.is_some());
}

#[tokio::test]
async fn always_allow_persists_for_person_runs_across_mode_changes() {
    let (host, codex, _dir) = host().await;
    let (id, r1) = person_run(&host, &codex, "t-always", RuntimeMode::Auto).await;

    let req_id = pending_id(read_now(&host, &r1).await);
    resolve(
        &host,
        &id,
        &req_id,
        "always-op",
        RequestOutcome::AcceptForSession,
    )
    .await;
    assert!(read(&host, &r1).await.is_ok());

    // Finish r1, raise the thread to full-access and start person-started r2: terminal:operate
    // runs directly and Always allow still holds with no new prompt.
    codex.finish_turn(&id, "done 1");
    wait_for_idle(&host, &id).await;
    set_mode(&host, &id, "mode-full", RuntimeMode::FullAccess).await;
    say(&host, &id, "msg-2", "second person turn").await;
    let r2 = wait_for_next_run(&host, &codex, &id, &r1.run_id).await;
    assert!(
        host.require_grant(&r2, Grant::TerminalOperate, "terminal.write")
            .await
            .is_ok()
    );
    assert!(read(&host, &r2).await.is_ok());
    assert!(open_requests(&host, &id).is_empty());

    // Downgrade runtime mode from FullAccess to Auto: TerminalOperate is now denied even with
    // Always allow in the log, while TerminalRead remains allowed.
    codex.finish_turn(&id, "done 2");
    wait_for_idle(&host, &id).await;
    set_mode(&host, &id, "mode-auto", RuntimeMode::Auto).await;
    say(&host, &id, "msg-3", "third person turn").await;
    let r3 = wait_for_next_run(&host, &codex, &id, &r2.run_id).await;
    match host
        .require_grant(&r3, Grant::TerminalOperate, "terminal.write")
        .await
    {
        Err(SurfaceResult::Error { error }) => {
            assert_eq!(error.reason, "capability_denied");
            assert_eq!(
                error.message,
                "Terminal operations require full access mode."
            );
        }
        other => panic!("expected capability_denied after downgrade, got {other:?}"),
    }
    assert!(read(&host, &r3).await.is_ok());
}

#[tokio::test]
async fn worker_run_cannot_offer_or_mint_always_allow_and_parent_cannot_answer() {
    let (host, codex, _dir) = host().await;
    let (parent_id, parent) = person_run(&host, &codex, "parent", RuntimeMode::FullAccess).await;

    // Parent starts a worker child thread (non-person-started: InputSource::System).
    let start_args: ThreadStartMcpInput = serde_json::from_value(serde_json::json!({
        "clientRequestId": "child-1",
        "title": "worker",
        "task": "check terminals",
        "runtimeMode": "auto",
        "cwd": "/tmp",
    }))
    .unwrap();
    let child_id = match host.mcp().thread_start(&parent, start_args).await {
        SurfaceResult::Ok { value, .. } => ThreadId::new(
            value["started"]["childThreadId"]
                .as_str()
                .unwrap()
                .to_owned(),
        ),
        other => panic!("thread_start failed: {other:?}"),
    };
    let child = wait_for_caller(&host, &codex, &child_id).await;

    // Worker asks for TerminalRead -> NeedsHuman with Approve + Decline ONLY (no Always allow).
    let req_id = pending_id(read_now(&host, &child).await);
    let fold = host.store().fold(&child_id).unwrap();
    let opened = &fold.open_requests[0];
    match &opened.item.as_ref().unwrap().body {
        TurnItemBody::ApprovalRequest { options, .. } => {
            let decisions: Vec<ApprovalDecision> = options
                .as_ref()
                .unwrap()
                .iter()
                .map(|o| o.decision.clone())
                .collect();
            assert_eq!(
                decisions,
                vec![ApprovalDecision::Accept, ApprovalDecision::Decline]
            );
        }
        other => panic!("expected ApprovalRequest, got {other:?}"),
    }

    // Parent agent tries to answer the worker's grant request via decision.answer -> refused human_required.
    let decision_id = format!("pending:{child_id}:{req_id}");
    match host
        .mcp()
        .decision_answer(
            &parent,
            DecisionAnswerInput {
                id: decision_id,
                host: None,
                text: None,
                option_id: None,
                answers: Some(
                    serde_json::json!({ "ok": "yes" })
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
                decision: None,
                reason: "parent trying to approve".into(),
            },
        )
        .await
    {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.reason, "human_required");
        }
        other => panic!("parent must not answer child grant request: {other:?}"),
    }

    // AcceptForSession sent directly over WS was never offered on this card: it is refused, the
    // request stays open and nothing is granted.
    let answer = |key: &str, outcome: RequestOutcome| ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: child_id.clone(),
        request_id: req_id.clone().into(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    };
    let refused = host
        .command(answer("raw-always", RequestOutcome::AcceptForSession))
        .await
        .expect_err("a decision the card did not offer");
    assert_eq!(refused.reason, "invalid_request");
    assert_eq!(open_requests(&host, &child_id).len(), 1);
    // Approve allows only this run and does not persist to a later person-started run.
    host.command(answer("raw-once", RequestOutcome::Accept))
        .await
        .unwrap();
    assert!(read(&host, &child).await.is_ok());
    codex.finish_turn(&child_id, "child done");
    wait_for_idle(&host, &child_id).await;
    say(&host, &child_id, "person-followup", "person takes over").await;
    let next = wait_for_next_run(&host, &codex, &child_id, &child.run_id).await;
    let _ = pending_id(read_now(&host, &next).await);
    assert_eq!(open_requests(&host, &child_id).len(), 1);
    let _ = parent_id;
}

#[tokio::test]
async fn cancel_reasks_decline_denies_and_ended_or_stale_callers_fail_without_orphaning() {
    let (host, codex, _dir) = host().await;
    let (id, me) = person_run(&host, &codex, "t-lifecycle", RuntimeMode::Auto).await;

    // Concurrent calls in one run serialize under the run fence and open only one request.
    let (a, b) = tokio::join!(read_now(&host, &me), read_now(&host, &me),);
    let first = pending_id(a);
    let second = pending_id(b);
    assert_eq!(first, second);
    assert_eq!(open_requests(&host, &id), vec![first.clone()]);

    // Cancel decides nothing -> next call opens a new attempt (<base>_1).
    resolve(&host, &id, &first, "cancel-1", RequestOutcome::Cancel).await;
    let retry = pending_id(read_now(&host, &me).await);
    assert_eq!(retry, format!("{first}_1"));

    // Decline refuses for the rest of this run.
    resolve(&host, &id, &retry, "decline-1", RequestOutcome::Decline).await;
    assert_refused(
        read(&host, &me).await,
        ErrorCode::PermissionDenied,
        "capability_denied",
    );

    // Stale process generation is refused with no_active_run.
    let mut stale_gen = me.clone();
    stale_gen.process_generation += 1;
    assert_refused(
        read(&host, &stale_gen).await,
        ErrorCode::FailedPrecondition,
        "no_active_run",
    );

    // After the run ends, calling with the old Caller returns no_active_run and opens nothing.
    codex.finish_turn(&id, "done");
    wait_for_idle(&host, &id).await;
    assert_refused(
        read(&host, &me).await,
        ErrorCode::FailedPrecondition,
        "no_active_run",
    );
    assert!(open_requests(&host, &id).is_empty());
}

#[tokio::test]
async fn blocking_require_grant_wakes_on_approve_cancel_and_run_end() {
    // 1. Two concurrent blocking callers wait event-driven and both succeed on a single Approve.
    let (host, codex, _dir) = host().await;
    let (id, me) = person_run(&host, &codex, "t-wait-ok", RuntimeMode::Auto).await;
    let w1 = waiting_read(&host, &me);
    let w2 = waiting_read(&host, &me);
    let req_id = wait_for_open_request(&host, &id).await;
    assert_eq!(open_requests(&host, &id), vec![req_id.clone()]);
    resolve(&host, &id, &req_id, "approve-wait", RequestOutcome::Accept).await;
    assert!(w1.await.unwrap().is_ok());
    assert!(w2.await.unwrap().is_ok());

    // 2. Dismissing (Cancel) while waiting returns capability_denied (nothing ran), and a later
    //    call opens attempt _1; ending the run while waiting wakes with no_active_run and closes it.
    let (id2, me2) = person_run(&host, &codex, "t-wait-end", RuntimeMode::Auto).await;
    let w3 = waiting_read(&host, &me2);
    let req2 = wait_for_open_request(&host, &id2).await;
    resolve(&host, &id2, &req2, "dismiss-wait", RequestOutcome::Cancel).await;
    assert_refused(
        w3.await.unwrap(),
        ErrorCode::PermissionDenied,
        "capability_denied",
    );

    // Next call opens attempt _1; finishing the run wakes it with no_active_run and closes the card.
    let w4 = waiting_read(&host, &me2);
    let req2_retry = wait_for_open_request(&host, &id2).await;
    assert_eq!(req2_retry, format!("{req2}_1"));
    codex.finish_turn(&id2, "stopped");
    assert_refused(
        w4.await.unwrap(),
        ErrorCode::FailedPrecondition,
        "no_active_run",
    );
    wait_for_idle(&host, &id2).await;
    assert!(open_requests(&host, &id2).is_empty());
}

#[tokio::test]
async fn blocking_require_grant_wakes_immediately_on_stop_mode_downgrade_and_archive() {
    let (host, codex, _dir) = host().await;

    // 1. StopThread with held interrupt wakes the blocked waiter immediately with no_active_run
    //    even before the engine finishes the turn (no 10-minute hang).
    codex.hold_interrupts(true);
    let (id1, me1) = person_run(&host, &codex, "t-wake-stop", RuntimeMode::Auto).await;
    let w1 = waiting_read(&host, &me1);
    let _req1 = wait_for_open_request(&host, &id1).await;
    host.command(ClientFrame::StopThread {
        machine: None,
        req_id: "r".into(),
        client_request_id: "stop-1".into(),
        thread_id: id1.clone(),
        expected_run_id: None,
    })
    .await
    .unwrap();
    let res1 = tokio::time::timeout(Duration::from_secs(5), w1)
        .await
        .expect("StopThread must wake blocked require_grant immediately")
        .unwrap();
    assert_refused(res1, ErrorCode::FailedPrecondition, "no_active_run");
    codex.hold_interrupts(false);
    codex.release_interrupts(&id1);

    // 2. In full-access, TerminalOperate never blocks: it runs directly with no card. Downgrading
    //    runtime mode (FullAccess -> Auto) refuses the next TerminalOperate call immediately with
    //    capability_denied (no ResolveRequest needed).
    let (id2, me2) = person_run(&host, &codex, "t-wake-mode", RuntimeMode::FullAccess).await;
    let full = tokio::time::timeout(
        Duration::from_secs(5),
        host.require_grant(&me2, Grant::TerminalOperate, "terminal.write"),
    )
    .await
    .expect("full-access TerminalOperate must not block");
    assert!(full.is_ok(), "{full:?}");
    assert!(open_requests(&host, &id2).is_empty());
    set_mode(&host, &id2, "downgrade-alone", RuntimeMode::Auto).await;
    let start = Instant::now();
    while host
        .store()
        .card(&id2)
        .is_none_or(|card| card.engine.runtime_mode != RuntimeMode::Auto)
    {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "runtime mode never changed"
        );
        // discipline-allow: test-fixed-sleep bounded poll until the card shows the new runtime mode
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let res2 = tokio::time::timeout(
        Duration::from_secs(5),
        host.require_grant(&me2, Grant::TerminalOperate, "terminal.write"),
    )
    .await
    .expect("TerminalOperate after a downgrade must answer immediately");
    match res2 {
        Err(SurfaceResult::Error { error }) => {
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.reason, "capability_denied");
            assert_eq!(
                error.message,
                "Terminal operations require full access mode."
            );
        }
        other => panic!("expected capability_denied after downgrade, got {other:?}"),
    }

    // 3. Archiving the thread alone wakes a blocked waiter immediately with capability_denied.
    let (id3, me3) = person_run(&host, &codex, "t-wake-archive", RuntimeMode::Auto).await;
    let w3 = waiting_read(&host, &me3);
    let _req3 = wait_for_open_request(&host, &id3).await;
    host.command(ClientFrame::ArchiveThread {
        req_id: "r".into(),
        client_request_id: "archive-alone".into(),
        thread_id: id3.clone(),
        archived: true,
        machine: None,
    })
    .await
    .unwrap();
    let res3 = tokio::time::timeout(Duration::from_secs(5), w3)
        .await
        .expect("ArchiveThread must wake blocked require_grant immediately")
        .unwrap();
    match res3 {
        Err(SurfaceResult::Error { error }) => {
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.reason, "capability_denied");
            assert_eq!(error.message, "The calling thread is archived.");
        }
        other => panic!("expected capability_denied after archive, got {other:?}"),
    }
}
