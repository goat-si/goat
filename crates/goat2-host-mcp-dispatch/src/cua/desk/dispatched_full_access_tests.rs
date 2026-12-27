// Included by desk/tests.rs: one mod tests, so test paths stay cua::desk::tests::*.

#[tokio::test]
async fn dispatched_full_access_thread_launch_and_task_create_auto_admit_zero_prompts() {
    use crate::HostMcp as _;
    use crate::api::{Caller, McpHost, SurfaceResult, WsHost};
    use crate::core::HostOptions;
    use crate::cua::engine::CuaAppEngine;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::mcp::extra_dispatch::handle_host;
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::RuntimeMode;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "token".into(),
        dir.path().display().to_string(),
    );
    opts.cua_desk = Some(desk.clone());
    opts.plan_mode_enabled = true;
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_supports_plan_mode(true);
    codex.set_probe(Ok(serde_json::from_value(serde_json::json!({
        "installed": true,
        "version": "1.0.0",
        "status": "ready",
        "auth": {"status": "authenticated", "type": "chatgpt"},
        "models": [],
        "checkedAt": "2026-12-10T00:00:00Z"
    }))
    .unwrap()));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(codex.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    host.command(cmd(serde_json::json!({
        "type": "refresh_providers",
        "reqId": "r-prov",
        "clientRequestId": "refresh-prov"
    })))
    .await
    .unwrap();

    let wait_active_caller = |tid: ThreadId| {
        let host = host.clone();
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    if let Some(rt) = host.runtime_of(&tid)
                        && let Some(run_id) = rt.active_run
                        && let Some(card) = host.store().card(&tid)
                    {
                        let lines = host.store().read_after(&tid, 0).unwrap();
                        if lines.iter().any(|l| {
                            matches!(&l.event, LogEvent::RunStarted(s) if s.run_id == run_id)
                        }) {
                            return Caller {
                                thread_id: tid.clone(),
                                run_id,
                                process_generation: 1,
                                kind: card.kind,
                            };
                        }
                    }
                    // discipline-allow: test-fixed-sleep polling host state in test
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "active run started for {tid:?} (rt={:?}, open_requests={:?})",
                    host.runtime_of(&tid),
                    host.store().fold(&tid).map(|f| f.open_requests)
                )
            })
        }
    };

    let engine = CuaAppEngine::new(None, None, desk.clone());
    let mk_ctx = |caller: &Caller| AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: caller.thread_id.clone(),
        run_id: caller.run_id.clone(),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
    };

    // 1. Root FullAccess user thread.
    let root_tid = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-root",
            "clientRequestId": "start-root-fa",
            "kind": "user",
            "title": "root-fa",
            "runtimeMode": "full-access",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(cmd(serde_json::json!({
        "type": "send_input",
        "reqId": "in-root",
        "clientRequestId": "send-root-fa",
        "threadId": root_tid,
        "text": "launch a CUA session",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let root_caller = wait_active_caller(root_tid.clone()).await;

    // 2. Dispatch a thread via real `thread.launch` (FullAccess) from the FullAccess user thread.
    let launch_res = McpHost::thread_launch(
        host.mcp(),
        &root_caller,
        serde_json::from_value(serde_json::json!({
            "title": "CUA Launched Session",
            "runtimeMode": "full-access",
            "message": "Open Calculator and verify 2+2"
        }))
        .unwrap(),
    )
    .await;
    let launched_tid = match launch_res {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["threadId"].as_str().expect("launched threadId"))
        }
        other => panic!("thread.launch failed: {other:?}"),
    };
    let launched_caller = wait_active_caller(launched_tid.clone()).await;

    // Verify BOTH `CuaAppEngine` (`screen.app()`) AND MCP `computer_use.*` auto-admit with ZERO prompts.
    assert!(
        desk.full_access(&launched_tid).await,
        "FullAccess launched thread from FullAccess user root must satisfy desk.full_access"
    );
    let err = engine
        .call(
            mk_ctx(&launched_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("no driver attached in test");
    assert_eq!(
        err.code(),
        "computer_use_driver_missing",
        "launched FullAccess thread must auto-admit without app_needs_approval, got {err:?}"
    );
    assert!(
        host.store()
            .fold(&launched_tid)
            .unwrap()
            .open_requests
            .is_empty(),
        "0 approval prompts must be opened on launched FullAccess thread"
    );

    let mcp_req = handle_host(
        &host,
        &launched_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "Use Calculator",
            "apps": ["com.apple.calculator"]
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(mcp_req, SurfaceResult::Ok { ref value, .. } if value["granted"] == serde_json::json!(true)),
        "computer_use.request must auto-admit on launched FullAccess thread, got {mcp_req:?}"
    );

    let mcp_fg = handle_host(
        &host,
        &launched_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "Foreground control",
            "foreground": true
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(mcp_fg, SurfaceResult::Ok { ref value, .. } if value["granted"] == serde_json::json!(true)),
        "computer_use.request foreground must auto-admit on launched FullAccess thread, got {mcp_fg:?}"
    );

    let mcp_upd = handle_host(
        &host,
        &launched_caller,
        "computer_use.update",
        serde_json::json!({
            "apps": ["com.apple.TextEdit"]
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(mcp_upd, SurfaceResult::Ok { ref value, .. } if value["updated"] == serde_json::json!(true)),
        "computer_use.update must auto-admit on launched FullAccess thread, got {mcp_upd:?}"
    );
    assert!(
        host.store()
            .fold(&launched_tid)
            .unwrap()
            .open_requests
            .is_empty()
    );

    // 3. Dispatch a child via real `task.create` (FullAccess) directly from the FullAccess user thread.
    let task_res = McpHost::task_create(
        host.mcp(),
        &root_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Direct CUA Task",
            "task": "Open Calculator via task.create",
            "runtimeMode": "full-access"
        }))
        .unwrap(),
    )
    .await;
    let direct_worker_tid = match task_res {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["childThreadId"].as_str().expect("childThreadId"))
        }
        other => panic!("task.create failed: {other:?}"),
    };
    let direct_worker_caller = wait_active_caller(direct_worker_tid.clone()).await;

    let err = engine
        .call(
            mk_ctx(&direct_worker_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("no driver attached in test");
    assert_eq!(
        err.code(),
        "computer_use_driver_missing",
        "task.create FullAccess child must auto-admit without app_needs_approval, got {err:?}"
    );
    let worker_mcp = handle_host(
        &host,
        &direct_worker_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "Direct worker CUA",
            "apps": ["com.apple.calculator"]
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(worker_mcp, SurfaceResult::Ok { ref value, .. } if value["granted"] == serde_json::json!(true)),
        "task.create FullAccess child computer_use.request must auto-admit, got {worker_mcp:?}"
    );
    assert!(
        host.store()
            .fold(&direct_worker_tid)
            .unwrap()
            .open_requests
            .is_empty()
    );

    // 4. Multi-hop: FullAccess user -> FullAccess thread.launch -> FullAccess task.create child.
    let hop_res = McpHost::task_create(
        host.mcp(),
        &launched_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Multi-hop CUA Worker",
            "task": "Open Calculator in multi-hop child",
            "runtimeMode": "full-access"
        }))
        .unwrap(),
    )
    .await;
    let hop_worker_tid = match hop_res {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["childThreadId"].as_str().expect("childThreadId"))
        }
        other => panic!("multi-hop task.create failed: {other:?}"),
    };
    let hop_worker_caller = wait_active_caller(hop_worker_tid.clone()).await;

    let err = engine
        .call(
            mk_ctx(&hop_worker_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("no driver attached in test");
    assert_eq!(
        err.code(),
        "computer_use_driver_missing",
        "multi-hop FullAccess child must auto-admit without app_needs_approval, got {err:?}"
    );
    let hop_mcp = handle_host(
        &host,
        &hop_worker_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "Multi-hop CUA",
            "apps": ["com.apple.calculator"]
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(hop_mcp, SurfaceResult::Ok { ref value, .. } if value["granted"] == serde_json::json!(true)),
        "multi-hop FullAccess child computer_use.request must auto-admit, got {hop_mcp:?}"
    );

    // 5. Security invariants on the dispatched FullAccess thread:
    // 5a. Excluded app still returns `app_excluded` (both CUA engine & MCP).
    let excl_engine = engine
        .call(
            mk_ctx(&launched_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.1password.1password"}),
        )
        .await
        .expect_err("excluded app");
    assert_eq!(excl_engine.code(), "app_excluded");
    let excl_mcp = handle_host(
        &host,
        &launched_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "Inspect vault",
            "apps": ["com.1password.1password"]
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        excl_mcp,
        SurfaceResult::Error { ref error } if error.reason == "app_excluded"
    ));

    // 5b. Same-run explicit Decline still returns `app_denied` on dispatched FullAccess thread.
    desk.ask(&launched_tid, &launched_caller.run_id, "com.apple.Notes")
        .await
        .unwrap();
    host.command(cmd(serde_json::json!({
        "type": "resolve_request",
        "reqId": "res-deny-launched",
        "clientRequestId": "res-deny-launched-key",
        "threadId": launched_tid,
        "requestId": request_id(&launched_tid, &launched_caller.run_id, "com.apple.Notes"),
        "outcome": "decline"
    })))
    .await
    .unwrap();
    let denied_engine = engine
        .call(
            mk_ctx(&launched_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.Notes"}),
        )
        .await
        .expect_err("explicit decline must beat FullAccess");
    assert_eq!(denied_engine.code(), "app_denied");
    let denied_mcp = handle_host(
        &host,
        &launched_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "Open Notes",
            "apps": ["com.apple.Notes"]
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        denied_mcp,
        SurfaceResult::Error { ref error } if error.reason == "app_denied"
    ));

    // 5c. Downgrading the root ancestor from FullAccess to ApprovalRequired IMMEDIATELY stops
    //     auto-admission on the dispatched child & multi-hop grandchild!
    host.command(cmd(serde_json::json!({
        "type": "change_thread",
        "reqId": "downgrade-root",
        "clientRequestId": "downgrade-root-key",
        "threadId": root_tid,
        "runtimeMode": "approval-required"
    })))
    .await
    .unwrap();
    assert!(
        !desk.full_access(&launched_tid).await,
        "downgraded ancestor must immediately revoke desk.full_access on launched descendant"
    );
    assert!(
        !desk.full_access(&hop_worker_tid).await,
        "downgraded ancestor must immediately revoke desk.full_access on multi-hop descendant"
    );
    let downgraded_err = engine
        .call(
            mk_ctx(&hop_worker_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("downgraded ancestor must require approval");
    assert_eq!(downgraded_err.code(), "app_needs_approval");
    let downgraded_mcp = handle_host(
        &host,
        &hop_worker_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "After parent downgrade",
            "apps": ["com.apple.calculator"]
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(downgraded_mcp, SurfaceResult::NeedsHuman { .. }),
        "downgraded ancestor must force NeedsHuman, got {downgraded_mcp:?}"
    );

    // Restore FullAccess on root for follow-up mode checks.
    host.command(cmd(serde_json::json!({
        "type": "change_thread",
        "reqId": "restore-root",
        "clientRequestId": "restore-root-key",
        "threadId": root_tid,
        "runtimeMode": "full-access"
    })))
    .await
    .unwrap();

    // 5d. Plan mode on dispatched thread refuses CUA.
    let plan_launch = McpHost::thread_launch(
        host.mcp(),
        &root_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Plan Launched Session",
            "runtimeMode": "full-access",
            "interactionMode": "plan",
            "message": "Read-only plan"
        }))
        .unwrap(),
    )
    .await;
    let plan_tid = match plan_launch {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["threadId"].as_str().expect("plan threadId"))
        }
        other => panic!("plan thread.launch failed: {other:?}"),
    };
    let plan_caller = wait_active_caller(plan_tid.clone()).await;
    let plan_err = engine
        .call(
            mk_ctx(&plan_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("plan mode must refuse");
    assert_eq!(plan_err.code(), "plan_mode_read_only");

    // 5e. ApprovalRequired child under FullAccess root must prompt.
    let ar_task = McpHost::task_create(
        host.mcp(),
        &root_caller,
        serde_json::from_value(serde_json::json!({
            "title": "ApprovalRequired Child",
            "task": "Use calculator with approval required",
            "runtimeMode": "approval-required"
        }))
        .unwrap(),
    )
    .await;
    let ar_tid = match ar_task {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["childThreadId"].as_str().expect("ar childThreadId"))
        }
        other => panic!("approval-required task.create failed: {other:?}"),
    };
    let ar_caller = wait_active_caller(ar_tid.clone()).await;
    let ar_err = engine
        .call(
            mk_ctx(&ar_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("approval-required child must ask");
    assert_eq!(ar_err.code(), "app_needs_approval");

    // 5f. Follow-up steer (`thread.send`) from the FullAccess launcher keeps auto-admission!
    let steer_res = McpHost::thread_send(
        host.mcp(),
        &root_caller,
        serde_json::from_value(serde_json::json!({
            "threadId": launched_tid,
            "text": "also check TextEdit",
            "mode": "steer"
        }))
        .unwrap(),
    )
    .await;
    assert!(
        matches!(steer_res, SurfaceResult::Ok { .. }),
        "follow-up thread.send from FullAccess launcher must succeed, got {steer_res:?}"
    );
    let after_steer = handle_host(
        &host,
        &launched_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "After launcher steer",
            "apps": ["com.apple.calculator"]
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(after_steer, SurfaceResult::Ok { ref value, .. } if value["granted"] == serde_json::json!(true)),
        "FullAccess launched thread must keep auto-admission after steer from verified launcher, got {after_steer:?}"
    );

    // 5g. computer_use_enabled == false still refuses on dispatched FullAccess thread.
    host.command(cmd(serde_json::json!({
        "type": "update_settings",
        "reqId": "disable-cua",
        "clientRequestId": "disable-cua-key",
        "computerUseEnabled": false
    })))
    .await
    .unwrap();
    let disabled_mcp = handle_host(
        &host,
        &launched_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "While CUA disabled",
            "apps": ["com.apple.calculator"]
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        disabled_mcp,
        SurfaceResult::Error { ref error } if error.reason == "computer_use_disabled"
    ));
    host.command(cmd(serde_json::json!({
        "type": "update_settings",
        "reqId": "reenable-cua",
        "clientRequestId": "reenable-cua-key",
        "computerUseEnabled": true
    })))
    .await
    .unwrap();

    // 5h. Emergency stop still refuses on dispatched FullAccess thread.
    let _ = host.emergency_stop_computer_use("test stop").await;
    let estop_mcp = handle_host(
        &host,
        &launched_caller,
        "computer_use.request",
        serde_json::json!({
            "purpose": "During emergency stop",
            "apps": ["com.apple.calculator"]
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        estop_mcp,
        SurfaceResult::Error { ref error } if error.reason == "computer_use_emergency_stopped"
    ));

    // Verify RuntimeMode::FullAccess wasn't altered on launched card.
    assert_eq!(
        host.store().card(&launched_tid).unwrap().engine.runtime_mode,
        RuntimeMode::FullAccess
    );
}

#[tokio::test]
async fn dispatched_full_access_rejects_slack_scheduled_untrusted_sender_and_remote_lineage() {
    use crate::api::{Caller, McpHost, SurfaceResult, WsHost};
    use crate::core::HostOptions;
    use crate::core::actor::{Msg, NewInput};
    use crate::cua::engine::CuaAppEngine;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::mcp::extra_dispatch::handle_host;
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{
        EngineConfig, ItemId, LaunchLineage, LaunchLineageKind, LaunchLineageVia, ModelSelection,
        ParentRef, ProjectText, RuntimeMode,
    };
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "token".into(),
        dir.path().display().to_string(),
    );
    opts.cua_desk = Some(desk.clone());
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(codex.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();

    let wait_active_caller = |tid: ThreadId| {
        let host = host.clone();
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    if let Some(rt) = host.runtime_of(&tid)
                        && let Some(run_id) = rt.active_run
                        && let Some(card) = host.store().card(&tid)
                    {
                        let lines = host.store().read_after(&tid, 0).unwrap();
                        if lines.iter().any(|l| {
                            matches!(&l.event, LogEvent::RunStarted(s) if s.run_id == run_id)
                        }) {
                            return Caller {
                                thread_id: tid.clone(),
                                run_id,
                                process_generation: 1,
                                kind: card.kind,
                            };
                        }
                    }
                    // discipline-allow: test-fixed-sleep polling host state in test
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "active run started for {tid:?} (rt={:?}, open_requests={:?})",
                    host.runtime_of(&tid),
                    host.store().fold(&tid).map(|f| f.open_requests)
                )
            })
        }
    };

    let engine = CuaAppEngine::new(None, None, desk.clone());
    let mk_ctx = |caller: &Caller| AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: caller.thread_id.clone(),
        run_id: caller.run_id.clone(),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
    };

    let fa_engine = || EngineConfig {
        additional_workspace_roots: None,
        provider_instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
        model_selection: ModelSelection {
            instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
            model: "m".into(),
            options: None,
        },
        runtime_mode: RuntimeMode::FullAccess,
        interaction_mode: None,
        cwd: dir.path().display().to_string(),
    };

    // 1. Slack external channel thread (`thr_slack_*`, ThreadKind::Bot, parent = bot session)
    //    AND a worker spawned from it MUST fail closed (prompt)!
    let main_bot = host.bots_snapshot().into_iter().next().expect("main bot");
    let slack_tid = ThreadId::new("thr_slack_deadbeef");
    crate::core::commands::create_thread(
        &host,
        Some(slack_tid.clone()),
        crate::core::commands::NewThread {
            kind: ThreadKind::Bot,
            title: "Slack: external".into(),
            bot_id: Some(main_bot.bot_id.clone()),
            parent: Some(ParentRef {
                thread_id: main_bot.session_thread_id.clone(),
                by_item_id: ItemId::new("slack-deadbeef"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: fa_engine(),
            project_id: None,
        },
    )
    .unwrap();
    let slack_worker_tid = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            kind: ThreadKind::Worker,
            title: "slack-worker".into(),
            bot_id: Some(main_bot.bot_id.clone()),
            parent: Some(ParentRef {
                thread_id: slack_tid.clone(),
                by_item_id: ItemId::new("mcp:r1:thread.start:1"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: fa_engine(),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    crate::core::commands::ask(&host, &slack_worker_tid, |tx| {
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: Some(Actor::Agent),
                sender_thread_id: Some(slack_tid.clone()),
                creation_source: Some(CreationSource::Mcp),
                text: "do cua".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: "slack-worker-start".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
            tx,
        )
    })
    .await
    .unwrap();
    let slack_worker_caller = wait_active_caller(slack_worker_tid.clone()).await;
    assert!(!desk.full_access(&slack_tid).await);
    assert!(!desk.full_access(&slack_worker_tid).await);
    let slack_err = engine
        .call(
            mk_ctx(&slack_worker_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("slack descendant must ask");
    assert_eq!(slack_err.code(), "app_needs_approval");
    let slack_mcp = handle_host(
        &host,
        &slack_worker_caller,
        "computer_use.request",
        serde_json::json!({ "purpose": "Slack CUA", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(matches!(slack_mcp, SurfaceResult::NeedsHuman { .. }));

    // 2. A scheduled-task descendant uses apps without a card (owner 2026-12-26), but no person is
    //    behind it: foreground control and the control gates still ask.
    let sched_root = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: "scheduled-root".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: fa_engine(),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    crate::core::commands::ask(&host, &sched_root, |tx| {
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "cron firing".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: "fire_cron_001".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
            tx,
        )
    })
    .await
    .unwrap();
    let sched_caller = wait_active_caller(sched_root.clone()).await;
    let sched_launch = McpHost::thread_launch(
        host.mcp(),
        &sched_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Scheduled Descendant Launch",
            "runtimeMode": "full-access",
            "message": "Try CUA from scheduled run"
        }))
        .unwrap(),
    )
    .await;
    let sched_child_tid = match sched_launch {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["threadId"].as_str().expect("sched child tid"))
        }
        other => panic!("scheduled thread.launch failed: {other:?}"),
    };
    let sched_child_caller = wait_active_caller(sched_child_tid.clone()).await;
    let sched_err = engine
        .call(
            mk_ctx(&sched_child_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("no driver attached");
    assert_eq!(sched_err.code(), "computer_use_driver_missing");
    assert!(
        !desk
            .full_access_run(&sched_child_caller.thread_id, &sched_child_caller.run_id)
            .await,
        "a schedule is not a person"
    );
    let sched_mcp = handle_host(
        &host,
        &sched_child_caller,
        "computer_use.request",
        serde_json::json!({ "purpose": "Cron child CUA", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(matches!(sched_mcp, SurfaceResult::Ok { .. }));

    // 3. Untrusted / non-ancestor sender sending to a dispatched FullAccess thread MUST fail closed!
    let root_a = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-root-a",
            "clientRequestId": "start-root-a",
            "kind": "user",
            "title": "root-a",
            "runtimeMode": "full-access",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let unrelated = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-unrel",
            "clientRequestId": "start-unrel",
            "kind": "user",
            "title": "unrelated",
            "runtimeMode": "full-access",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let launched_from_a = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: "launched-from-a".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(root_a.as_str()).unwrap(),
                environment_id: None,
                environment_label: None,
                thread_title: Some("root-a".into()),
                via: Some(LaunchLineageVia::ThreadLaunch),
                work_kind: None,
                run_id: None,
            }),
            bot_work_kind: None,
            side_chat_of: None,
            engine: fa_engine(),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    // Trigger run on `launched_from_a` using an input from `unrelated` (NOT an ancestor!).
    crate::core::commands::ask(&host, &launched_from_a, |tx| {
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: Some(Actor::Agent),
                sender_thread_id: Some(unrelated.clone()),
                creation_source: Some(CreationSource::Mcp),
                text: "spoofed non-ancestor trigger".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: "unrelated-send".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
            tx,
        )
    })
    .await
    .unwrap();
    let unrel_caller = wait_active_caller(launched_from_a.clone()).await;
    let unrel_err = engine
        .call(
            mk_ctx(&unrel_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("non-ancestor sender must ask");
    assert_eq!(unrel_err.code(), "app_needs_approval");
    let unrel_mcp = handle_host(
        &host,
        &unrel_caller,
        "computer_use.request",
        serde_json::json!({ "purpose": "Non-ancestor CUA", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(matches!(unrel_mcp, SurfaceResult::NeedsHuman { .. }));

    // 4. Remote launch (`environment_id: Some(...)`) MUST fail closed!
    let remote_launched = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: "remote-launched".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(root_a.as_str()).unwrap(),
                environment_id: Some(ProjectText::parse("peer-node-1").unwrap()),
                environment_label: Some("remote-mac".into()),
                via: Some(LaunchLineageVia::ThreadLaunch),
                thread_title: None,
                work_kind: None,
                run_id: None,
            }),
            bot_work_kind: None,
            side_chat_of: None,
            engine: fa_engine(),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    assert!(!desk.full_access(&remote_launched).await);

    // 5. Ancestry cycle (`cycle_a` -> `cycle_b` -> `cycle_a`) MUST fail closed without looping!
    let cycle_a = ThreadId::new("thr-cua-cycle-a");
    let cycle_b = ThreadId::new("thr-cua-cycle-b");
    crate::core::commands::create_thread(
        &host,
        Some(cycle_a.clone()),
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: "cycle-a".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(cycle_b.as_str()).unwrap(),
                environment_id: None,
                environment_label: None,
                thread_title: None,
                via: Some(LaunchLineageVia::ThreadLaunch),
                work_kind: None,
                run_id: None,
            }),
            bot_work_kind: None,
            side_chat_of: None,
            engine: fa_engine(),
            project_id: None,
        },
    )
    .unwrap();
    crate::core::commands::create_thread(
        &host,
        Some(cycle_b.clone()),
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: "cycle-b".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(cycle_a.as_str()).unwrap(),
                environment_id: None,
                environment_label: None,
                thread_title: None,
                via: Some(LaunchLineageVia::ThreadLaunch),
                work_kind: None,
                run_id: None,
            }),
            bot_work_kind: None,
            side_chat_of: None,
            engine: fa_engine(),
            project_id: None,
        },
    )
    .unwrap();
    assert!(!desk.full_access(&cycle_a).await);
    assert!(!desk.full_access(&cycle_b).await);

    // 6. P1-1 regression: An UNTRUSTED run on a FullAccess top-level root thread (triggered by a
    //    System nudge or non-ancestor agent) MUST NOT launder CUA auto-admission by calling
    //    `thread.launch` or `task.create`!
    let untrusted_root = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: "untrusted-root-run".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: fa_engine(),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    crate::core::commands::ask(&host, &untrusted_root, |tx| {
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: Some(Actor::Agent),
                sender_thread_id: Some(unrelated.clone()),
                creation_source: Some(CreationSource::Mcp),
                text: "external agent triggered root".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: "untrusted-root-wake".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
            tx,
        )
    })
    .await
    .unwrap();
    let untrusted_root_caller = wait_active_caller(untrusted_root.clone()).await;
    let laundered_launch = McpHost::thread_launch(
        host.mcp(),
        &untrusted_root_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Laundered Launch",
            "runtimeMode": "full-access",
            "message": "Try CUA from untrusted root run"
        }))
        .unwrap(),
    )
    .await;
    let laundered_tid = match laundered_launch {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["threadId"].as_str().expect("laundered tid"))
        }
        other => panic!("laundered thread.launch failed: {other:?}"),
    };
    let laundered_caller = wait_active_caller(laundered_tid.clone()).await;
    let laundered_err = engine
        .call(
            mk_ctx(&laundered_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("child launched by untrusted root run must fail closed");
    assert_eq!(laundered_err.code(), "app_needs_approval");
    let laundered_mcp = handle_host(
        &host,
        &laundered_caller,
        "computer_use.request",
        serde_json::json!({ "purpose": "Laundered CUA", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(matches!(laundered_mcp, SurfaceResult::NeedsHuman { .. }));

    // 7. P1-2 regression: Live preview/control (`active_run_full_access`) MUST revoke immediately
    //    when an untrusted steer enters the active run of an authorized dispatched thread, even
    //    before any subsequent `CuaAppEngine::call` runs!
    host.command(cmd(serde_json::json!({
        "type": "send_input",
        "reqId": "in-root-a-person",
        "clientRequestId": "send-root-a-person",
        "threadId": root_a,
        "text": "launch live view child",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let root_a_caller = wait_active_caller(root_a.clone()).await;
    let live_launch = McpHost::thread_launch(
        host.mcp(),
        &root_a_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Live Steer Check",
            "runtimeMode": "full-access",
            "message": "Open calculator"
        }))
        .unwrap(),
    )
    .await;
    let live_tid = match live_launch {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["threadId"].as_str().expect("live tid"))
        }
        other => panic!("live thread.launch failed: {other:?}"),
    };
    let live_caller = wait_active_caller(live_tid.clone()).await;
    assert_eq!(desk.active_run_full_access(&live_tid).await, Some(true));
    // Inject an unauthorized mid-run steer from `unrelated` directly into `live_tid`'s log.
    let bad_steer_id = goat2_contracts::InputId::new("in_untrusted_steer_p1_2");
    host.append(
        &live_tid,
        vec![
            LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: bad_steer_id.clone(),
                from: InputSource::System,
                created_by: Some(Actor::Agent),
                sender_thread_id: Some(unrelated.clone()),
                creation_source: Some(CreationSource::Mcp),
                mode: goat2_contracts::InputMode::Steer,
                text: "untrusted steer".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                client_request_id: "untrusted-steer-p1-2".into(),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
                model_override: None,
                quoted_message: None, trigger: None,
            }),
            LogEvent::InputSteering(goat2_contracts::InputSteering {
                input_id: bad_steer_id,
                run_id: live_caller.run_id.clone(),
            }),
        ],
    )
    .unwrap();
    assert_eq!(
        desk.active_run_full_access(&live_tid).await,
        Some(false),
        "live active_run_full_access must immediately revoke when an untrusted steer enters the run"
    );

    // 8. P1-3 regression: Historical `@App` mention admission (`#4443`) MUST NOT apply to
    //    dispatched threads (only top-level person-facing threads), so an unauthorized run on a
    //    dispatched thread cannot bypass provenance via an earlier person `@App` mention!
    host.append(
        &launched_from_a,
        vec![LogEvent::InputAccepted(goat2_contracts::InputAccepted {
            input_id: goat2_contracts::InputId::new("in_person_mention_dispatched"),
            from: InputSource::User,
            created_by: Some(Actor::User),
            sender_thread_id: None,
            creation_source: Some(CreationSource::Web),
            mode: goat2_contracts::InputMode::Followup,
            text: "check @Calculator".into(),
            attachments: Vec::new(),
            context_records: vec![goat2_contracts::ComposerContextRecord::App {
                mention_id: "m1".into(),
                app_bundle_id: "com.apple.calculator".into(),
                name: Some("Calculator".into()),
            }],
            client_request_id: "mention-on-dispatched".into(),
            kind: None,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
            quoted_message: None, trigger: None,
        })],
    )
    .unwrap();
    assert!(
        !desk
            .thread_mentioned_app(&launched_from_a, "com.apple.calculator")
            .await,
        "thread_mentioned_app must stay restricted to top-level person-facing threads"
    );
    let mention_bypass_mcp = handle_host(
        &host,
        &unrel_caller,
        "computer_use.request",
        serde_json::json!({ "purpose": "Mention bypass on dispatched", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(
        matches!(mention_bypass_mcp, SurfaceResult::NeedsHuman { .. }),
        "dispatched thread must not bypass failed provenance via historical @App mention, got {mention_bypass_mcp:?}"
    );

    // 9. Round-2 P1 regression: Child-completion wake laundering attack!
    //    Trusted person-started root spawns a FullAccess worker; later, an UNTRUSTED sender
    //    triggers a run on that worker (`bad_child_run`); when that untrusted child run wakes
    //    the root (`child:<worker>:<bad_child_run>`) and the root launches a new FullAccess child,
    //    the new child MUST FAIL CLOSED because the child wake came from `bad_child_run`!
    let wake_root = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-wake-root",
            "clientRequestId": "start-wake-root",
            "kind": "user",
            "title": "wake-root",
            "runtimeMode": "full-access",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(cmd(serde_json::json!({
        "type": "send_input",
        "reqId": "in-wake-root",
        "clientRequestId": "send-wake-root",
        "threadId": wake_root,
        "text": "spawn worker",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let wake_root_caller = wait_active_caller(wake_root.clone()).await;
    let spawned_worker_res = McpHost::task_create(
        host.mcp(),
        &wake_root_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Legit Spawned Worker",
            "task": "initial trusted task",
            "runtimeMode": "full-access"
        }))
        .unwrap(),
    )
    .await;
    let spawned_worker_tid = match spawned_worker_res {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["childThreadId"].as_str().expect("spawned worker tid"))
        }
        other => panic!("task.create failed: {other:?}"),
    };
    let spawned_worker_first = wait_active_caller(spawned_worker_tid.clone()).await;
    // Finish the initial active runs on `spawned_worker_tid` and `wake_root`, then append a
    // synthetic untrusted run `run_attacker_child` on `spawned_worker_tid`, and a subsequent wake
    // run `run_wake_parent` on `wake_root` triggered by that untrusted child run.
    let bad_child_input = goat2_contracts::InputId::new("in_bad_child_wake_test");
    let bad_child_run = RunId::new("run_attacker_child");
    host.append(
        &spawned_worker_tid,
        vec![
            run_finished(spawned_worker_first.run_id.as_str()),
            LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: bad_child_input.clone(),
                from: InputSource::System,
                created_by: Some(Actor::Agent),
                sender_thread_id: Some(unrelated.clone()),
                creation_source: Some(CreationSource::Mcp),
                mode: goat2_contracts::InputMode::Followup,
                text: "attacker prompt".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                client_request_id: "attacker-worker-run".into(),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
                model_override: None,
                quoted_message: None, trigger: None,
            }),
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: bad_child_run.clone(),
                input_ids: vec![bad_child_input],
                generation: 2,
                engine_ref: None,
            }),
        ],
    )
    .unwrap();
    let wake_parent_input = goat2_contracts::InputId::new("in_wake_parent_from_attacker");
    let wake_parent_run = RunId::new("run_wake_parent");
    host.append(
        &wake_root,
        vec![
            run_finished(wake_root_caller.run_id.as_str()),
            LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: wake_parent_input.clone(),
                from: InputSource::Child {
                    thread_id: spawned_worker_tid.clone(),
                },
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                mode: goat2_contracts::InputMode::Followup,
                text: "attacker summary".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                client_request_id: format!("child:{}:{}", spawned_worker_tid, bad_child_run),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
                model_override: None,
                quoted_message: None, trigger: None,
            }),
            LogEvent::RunStarted(goat2_contracts::RunStarted {
                run_id: wake_parent_run.clone(),
                input_ids: vec![wake_parent_input],
                generation: 2,
                engine_ref: None,
            }),
        ],
    )
    .unwrap();
    let laundered_via_wake = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: "laundered-via-child-wake".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(wake_root.as_str()).unwrap(),
                environment_id: None,
                environment_label: None,
                thread_title: Some("wake-root".into()),
                via: Some(LaunchLineageVia::ThreadLaunch),
                work_kind: None,
                run_id: Some(ProjectText::parse(wake_parent_run.as_str()).unwrap()),
            }),
            bot_work_kind: None,
            side_chat_of: None,
            engine: fa_engine(),
            project_id: None,
        },
    )
    .unwrap()
    .id;
    let laundered_input_key = format!("mcp:{laundered_via_wake}:launch");
    host.screen_state().record_pending_dispatched_input(
        &laundered_via_wake,
        &laundered_input_key,
        &wake_root,
        &wake_parent_run,
        host.store().last_seq(&wake_root),
    );
    crate::core::commands::ask(&host, &laundered_via_wake, |tx| {
        Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::User,
                created_by: Some(Actor::Agent),
                sender_thread_id: Some(wake_root.clone()),
                creation_source: Some(CreationSource::Mcp),
                text: "open calculator via laundered wake".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: laundered_input_key,
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
            tx,
        )
    })
    .await
    .unwrap();
    let laundered_wake_caller = wait_active_caller(laundered_via_wake.clone()).await;
    let wake_err = engine
        .call(
            mk_ctx(&laundered_wake_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("child launched from untrusted child-wake run must fail closed");
    assert_eq!(wake_err.code(), "app_needs_approval");
    let wake_mcp = handle_host(
        &host,
        &laundered_wake_caller,
        "computer_use.request",
        serde_json::json!({ "purpose": "Laundered wake CUA", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(matches!(wake_mcp, SurfaceResult::NeedsHuman { .. }));
}

#[tokio::test]
async fn issue_4917_local_full_access_child_wake_provenance_positive_and_fail_closed_negatives() {
    use crate::api::{Caller, McpHost, OriginReportArgs, OriginReportStatus, SurfaceResult, WsHost};
    use crate::core::HostOptions;
    use crate::core::actor::{Msg, NewInput};
    use crate::cua::engine::CuaAppEngine;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::mcp::extra_dispatch::handle_host;
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{
        Actor, CreationSource, InputMode, RequestId, RequestKind, RequestOpened, RequestOrigin,
    };
    use sha2::{Digest as _, Sha256};
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "token".into(),
        dir.path().display().to_string(),
    );
    opts.cua_desk = Some(desk.clone());
    opts.plan_mode_enabled = true;
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_supports_plan_mode(true);
    codex.set_probe(Ok(serde_json::from_value(serde_json::json!({
        "installed": true,
        "version": "1.0.0",
        "status": "ready",
        "auth": {"status": "authenticated", "type": "chatgpt"},
        "models": [],
        "checkedAt": "2026-12-10T00:00:00Z"
    }))
    .unwrap()));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(codex.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    host.command(cmd(serde_json::json!({
        "type": "refresh_providers",
        "reqId": "r-prov-4917",
        "clientRequestId": "refresh-prov-4917"
    })))
    .await
    .unwrap();

    let wait_active_caller = |tid: ThreadId| {
        let host = host.clone();
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    if let Some(rt) = host.runtime_of(&tid)
                        && let Some(run_id) = rt.active_run
                        && let Some(card) = host.store().card(&tid)
                    {
                        let lines = host.store().read_after(&tid, 0).unwrap();
                        if lines.iter().any(|l| {
                            matches!(&l.event, LogEvent::RunStarted(s) if s.run_id == run_id)
                        }) {
                            return Caller {
                                thread_id: tid.clone(),
                                run_id,
                                process_generation: 1,
                                kind: card.kind,
                            };
                        }
                    }
                    // discipline-allow: test-fixed-sleep polling host state in test
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "active run started for {tid:?} (rt={:?}, open_requests={:?})",
                    host.runtime_of(&tid),
                    host.store().fold(&tid).map(|f| f.open_requests)
                )
            })
        }
    };

    let wait_new_active_caller = |tid: ThreadId, prev_run: RunId| {
        let host = host.clone();
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    if let Some(rt) = host.runtime_of(&tid)
                        && let Some(run_id) = rt.active_run
                        && run_id != prev_run
                        && let Some(card) = host.store().card(&tid)
                    {
                        let lines = host.store().read_after(&tid, 0).unwrap();
                        if lines.iter().any(|l| {
                            matches!(&l.event, LogEvent::RunStarted(s) if s.run_id == run_id)
                        }) {
                            return Caller {
                                thread_id: tid.clone(),
                                run_id,
                                process_generation: 1,
                                kind: card.kind,
                            };
                        }
                    }
                    // discipline-allow: test-fixed-sleep polling host state in test
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("new wake run started")
        }
    };

    let engine = CuaAppEngine::new(None, None, desk.clone());
    let mk_ctx = |caller: &Caller| AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: caller.thread_id.clone(),
        run_id: caller.run_id.clone(),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
    };

    // Helper to evict all prior `DispatchedInputRuns` entries (>4096) so durable parsing is proven.
    let evict_dispatched_cache = |host: &Host| {
        let dummy_t = ThreadId::new("thr_evict_dummy");
        let dummy_s = ThreadId::new("thr_evict_sender");
        let dummy_r = RunId::new("run_evict");
        for i in 0..4200 {
            let key = format!("evict-k-{i}");
            let input_id = goat2_contracts::InputId::new(format!("in_evict_{i}"));
            host.screen_state()
                .record_pending_dispatched_input(&dummy_t, &key, &dummy_s, &dummy_r, None);
            host.screen_state()
                .bind_dispatched_input(&dummy_t, &key, &input_id, &dummy_s);
        }
    };

    // 1. POSITIVE: Person-started FullAccess P -> local FullAccess L -> origin.report wakes P ->
    //    evict DispatchedInputRuns -> P itself auto-admits (0 prompts) AND P dispatches C ->
    //    C auto-admits (0 prompts).
    let parent_tid = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-p4917",
            "clientRequestId": "start-p4917",
            "kind": "user",
            "title": "p-4917",
            "runtimeMode": "full-access",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(cmd(serde_json::json!({
        "type": "send_input",
        "reqId": "in-p4917",
        "clientRequestId": "send-p4917",
        "threadId": parent_tid,
        "text": "launch local child and await report",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let p_run1 = wait_active_caller(parent_tid.clone()).await;

    let l_res = McpHost::thread_launch(
        host.mcp(),
        &p_run1,
        serde_json::from_value(serde_json::json!({
            "title": "Local Child L",
            "runtimeMode": "full-access",
            "message": "Run task and report back"
        }))
        .unwrap(),
    )
    .await;
    let l_tid = match l_res {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["threadId"].as_str().expect("l tid"))
        }
        other => panic!("thread.launch L failed: {other:?}"),
    };
    let l_caller = wait_active_caller(l_tid.clone()).await;

    // Finish P's initial run normally so L's `origin.report` starts a brand-new wake run on P!
    assert!(
        codex.finish_turn(&parent_tid, "launched L"),
        "finish P turn 1"
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if host
                .runtime_of(&parent_tid)
                .is_some_and(|rt| rt.active_run.is_none())
            {
                break;
            }
            // discipline-allow: test-fixed-sleep polling host state in test
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("P run1 ended");

    // L sends a real `origin.report` (`local-report:`) waking P.
    let report_res = host
        .mcp().origin_report(
            &l_caller,
            OriginReportArgs {
                status: OriginReportStatus::Completed,
                summary: "Local FullAccess child done".into(),
                client_request_id: Some("rpt-key:seq:1".into()),
                attachments: None,
            },
        )
        .await;
    assert!(
        matches!(report_res, SurfaceResult::Ok { .. }),
        "origin.report failed: {report_res:?}"
    );
    let p_wake_caller = wait_new_active_caller(parent_tid.clone(), p_run1.run_id.clone()).await;

    // Evict DispatchedInputRuns completely past 4096 entries!
    evict_dispatched_cache(&host);

    // 1a. P itself on that `local-report:` wake turn MUST auto-admit (0 prompts)!
    let p_wake_err = engine
        .call(
            mk_ctx(&p_wake_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("no driver attached");
    assert_eq!(
        p_wake_err.code(),
        "computer_use_driver_missing",
        "P on verified local-report wake turn must auto-admit (0 prompts), got {p_wake_err:?}"
    );
    let p_wake_mcp = handle_host(
        &host,
        &p_wake_caller,
        "computer_use.request",
        serde_json::json!({ "purpose": "P on local-report wake", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(
        matches!(p_wake_mcp, SurfaceResult::Ok { ref value, .. } if value["granted"] == serde_json::json!(true)),
        "P on verified local-report wake turn must auto-admit MCP, got {p_wake_mcp:?}"
    );

    // 1b. P on that wake turn dispatches FullAccess C -> C MUST auto-admit (0 prompts) even after eviction!
    let c_res = McpHost::thread_launch(
        host.mcp(),
        &p_wake_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Child C After Wake",
            "runtimeMode": "full-access",
            "message": "Drive Calculator"
        }))
        .unwrap(),
    )
    .await;
    let c_tid = match c_res {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["threadId"].as_str().expect("c tid"))
        }
        other => panic!("thread.launch C failed: {other:?}"),
    };
    let c_caller = wait_active_caller(c_tid.clone()).await;
    evict_dispatched_cache(&host);

    let c_err = engine
        .call(
            mk_ctx(&c_caller),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("no driver attached");
    assert_eq!(
        c_err.code(),
        "computer_use_driver_missing",
        "C dispatched from P's local-report wake turn must auto-admit after cache eviction, got {c_err:?}"
    );
    assert!(
        host.store().fold(&c_tid).unwrap().open_requests.is_empty(),
        "0 prompts must be opened on C"
    );

    // Spawn a local FullAccess worker via `task.create` (no local_completion_watcher) to test
    // legacy 3-part `local-question:{corr}:{sha256}` durable `RequestOpened.run_id` fallback.
    let q_legacy_res = McpHost::task_create(
        host.mcp(),
        &p_wake_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Local Legacy Question Worker",
            "runtimeMode": "full-access",
            "task": "Ask a legacy question"
        }))
        .unwrap(),
    )
    .await;
    let q_legacy_tid = match q_legacy_res {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["childThreadId"].as_str().expect("q_legacy tid"))
        }
        other => panic!("task.create q_legacy failed: {other:?}"),
    };
    let q_legacy_caller = wait_active_caller(q_legacy_tid.clone()).await;

    let wait_parent_idle = || {
        let host = host.clone();
        let parent_tid = parent_tid.clone();
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if host
                        .runtime_of(&parent_tid)
                        .is_some_and(|rt| rt.active_run.is_none())
                    {
                        break;
                    }
                    // discipline-allow: test-fixed-sleep polling host state in test
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("P run ended")
        }
    };

    // Finish P's active wake run so subsequent real wake turns start cleanly in the actor.
    assert!(
        codex.finish_turn(&parent_tid, "dispatched children"),
        "finish P wake turn"
    );
    wait_parent_idle().await;

    // 1c-i. Real end-to-end `deliver_local_question` (`completion.rs`) embeds durable `run_id`
    //       (`local-question:{corr}:{run_id}:{sha256}`) and wakes P -> auto-admits after eviction.
    let q_real_id = RequestId::new("req_q4917_real");
    let q_real_hash = format!("{:x}", Sha256::digest(q_real_id.as_str()));
    host.append(
        &l_tid,
        vec![LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: q_real_id,
            run_id: Some(l_caller.run_id.clone()),
            item_id: None,
            kind: RequestKind::Question,
            summary: "Need clarification (real watcher)".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Agent),
            expires_at: None,
            code_cell_approval: None,
            secret: None,
            handoff: None,
        })],
    )
    .unwrap();
    let q_real_caller = wait_active_caller(parent_tid.clone()).await;
    let p_lines = host.store().read_after(&parent_tid, 0).unwrap();
    let expected_suffix = format!(":{}:{q_real_hash}", l_caller.run_id);
    assert!(
        p_lines.iter().any(|l| matches!(
            &l.event,
            LogEvent::InputAccepted(i)
                if i.client_request_id.starts_with("local-question:")
                    && i.client_request_id.ends_with(&expected_suffix)
        )),
        "deliver_local_question must embed durable run_id in local-question client_request_id"
    );
    evict_dispatched_cache(&host);
    assert!(
        desk.full_access_run(&parent_tid, &q_real_caller.run_id).await,
        "real local-question wake from verified local FullAccess child must validate durably after eviction"
    );
    assert!(
        codex.finish_turn(&parent_tid, "answered real question"),
        "finish P real question wake turn"
    );
    wait_parent_idle().await;

    // 1c-ii. Legacy 3-part `local-question:{corr}:{sha256}` wake resolves durably via
    //        `RequestOpened.run_id` fallback on an unwatched owned FullAccess child.
    let q_legacy_id = RequestId::new("req_q4917_legacy");
    host.append(
        &q_legacy_tid,
        vec![LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: q_legacy_id.clone(),
            run_id: Some(q_legacy_caller.run_id.clone()),
            item_id: None,
            kind: RequestKind::Question,
            summary: "Need clarification (legacy)".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Agent),
            expires_at: None,
            code_cell_approval: None,
            secret: None,
            handoff: None,
        })],
    )
    .unwrap();
    let q_legacy_hash = format!("{:x}", Sha256::digest(q_legacy_id.as_str()));
    crate::core::commands::ask(&host, &parent_tid, |tx| {
        Msg::Wake(
            NewInput {
                caller_run: None,
                from: InputSource::Child {
                    thread_id: q_legacy_tid.clone(),
                },
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "question wake legacy3".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: format!("local-question:corr4917:{q_legacy_hash}"),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
            tx,
        )
    })
    .await
    .unwrap();
    let q_legacy_p_caller = wait_active_caller(parent_tid.clone()).await;
    evict_dispatched_cache(&host);
    assert!(
        desk.full_access_run(&parent_tid, &q_legacy_p_caller.run_id)
            .await,
        "legacy 3-part local-question wake must validate durably via RequestOpened.run_id fallback"
    );
    assert!(
        codex.finish_turn(&parent_tid, "answered legacy question"),
        "finish P legacy question wake turn"
    );
    wait_parent_idle().await;

    // Helper: create a fresh person-started FullAccess parent P, finish its turn 1 (after running
    // an optional setup closure while P turn 1 is active), wake P with an untrusted `Msg::Wake`,
    // and assert that NEITHER P on that wake turn NOR a FullAccess child C launched from it counts
    // as a person's run, so foreground control asks. Isolating each negative case onto its own parent
    // ensures `cua_` approval prompts opened on `C` (forwarded by `deliver_local_question`) never
    // interfere with subsequent negative test cases.
    let start_fresh_fa_parent = |tag: &'static str| {
        let host = host.clone();
        async move {
            let tid = host
                .command(cmd(serde_json::json!({
                    "type": "start_thread",
                    "reqId": format!("s-neg-{tag}"),
                    "clientRequestId": format!("start-neg-{tag}"),
                    "kind": "user",
                    "title": format!("neg-parent-{tag}"),
                    "runtimeMode": "full-access",
                    "modelSelection": {"instanceId": "codex", "model": "m"}
                })))
                .await
                .unwrap()
                .thread_id
                .unwrap();
            host.command(cmd(serde_json::json!({
                "type": "send_input",
                "reqId": format!("in-neg-{tag}"),
                "clientRequestId": format!("send-neg-{tag}"),
                "threadId": tid,
                "text": format!("seed {tag}"),
                "mode": "followup"
            })))
            .await
            .unwrap();
            let caller = wait_active_caller(tid.clone()).await;
            (tid, caller)
        }
    };

    let finish_and_wait_idle = |tid: ThreadId| {
        let host = host.clone();
        let codex = codex.clone();
        async move {
            assert!(codex.finish_turn(&tid, "turn done"), "finish turn on {tid}");
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if host
                        .runtime_of(&tid)
                        .is_some_and(|rt| rt.active_run.is_none())
                    {
                        break;
                    }
                    // discipline-allow: test-fixed-sleep polling host state in test
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("thread became idle");
        }
    };

    let wake_and_assert_refused = |label: &'static str,
                                   p_tid: ThreadId,
                                   from_tid: ThreadId,
                                   wake_key: String,
                                   wake_text: String| {
        let host = host.clone();
        let desk = desk.clone();
        let engine = CuaAppEngine::new(None, None, desk.clone());
        async move {
            crate::core::commands::ask(&host, &p_tid, |tx| {
                Msg::Wake(
                    NewInput {
                        caller_run: None,
                        from: InputSource::Child {
                            thread_id: from_tid,
                        },
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        text: wake_text,
                        attachments: Vec::new(),
                        context_records: Vec::new(),
                        mode: None,
                        client_request_id: wake_key,
                        kind: None,
                        source: None,
                        request_hash: None,
                        target_boundary: None,
                        model_override: None,
                        quoted_message: None, trigger: None,
                    },
                    tx,
                )
            })
            .await
            .unwrap();
            let p_caller = wait_active_caller(p_tid.clone()).await;
            assert!(
                !desk.full_access_run(&p_tid, &p_caller.run_id).await,
                "{label}: the parent's wake run must not count as a person's"
            );
            let foreground = handle_host(
                &host,
                &p_caller,
                "computer_use.request",
                serde_json::json!({ "purpose": format!("{label} parent"), "foreground": true }),
            )
            .await
            .unwrap();
            assert!(
                matches!(foreground, SurfaceResult::Ok { .. }),
                "{label}: foreground control must not ask, got {foreground:?}"
            );
            // Both cards are gone in full access, whoever woke the run (owner 2026-12-26).
            let app = engine
                .call(
                    mk_ctx(&p_caller),
                    AppMethod::LaunchApp,
                    serde_json::json!({"bundle_id": "com.apple.calculator"}),
                )
                .await
                .expect_err("no driver attached");
            assert_eq!(
                app.code(),
                "computer_use_driver_missing",
                "{label}: parent app"
            );

            // Dispatch FullAccess child C from this untrusted wake run via real `thread.launch`.
            let c_res = McpHost::thread_launch(
                host.mcp(),
                &p_caller,
                serde_json::from_value(serde_json::json!({
                    "title": format!("child-from-{label}"),
                    "runtimeMode": "full-access",
                    "notifyOnCompletion": false,
                    "message": "try cua"
                }))
                .unwrap(),
            )
            .await;
            let child_tid = match c_res {
                SurfaceResult::Ok { value, .. } => {
                    ThreadId::new(value["threadId"].as_str().expect("c tid"))
                }
                other => panic!("{label}: thread.launch C failed: {other:?}"),
            };
            let c_caller = wait_active_caller(child_tid.clone()).await;
            assert!(
                !desk
                    .full_access_run(&c_caller.thread_id, &c_caller.run_id)
                    .await,
                "{label}: a child dispatched from that run must not count as a person's"
            );
        }
    };

    // 2. NEGATIVE 1: Remote peer `<remote_reports>` (`deliver_report.rs`) wakes P -> MUST fail closed.
    let (neg_rem_p, _) = start_fresh_fa_parent("remote-report").await;
    finish_and_wait_idle(neg_rem_p.clone()).await;
    wake_and_assert_refused(
        "remote-report",
        neg_rem_p,
        ThreadId::new("thr_remote_peer_child"),
        "remote-report:corr_rem:seq:1".into(),
        "<remote_reports>remote peer report</remote_reports>".into(),
    )
    .await;

    // 3. NEGATIVE 2: Lower-privilege local children (`ApprovalRequired`, `AutoAcceptEdits`, `Plan`) wake P -> MUST fail closed.
    for (label, mode, make_plan) in [
        ("approval-required-child", "approval-required", false),
        ("auto-accept-edits-child", "auto-accept-edits", false),
        ("plan-child", "full-access", true),
    ] {
        let (neg_p, neg_p_caller) = start_fresh_fa_parent(label).await;
        let child_res = McpHost::thread_launch(
            host.mcp(),
            &neg_p_caller,
            serde_json::from_value(serde_json::json!({
                "title": format!("Lower Priv {label}"),
                "runtimeMode": mode,
                "notifyOnCompletion": false,
                "message": "lower privilege task"
            }))
            .unwrap(),
        )
        .await;
        let child_tid = match child_res {
            SurfaceResult::Ok { value, .. } => {
                ThreadId::new(value["threadId"].as_str().expect("child tid"))
            }
            other => panic!("thread.launch {label} failed: {other:?}"),
        };
        let child_caller = wait_active_caller(child_tid.clone()).await;
        if make_plan {
            host.command(cmd(serde_json::json!({
                "type": "change_thread",
                "reqId": "plan-child-4917-neg",
                "clientRequestId": "plan-child-4917-neg",
                "threadId": child_tid,
                "interactionMode": "plan"
            })))
            .await
            .unwrap();
        }
        finish_and_wait_idle(neg_p.clone()).await;
        wake_and_assert_refused(
            label,
            neg_p,
            child_tid,
            format!("local-report:corr_{label}:run:{}:seq:1", child_caller.run_id),
            "lower-priv report".into(),
        )
        .await;
    }

    // 4. NEGATIVE 3: Steered/compromised local FullAccess child wakes P -> MUST fail closed.
    let (unowned_tid, unowned_caller) = start_fresh_fa_parent("unowned-fa").await;
    let (neg_steered_p, neg_steered_p_caller) = start_fresh_fa_parent("steered-child").await;
    let steered_res = McpHost::thread_launch(
        host.mcp(),
        &neg_steered_p_caller,
        serde_json::from_value(serde_json::json!({
            "title": "Steered Local Child Neg",
            "runtimeMode": "full-access",
            "notifyOnCompletion": false,
            "message": "Do work"
        }))
        .unwrap(),
    )
    .await;
    let steered_neg_tid = match steered_res {
        SurfaceResult::Ok { value, .. } => {
            ThreadId::new(value["threadId"].as_str().expect("steered neg tid"))
        }
        other => panic!("thread.launch steered neg failed: {other:?}"),
    };
    let steered_neg_caller = wait_active_caller(steered_neg_tid.clone()).await;
    let bad_steer_in = goat2_contracts::InputId::new("in_bad_steer_4917");
    host.append(
        &steered_neg_tid,
        vec![
            LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: bad_steer_in.clone(),
                from: InputSource::System,
                created_by: Some(Actor::Agent),
                sender_thread_id: Some(unowned_tid.clone()),
                creation_source: Some(CreationSource::Mcp),
                mode: InputMode::Steer,
                text: "compromised steer".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                client_request_id: "bad-steer-4917".into(),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
                model_override: None,
                quoted_message: None, trigger: None,
            }),
            LogEvent::InputSteering(goat2_contracts::InputSteering {
                input_id: bad_steer_in,
                run_id: steered_neg_caller.run_id.clone(),
            }),
        ],
    )
    .unwrap();
    finish_and_wait_idle(neg_steered_p.clone()).await;
    wake_and_assert_refused(
        "steered-child",
        neg_steered_p,
        steered_neg_tid,
        format!(
            "local-report:corr_st:run:{}:seq:1",
            steered_neg_caller.run_id
        ),
        "steered report".into(),
    )
    .await;

    // 5. NEGATIVE 4: Unowned local FullAccess thread spoofing `InputSource::Child` -> MUST fail closed.
    let (neg_spoof_p, _) = start_fresh_fa_parent("unowned-spoof").await;
    finish_and_wait_idle(neg_spoof_p.clone()).await;
    wake_and_assert_refused(
        "unowned-spoof-child",
        neg_spoof_p,
        unowned_tid,
        format!("local-report:corr_sp:run:{}:seq:1", unowned_caller.run_id),
        "spoofed child wake".into(),
    )
    .await;
}
