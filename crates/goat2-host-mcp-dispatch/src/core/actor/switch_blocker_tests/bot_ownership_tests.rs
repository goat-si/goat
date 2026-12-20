#[tokio::test]
async fn resolve_owning_bot_walks_launched_by_ancestors_and_enforces_mcp_isolation() {
    use crate::api::{
        Caller, ErrorCode, McpHost, MemoryForgetArgs, MemoryReadArgs, MemoryRememberArgs,
        MemorySearchArgs, SurfaceResult, WsHost,
    };
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, LaunchLineage, LaunchLineageKind, MemoryScope, ModelSelection, ProjectText,
        ProviderInstanceId, RuntimeMode,
    };

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- SHARED_LAUNCH_SECRET_99.\n").unwrap();
    std::fs::write(
        mem_root.join("projects/alpha.md"),
        "## Current\n- Shared alpha SHARED_LAUNCH_SECRET_99.\n",
    )
    .unwrap();

    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let main = host.bots_snapshot()[0].clone();
    crate::bot::commands::set_bot_exclude_shared_memory(&host, &main.bot_id, true)
        .await
        .expect("isolate bot");
    let v2_bot_path = crate::bot::notes::v2_notes_path(dir.path(), main.bot_id.as_str());
    std::fs::create_dir_all(v2_bot_path.parent().unwrap()).unwrap();
    std::fs::write(
        &v2_bot_path,
        "## Current\n- Bot-only SHARED_LAUNCH_SECRET_99.\n",
    )
    .unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();

    // 1. Create a Worker under the isolated bot.
    let worker_tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "iso-worker-launch-1".into(),
            interaction_mode: None,
            kind: ThreadKind::Worker,
            title: Some("Bot worker".into()),
            bot_id: None,
            parent: Some(main.session_thread_id.clone()),
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("worker thread id");

    // 2. Synthesize a top-level User thread card whose `launched_by` points to that worker
    //    (multi-hop: launched User thread -> Worker -> isolated Bot).
    let launched_tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r2".into(),
            client_request_id: "iso-launched-1".into(),
            interaction_mode: None,
            kind: ThreadKind::User,
            title: Some("Launched by bot worker".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("launched thread id");

    let mut launched_card = host.store().card(&launched_tid).expect("launched card");
    launched_card.launched_by = Some(LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse(worker_tid.as_str()).unwrap(),
        environment_id: None,
        environment_label: None,
        thread_title: Some("Bot worker".into()),
        via: None,
        work_kind: None,
        run_id: None,
    });

    let resolved = resolve_owning_bot(&host, &launched_card)
        .expect("launched_by chain must resolve owning isolated bot");
    assert_eq!(resolved.bot_id, main.bot_id);
    assert!(resolved.exclude_shared_memory);

    // 3. Cycle protection: self-referential `launched_by` terminates cleanly without looping.
    let mut cyclic_card = launched_card.clone();
    cyclic_card.launched_by = Some(LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse(cyclic_card.id.as_str()).unwrap(),
        environment_id: None,
        environment_label: None,
        thread_title: None,
        via: None,
        work_kind: None,
        run_id: None,
    });
    assert!(resolve_owning_bot(&host, &cyclic_card).is_none());

    // 4. Verify live `Host::memory_*` MCP ops enforce the resolved bot isolation!
    let bot_caller = Caller {
        thread_id: main.session_thread_id.clone(),
        run_id: RunId::new("run-bot-mcp"),
        process_generation: 1,
        kind: ThreadKind::Bot,
    };
    let read_shared = host
        .mcp()
        .memory_read(
            &bot_caller,
            MemoryReadArgs {
                path: "USER.md".into(),
                include_history: Some(false),
            },
        )
        .await;
    assert!(matches!(
        read_shared,
        SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
    ));

    let remember_shared = host
        .mcp()
        .memory_remember(
            &bot_caller,
            MemoryRememberArgs {
                scope: MemoryScope::User,
                text: "Should be denied".into(),
                memory_id: None,
                project_key: None,
                source_id: None,
                provenance: None,
                client_request_id: None,
                category: None,
                subject: None,
                entity_kind: None,
                due: None,
                status: None,
            },
        )
        .await;
    assert!(matches!(
        remember_shared,
        SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
    ));

    let forget_unscoped = host
        .mcp()
        .memory_forget(
            &bot_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: Some("SHARED_LAUNCH_SECRET_99".into()),
                source_id: None,
                path: None,
                client_request_id: None,
            },
        )
        .await;
    assert!(matches!(
        forget_unscoped,
        SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
    ));

    let search = host
        .mcp()
        .memory_search(
            &bot_caller,
            MemorySearchArgs {
                query: "SHARED_LAUNCH_SECRET_99".into(),
                scope_environment_id: None,
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(10),
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = search else {
        panic!("expected ok search, got {search:?}");
    };
    let res: goat2_contracts::MemorySearchResult = serde_json::from_value(value).unwrap();
    assert_eq!(res.hits.len(), 1);
    assert!(
        res.hits[0]
            .path
            .starts_with(&format!("bots/{}/", main.bot_id))
    );

    // Regression check for R2-P1-1: a Worker thread spawned by an ordinary User thread MUST
    // keep access to shared memory (not fail closed as an orphaned bot), whereas an orphaned
    // Worker whose card names a deleted bot_id MUST fail closed!
    let user_parent_tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r-up".into(),
            client_request_id: "user-parent-1".into(),
            interaction_mode: None,
            kind: ThreadKind::User,
            title: Some("User parent".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("user parent tid");

    let user_worker_tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r-uw".into(),
            client_request_id: "user-worker-1".into(),
            interaction_mode: None,
            kind: ThreadKind::Worker,
            title: Some("User worker".into()),
            bot_id: None,
            parent: Some(user_parent_tid.clone()),
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("user worker tid");

    let user_worker_card = host
        .store()
        .card(&user_worker_tid)
        .expect("user worker card");
    assert!(matches!(
        resolve_owning_bot_status(&host, &user_worker_card),
        OwningBotResolution::NotABot
    ));
    let user_worker_caller = Caller {
        thread_id: user_worker_tid,
        run_id: RunId::new("run-user-worker"),
        process_generation: 1,
        kind: ThreadKind::Worker,
    };
    std::fs::write(
        host.secrets_state()
            .memory()
            .memory_root()
            .join("MEMORY.md"),
        "# Global Operating Rules\n- Shared rule visible to user workers.\n",
    )
    .unwrap();
    let uw_read = host
        .mcp()
        .memory_read(
            &user_worker_caller,
            MemoryReadArgs {
                path: "MEMORY.md".into(),
                include_history: Some(false),
            },
        )
        .await;
    assert!(
        matches!(uw_read, SurfaceResult::Ok { .. }),
        "worker started by an ordinary User thread must retain shared memory access: {uw_read:?}"
    );

    let orphaned_bot_worker_tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            attachments: None,
            machine: None,
            req_id: "r-obw".into(),
            client_request_id: "orphan-bot-worker-1".into(),
            interaction_mode: None,
            kind: ThreadKind::Worker,
            title: Some("Orphaned bot worker".into()),
            bot_id: Some(goat2_contracts::BotId::new("bot_deleted_ghost")),
            parent: Some(user_parent_tid),
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .expect("orphaned bot worker tid");

    let orphaned_card = host
        .store()
        .card(&orphaned_bot_worker_tid)
        .expect("orphaned card");
    assert!(matches!(
        resolve_owning_bot_status(&host, &orphaned_card),
        OwningBotResolution::OrphanedBot
    ));
    let orphaned_caller = Caller {
        thread_id: orphaned_bot_worker_tid,
        run_id: RunId::new("run-orphan"),
        process_generation: 1,
        kind: ThreadKind::Worker,
    };
    let orphan_read = host
        .mcp()
        .memory_read(
            &orphaned_caller,
            MemoryReadArgs {
                path: "MEMORY.md".into(),
                include_history: Some(false),
            },
        )
        .await;
    assert!(
        matches!(
            orphan_read,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
        ),
        "orphaned bot worker must fail closed on shared memory: {orphan_read:?}"
    );

    host.shutdown().await;
}
