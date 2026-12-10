// Included by desk/tests.rs: one mod tests, so test paths stay cua::desk::tests::*.

#[tokio::test]
async fn dispatched_full_access_thread_launch_and_task_create_auto_admit_zero_prompts() {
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
            .expect("active run started")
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
        &host,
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
        &host,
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
        &host,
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
        &host,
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
        &host,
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
        &host,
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
            .expect("active run started")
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

    // 2. Scheduled-task descendant MUST fail closed (prompt) even when FullAccess!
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
            },
            tx,
        )
    })
    .await
    .unwrap();
    let sched_caller = wait_active_caller(sched_root.clone()).await;
    let sched_launch = McpHost::thread_launch(
        &host,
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
        .expect_err("scheduled descendant must ask");
    assert_eq!(sched_err.code(), "app_needs_approval");
    let sched_mcp = handle_host(
        &host,
        &sched_child_caller,
        "computer_use.request",
        serde_json::json!({ "purpose": "Cron child CUA", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(matches!(sched_mcp, SurfaceResult::NeedsHuman { .. }));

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
            },
            tx,
        )
    })
    .await
    .unwrap();
    let untrusted_root_caller = wait_active_caller(untrusted_root.clone()).await;
    let laundered_launch = McpHost::thread_launch(
        &host,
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
        &host,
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
        &host,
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
    host.inner.screen.record_pending_dispatched_input(
        &laundered_via_wake,
        &laundered_input_key,
        &wake_root,
        &wake_parent_run,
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
