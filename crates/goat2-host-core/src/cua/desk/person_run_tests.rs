// Included by desk/tests.rs: one mod tests, so test paths stay cua::desk::tests::*.

/// Owner 2026-12-06 (IMG_3251): a person who messages their bot (main or member) and asks
/// for Computer Use gets the full-access auto-admit a top-level person thread gets. A run on
/// that same bot thread that no person started (a schedule, a wake, an agent's send, a
/// child's report), a worker under the bot, Plan mode, an excluded app and a same-run
/// Decline still stop.
#[tokio::test]
async fn full_access_bot_thread_auto_admits_person_runs_only() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::core::actor::{Msg, NewInput};
    use crate::cua::engine::CuaAppEngine;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::RuntimeMode;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_desk = Some(desk.clone());
    opts.plan_mode_enabled = true;
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_supports_plan_mode(true);
    codex.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(codex),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    host.command(cmd(
        serde_json::json!({"type":"refresh_providers","reqId":"r","clientRequestId":"refresh"}),
    ))
    .await
    .unwrap();

    let new_bot = |key: &'static str| {
        let host = host.clone();
        async move {
            let reply = host
                .command(goat2_contracts::ClientFrame::CreateBot {
                    runtime_mode: None,
                    final_confirm: None,
                    machine: None,
                    req_id: format!("req-{key}"),
                    client_request_id: format!("cid-{key}"),
                    name: format!("Bot {key}"),
                    purpose: "CUA test".into(),
                    face: goat2_contracts::BotFace {
                        shape: "circle".into(),
                        color: "#225588".into(),
                        goat: false, image_url: None, image_crop: None,
                    },
                    model_selection: goat2_contracts::ModelSelection {
                        instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
                        model: "m".into(),
                        options: None,
                    },
                    approved_fallbacks: None,
                })
                .await
                .expect("create bot");
            let bot = host
                .bot(&reply.bot_id.expect("bot id"))
                .expect("bot exists");
            let card = host.store().card(&bot.session_thread_id).unwrap();
            // A bot's thread is top-level and starts in full access (docs/DECISIONS.md).
            assert_eq!(card.kind, ThreadKind::Bot);
            assert!(card.parent.is_none());
            assert_eq!(card.engine.runtime_mode, RuntimeMode::FullAccess);
            bot.session_thread_id
        }
    };
    let wait_run = |tid: ThreadId| {
        let host = host.clone();
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let lines = host.store().read_after(&tid, 0).unwrap();
                    if let Some(run) = lines.iter().find_map(|l| match &l.event {
                        LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                        _ => None,
                    }) && host.runtime_of(&tid).and_then(|rt| rt.active_run).is_some()
                    {
                        return run;
                    }
                    // discipline-allow: test-fixed-sleep moved unchanged from cua/desk.rs
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("run started")
        }
    };
    let person_send = |tid: ThreadId, key: &'static str| {
        let host = host.clone();
        async move {
            host.command(cmd(serde_json::json!({
                "type": "send_input",
                "reqId": format!("in-{key}"),
                "clientRequestId": format!("send-{key}"),
                "threadId": tid,
                "text": "open Calendar and find 493",
                "mode": "followup"
            })))
            .await
            .unwrap();
        }
    };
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
    let launch = |thread: &ThreadId, run: &RunId, app: &str| {
        engine.call(
            mk_ctx(thread, run),
            AppMethod::LaunchApp,
            serde_json::json!({ "bundle_id": app }),
        )
    };

    // 1) The person's message on the bot's thread: Calendar is admitted with 0 approvals.
    let bot = new_bot("person").await;
    person_send(bot.clone(), "person").await;
    let run = wait_run(bot.clone()).await;
    assert!(desk.person_started(&bot, &run).await);
    assert!(desk.full_access(&bot).await);
    let err = launch(&bot, &run, "com.apple.iCal")
        .await
        .expect_err("no driver attached");
    assert_eq!(
        err.code(),
        "computer_use_driver_missing",
        "a person's full-access bot run must skip app approval: {err:?}"
    );
    assert!(host.store().fold(&bot).unwrap().open_requests.is_empty());

    // Excluded apps stay refused on the bot's thread.
    let err = launch(&bot, &run, "com.1password.1password")
        .await
        .expect_err("excluded app");
    assert_eq!(err.code(), "app_excluded");

    // A same-run Decline beats full access on the bot's thread.
    desk.ask(&bot, &run, "com.apple.TextEdit").await.unwrap();
    host.command(cmd(serde_json::json!({
        "type": "resolve_request",
        "reqId": "res-bot-deny",
        "clientRequestId": "res-bot-deny-key",
        "threadId": bot,
        "requestId": request_id(&bot, &run, "com.apple.TextEdit"),
        "outcome": "decline"
    })))
    .await
    .unwrap();
    let err = launch(&bot, &run, "com.apple.TextEdit")
        .await
        .expect_err("declined");
    assert_eq!(err.code(), "app_denied");

    // 2) Runs on a bot's thread that no person started use apps without a card too (owner
    //    2026-12-26), unless the input comes from a thread that cannot be judged.
    let not_person: [(&'static str, &'static str, NewInput); 3] = [
        (
            "scheduled",
            "computer_use_driver_missing",
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "scheduled: open Calendar".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: "wake-scheduled".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
        ),
        (
            "agent",
            "app_needs_approval",
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: Some(Actor::Agent),
                sender_thread_id: Some(ThreadId::new("other-agent")),
                creation_source: Some(CreationSource::Mcp),
                text: "agent: open Calendar".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: "wake-agent".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
        ),
        (
            "child",
            "computer_use_driver_missing",
            NewInput {
                caller_run: None,
                from: InputSource::Child {
                    thread_id: ThreadId::new("child-of-bot"),
                },
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "child reported".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: None,
                client_request_id: "wake-child".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None, trigger: None,
            },
        ),
    ];
    for (key, expected, input) in not_person {
        let tid = new_bot(key).await;
        crate::core::commands::ask(&host, &tid, |tx| Msg::Input(input, tx))
            .await
            .expect("input accepted");
        let run = wait_run(tid.clone()).await;
        assert!(
            !desk.person_started(&tid, &run).await,
            "{key} run must not be person-started"
        );
        let err = launch(&tid, &run, "com.apple.iCal")
            .await
            .expect_err("no driver attached");
        assert_eq!(err.code(), expected, "{key} run");
    }

    // 3) A FullAccess worker under the FullAccess local-owner bot auto-admits (owner 2026-12-10),
    //    while an ApprovalRequired worker under the bot still asks.
    let worker = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-bot-worker",
            "clientRequestId": "start-bot-worker",
            "kind": "worker",
            "parent": bot,
            "title": "bot-worker",
            "runtimeMode": "full-access",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    person_send(worker.clone(), "bot-worker").await;
    let worker_run = wait_run(worker.clone()).await;
    assert!(desk.full_access(&worker).await);
    assert!(!desk.person_started(&worker, &worker_run).await);
    let err = launch(&worker, &worker_run, "com.apple.iCal")
        .await
        .expect_err("no driver attached");
    assert_eq!(err.code(), "computer_use_driver_missing");

    let ar_worker = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "s-bot-ar-worker",
            "clientRequestId": "start-bot-ar-worker",
            "kind": "worker",
            "parent": bot,
            "title": "bot-ar-worker",
            "runtimeMode": "approval-required",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    person_send(ar_worker.clone(), "bot-ar-worker").await;
    let ar_worker_run = wait_run(ar_worker.clone()).await;
    assert!(!desk.full_access(&ar_worker).await);
    let err = launch(&ar_worker, &ar_worker_run, "com.apple.iCal")
        .await
        .expect_err("needs approval");
    assert_eq!(err.code(), "app_needs_approval");

    // 4) Plan mode on a full-access bot thread refuses Computer Use.
    let mut engine_cfg = host.store().card(&bot).unwrap().engine;
    engine_cfg.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Plan);
    let plan = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            kind: ThreadKind::Bot,
            title: "plan bot".into(),
            bot_id: Some(goat2_contracts::BotId::new("bot_plan_probe")),
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: engine_cfg,
            project_id: None,
        },
    )
    .unwrap()
    .id;
    person_send(plan.clone(), "plan-bot").await;
    let plan_run = wait_run(plan.clone()).await;
    assert!(!desk.full_access(&plan).await);
    let err = launch(&plan, &plan_run, "com.apple.iCal")
        .await
        .expect_err("plan mode");
    assert_eq!(err.code(), "plan_mode_read_only");
}

#[test]
fn code_cell_cua_approval_never_escalates_to_always_allowed_in_desk() {
    let t = ThreadId::new("t-cc");
    let run = RunId::new("r1");
    let app = "com.apple.TextEdit";
    let base = request_id(&t, &run, app);
    let revoke_base = revoke_request_base(&t, app);

    let mut open_ev = opened_app(base.clone(), Some("r1"), RequestOrigin::Engine, app);
    if let LogEvent::RequestOpened(ref mut o) = open_ev {
        o.code_cell_approval = Some(Box::new(goat2_contracts::CodeCellApprovalMeta {
            cell_id: "cell-0".to_owned(),
            lineage_id: "lin-1".to_owned(),
            blocked_step: 0,
            blocked_path: "computer_use.request".to_owned(),
            blocked_line: Some(1),
            blocked_args_summary: Some("{}".to_owned()),
            completed_steps: Vec::new(),
            script_blob_id: None,
        }));
    }
    let events = [
        open_ev,
        resolved(base.clone(), RequestOutcome::AcceptForSession),
    ];

    assert!(
        always_allowed_apps_in(events.iter(), &t).is_empty(),
        "code_cell_approval CUA request must never enter always_allowed_apps_in"
    );
    assert!(
        !always_allowed_in(events.iter(), &t, app),
        "code_cell_approval CUA request must never satisfy always_allowed_in"
    );
    assert_eq!(
        request_state_in(events.iter(), &base, Some(&revoke_base), true),
        RequestState::ClosedAt(0),
        "AcceptForSession on code_cell_approval CUA request must not decide AllowOnce/AlwaysAllow"
    );
}

#[tokio::test]
async fn cua_engine_refuses_plan_mode_and_respects_deny_and_person_started_under_full_access() {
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
    opts.plan_mode_enabled = true;
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    codex.set_supports_plan_mode(true);
    codex.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(codex),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let cmd = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    host.command(cmd(
        serde_json::json!({"type":"refresh_providers","reqId":"r","clientRequestId":"refresh"}),
    ))
    .await
    .unwrap();

    let wait_run = |tid: ThreadId| {
        let host = host.clone();
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let lines = host.store().read_after(&tid, 0).unwrap();
                    if let Some(run) = lines.iter().find_map(|l| match &l.event {
                        LogEvent::RunStarted(s) => Some(s.run_id.clone()),
                        _ => None,
                    }) && host.runtime_of(&tid).and_then(|rt| rt.active_run).is_some()
                    {
                        return run;
                    }
                    // discipline-allow: test-fixed-sleep moved unchanged from cua/desk.rs
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("run started")
        }
    };

    // 1) Plan mode under FullAccess -> hard-refused with plan_mode_read_only.
    let plan_tid = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "p1",
            "clientRequestId": "plan-start",
            "kind": "user",
            "title": "plan",
            "runtimeMode": "full-access",
            "interactionMode": "plan",
            "modelSelection": {
                "instanceId": "codex",
                "model": "m",
                "options": [{"id": "interactionMode", "value": "plan"}]
            }
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(cmd(serde_json::json!({
        "type": "send_input",
        "reqId": "p2",
        "clientRequestId": "plan-send",
        "threadId": plan_tid,
        "text": "plan work",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let plan_run = wait_run(plan_tid.clone()).await;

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
    let plan_err = engine
        .call(
            mk_ctx(&plan_tid, &plan_run),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("plan mode must refuse CUA");
    assert_eq!(plan_err.code(), "plan_mode_read_only");

    // 2) FullAccess person run with explicit Decline -> app_denied.
    let fa_tid = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "fa1",
            "clientRequestId": "fa-deny-start",
            "kind": "user",
            "title": "fa-deny",
            "runtimeMode": "full-access",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.command(cmd(serde_json::json!({
        "type": "send_input",
        "reqId": "fa2",
        "clientRequestId": "fa-deny-send",
        "threadId": fa_tid,
        "text": "use calc",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let fa_run = wait_run(fa_tid.clone()).await;
    let deny_id = request_id(&fa_tid, &fa_run, "com.apple.calculator");
    host.append(
        &fa_tid,
        vec![
            opened_app(
                deny_id.clone(),
                Some(fa_run.as_str()),
                RequestOrigin::Engine,
                "com.apple.calculator",
            ),
            resolved(deny_id, RequestOutcome::Decline),
        ],
    )
    .unwrap();
    let denied_err = engine
        .call(
            mk_ctx(&fa_tid, &fa_run),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("explicit deny must hold in FullAccess");
    assert_eq!(denied_err.code(), "app_denied");

    // 3) Worker thread under a non-FullAccess parent -> app_needs_approval (no auto-admit).
    let ar_parent_tid = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "ar-p1",
            "clientRequestId": "ar-parent-start",
            "kind": "user",
            "title": "ar-parent",
            "runtimeMode": "approval-required",
            "modelSelection": {"instanceId": "codex", "model": "m"}
        })))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let worker_tid = host
        .command(cmd(serde_json::json!({
            "type": "start_thread",
            "reqId": "w1",
            "clientRequestId": "worker-fa-start",
            "kind": "worker",
            "parent": ar_parent_tid,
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
        "reqId": "w2",
        "clientRequestId": "worker-fa-send",
        "threadId": worker_tid,
        "text": "worker calc",
        "mode": "followup"
    })))
    .await
    .unwrap();
    let worker_run = wait_run(worker_tid.clone()).await;
    let worker_err = engine
        .call(
            mk_ctx(&worker_tid, &worker_run),
            AppMethod::LaunchApp,
            serde_json::json!({"bundle_id": "com.apple.calculator"}),
        )
        .await
        .expect_err("worker under non-FullAccess parent must ask approval");
    assert_eq!(worker_err.code(), "app_needs_approval");
}
