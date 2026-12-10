// Included by desk/tests.rs: one mod tests, so test paths stay cua::desk::tests::*.

#[tokio::test]
async fn emergency_stop_computer_use_writes_resolved_stop_record_to_active_thread_log() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::cua::engine::CuaAppEngine;
    use crate::cua::leases::EMERGENCY_STOP_ESC_REASON;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let engine = Arc::new(CuaAppEngine::new(None, None, desk.clone()));
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        "/tmp".into(),
    );
    opts.app_engine = Some(engine.clone());
    opts.cua_desk = Some(desk.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    desk.attach(&host);
    host.start(&[]).await.unwrap();

    let thread = host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "start_thread",
                "reqId": "req-esc-1",
                "clientRequestId": "esc-start-thread",
                "kind": "user",
                "title": "Active computer use thread",
                "modelSelection": {"instanceId": "codex", "model": "m"}
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap();

    engine.record_test_lease(&thread).await;

    let halted = host
        .emergency_stop_computer_use(EMERGENCY_STOP_ESC_REASON)
        .await;
    assert_eq!(halted, vec![thread.clone()]);

    let lines = host.store().read_after(&thread, 0).unwrap();
    let opened: Vec<&RequestOpened> = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::RequestOpened(o)
                if o.request_id.as_str().starts_with("cua_esc_stop_") =>
            {
                Some(o)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        opened.len(),
        1,
        "expected exactly one cua_esc_stop_ opened record"
    );
    let stop_open = opened[0];
    assert_eq!(stop_open.kind, RequestKind::Approval);
    assert_eq!(stop_open.origin, Some(RequestOrigin::Engine));
    assert_eq!(stop_open.summary, EMERGENCY_STOP_ESC_REASON);

    let resolved: Vec<&goat2_contracts::RequestResolved> = lines
        .iter()
        .filter_map(|line| match &line.event {
            LogEvent::RequestResolved(r) if r.request_id == stop_open.request_id => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(
        resolved.len(),
        1,
        "expected matching RequestResolved record"
    );
    assert_eq!(resolved[0].outcome, RequestOutcome::Withdrawn);
    assert_eq!(resolved[0].text.as_deref(), Some(EMERGENCY_STOP_ESC_REASON));

    let fold = host.store().fold(&thread).unwrap();
    assert!(
        fold.open_requests.is_empty(),
        "emergency stop audit record must leave no open requests: {:?}",
        fold.open_requests
    );
}

#[tokio::test]
async fn full_access_auto_admits_cua_apps_while_non_full_access_asks_and_emergency_stop_holds()
{
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::cua::engine::CuaAppEngine;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_desk = Some(desk.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        })),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();

    let start_and_get_run = |client_id: &str, mode: &str| {
        let host = host.clone();
        let client_id = client_id.to_owned();
        let mode = mode.to_owned();
        async move {
            let t = host
                .command(cmd(serde_json::json!({
                    "type": "start_thread",
                    "reqId": format!("s-{client_id}"),
                    "clientRequestId": format!("start-{client_id}"),
                    "kind": "user",
                    "title": client_id,
                    "runtimeMode": mode,
                    "modelSelection": {"instanceId": "codex", "model": "m"}
                })))
                .await
                .unwrap()
                .thread_id
                .unwrap();
            host.command(cmd(serde_json::json!({
                "type": "send_input",
                "reqId": format!("in-{client_id}"),
                "clientRequestId": format!("send-{client_id}"),
                "threadId": t,
                "text": "run calculator",
                "mode": "followup"
            })))
            .await
            .unwrap();
            let run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let lines = host.store().read_after(&t, 0).unwrap();
                    // Wait until the actor reports the run active too (RunStarted is logged first).
                    if let Some(run) = lines.iter().find_map(|l| match &l.event {
                        LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                        _ => None,
                    }) && host.runtime_of(&t).and_then(|rt| rt.active_run).is_some()
                    {
                        return run;
                    }
                    // discipline-allow: test-fixed-sleep moved unchanged from cua/desk.rs
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("run started");
            (t, run)
        }
    };

    let (fa_thread, fa_run) = start_and_get_run("fa", "full-access").await;
    let (ask_thread, ask_run) = start_and_get_run("ask", "approval-required").await;
    let (auto_thread, auto_run) = start_and_get_run("auto", "auto").await;

    let engine = CuaAppEngine::new(None, None, desk.clone());
    let mk_ctx = |thread: &ThreadId, run: &RunId| AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: thread.clone(),
        run_id: run.clone(),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
    };

    // FullAccess skips app approval completely (progresses past approved() to driver check
    // with 0 open approval requests).
    let fa_err = engine
        .call(
            mk_ctx(&fa_thread, &fa_run),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("no driver attached");
    assert_eq!(
        fa_err.code(),
        "computer_use_driver_missing",
        "FullAccess must bypass app_needs_approval: {fa_err:?}"
    );
    assert!(
        host.store()
            .fold(&fa_thread)
            .unwrap()
            .open_requests
            .is_empty(),
        "FullAccess must open 0 approval cards"
    );

    // Excluded password managers remain blocked even in FullAccess.
    let excluded_err = engine
        .call(
            mk_ctx(&fa_thread, &fa_run),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.1password.1password"}),
        )
        .await
        .expect_err("excluded app");
    assert_eq!(excluded_err.code(), "app_excluded");

    // ApprovalRequired and Auto still require human approval.
    for (thread, run, label) in [
        (&ask_thread, &ask_run, "approval-required"),
        (&auto_thread, &auto_run, "auto"),
    ] {
        let err = engine
            .call(
                mk_ctx(thread, run),
                AppMethod::LaunchApp,
                serde_json::json!({"bundle_id": "com.apple.calculator"}),
            )
            .await
            .expect_err("needs approval");
        assert_eq!(
            err.code(),
            "app_needs_approval",
            "{label} must still require human app approval"
        );
        assert_eq!(
            host.store().fold(thread).unwrap().open_requests.len(),
            1,
            "{label} must open one approval card"
        );
    }

    // Human emergency stop still halts FullAccess immediately.
    let _ = engine.emergency_stop_esc().await;
    let stopped_err = engine
        .call(
            mk_ctx(&fa_thread, &fa_run),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("emergency stopped");
    assert_eq!(stopped_err.code(), "computer_use_emergency_stopped");
}

#[tokio::test]
async fn full_access_desk_denies_child_threads_and_honors_same_run_decline() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::cua::engine::CuaAppEngine;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_desk = Some(desk.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        })),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();

    // Top-level FullAccess user thread.
    let user_thread = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-user",
            "clientRequestId": "start-user-fa",
            "kind": "user",
            "title": "user-fa",
            "runtimeMode": "full-access",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(cmd(serde_json::json!({
        "type": "send_input",
        "reqId": "in-user",
        "clientRequestId": "send-user-fa",
        "threadId": user_thread,
        "text": "open textedit",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let user_run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let lines = host.store().read_after(&user_thread, 0).unwrap();
            if let Some(run) = lines.iter().find_map(|l| match &l.event {
                LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                _ => None,
            }) && host
                .runtime_of(&user_thread)
                .and_then(|rt| rt.active_run)
                .is_some()
            {
                return run;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/desk.rs
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("user run started");

    // ApprovalRequired parent with a FullAccess worker must NOT qualify for HostDesk::full_access().
    let ar_parent = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-ar-parent",
            "clientRequestId": "start-ar-parent",
            "kind": "user",
            "title": "ar-parent",
            "runtimeMode": "approval-required",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let worker_thread = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-worker",
            "clientRequestId": "start-worker-fa",
            "kind": "worker",
            "parent": ar_parent,
            "title": "worker-fa",
            "runtimeMode": "full-access",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(cmd(serde_json::json!({
        "type": "send_input",
        "reqId": "in-worker",
        "clientRequestId": "send-worker-fa",
        "threadId": worker_thread,
        "text": "do background task",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let worker_run = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let lines = host.store().read_after(&worker_thread, 0).unwrap();
            if let Some(run) = lines.iter().find_map(|l| match &l.event {
                LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                _ => None,
            }) && host
                .runtime_of(&worker_thread)
                .and_then(|rt| rt.active_run)
                .is_some()
            {
                return run;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/desk.rs
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("worker run started");

    assert!(desk.full_access(&user_thread).await);
    assert!(!desk.full_access(&worker_thread).await);

    let engine = CuaAppEngine::new(None, None, desk.clone());
    let mk_ctx = |thread: &ThreadId, run: &RunId| AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: thread.clone(),
        run_id: run.clone(),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
    };

    // Worker thread under a non-FullAccess parent must ask for human approval, never auto-admit.
    let worker_err = engine
        .call(
            mk_ctx(&worker_thread, &worker_run),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("worker under non-FullAccess parent must require approval");
    assert_eq!(worker_err.code(), "app_needs_approval");

    // Record an explicit same-run Decline on the FullAccess user thread -> engine must return
    // app_denied instead of auto-admitting.
    desk.ask(&user_thread, &user_run, "com.apple.TextEdit")
        .await
        .unwrap();
    let req_id = request_id(&user_thread, &user_run, "com.apple.TextEdit");
    host.command(cmd(serde_json::json!({
        "type": "resolve_request",
        "reqId": "res-deny-fa",
        "clientRequestId": "res-deny-fa-key",
        "threadId": user_thread,
        "requestId": req_id,
        "outcome": "decline"
    })))
    .await
    .unwrap();

    let denied_err = engine
        .call(
            mk_ctx(&user_thread, &user_run),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("same-run decline must beat FullAccess");
    assert_eq!(denied_err.code(), "app_denied");
}
