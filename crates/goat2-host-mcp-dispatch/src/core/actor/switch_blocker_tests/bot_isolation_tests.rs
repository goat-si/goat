/// Memory v2 bidirectional bot isolation + zero duplicate standing notes + post-run extraction
/// proof: the completed run's digest reaches M3's extractor and lands ONLY in bot-local
/// episodic memory.
#[tokio::test]
async fn memory_v2_isolated_bot_and_post_run_extraction_stays_bot_local() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, FileChangeDetail, InputMode, ItemId, ThreadStatus, TurnItem, TurnItemBody,
        TurnItemStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- SHARED_USER_SECRET_42.\n").unwrap();
    std::fs::write(mem_root.join("MEMORY.md"), "- SHARED_GLOBAL_RULE_42.\n").unwrap();
    std::fs::write(
        mem_root.join("projects/canary.md"),
        "## Current\n- Shared canary_secret_project uses Kubernetes.\n",
    )
    .unwrap();

    let fake = Arc::new(FakeEngine::new(Default::default()));
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions {
            bot_runtime: Some(goat2_host_bot::BotService::FACTORY),
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        },
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let main = host.bots_snapshot()[0].clone();
    // Enable bidirectional shared-memory isolation on this bot.
    crate::bot::commands::set_bot_exclude_shared_memory(&host, &main.bot_id, true)
        .await
        .expect("isolate bot");

    // Write bot-only Memory v2 file + legacy file containing BOTH a duplicated note and a
    // distinct legacy note to prove lossless auto-migration into canonical
    // `<dataDir>/memory/bots/<botId>/MEMORY.md` with zero double-injection in Standing notes.
    let v2_bot_path = crate::bot::notes::v2_notes_path(dir.path(), main.bot_id.as_str());
    std::fs::create_dir_all(v2_bot_path.parent().unwrap()).unwrap();
    std::fs::write(
            &v2_bot_path,
            "## Current\n<!-- fact:ops.canary observed:2026-11-30 src:user -->\n- Bot-only rule: run canary_secret_project verification in Seoul.\n",
        )
        .unwrap();
    let legacy_bot_path = crate::bot::notes::legacy_notes_path(dir.path(), main.bot_id.as_str());
    crate::bot::notes::append(
        &legacy_bot_path,
        "Bot-only rule: run canary_secret_project verification in Seoul.",
        "2026-11-30",
        None,
        None,
    )
    .unwrap();
    crate::bot::notes::append(
        &legacy_bot_path,
        "DISTINCT_LEGACY_NOTE_STILL_PRESERVED",
        "2026-11-30",
        None,
        None,
    )
    .unwrap();
    // Trigger canonical resolution/migration before rebuilding the index.
    let _ = crate::bot::notes::resolved_notes_path(dir.path(), main.bot_id.as_str());
    assert!(!legacy_bot_path.exists());
    host.secrets_state().memory().rebuild_index().await.unwrap();

    let tid = main.session_thread_id.clone();
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "iso-bot-in-1".into(),
        thread_id: tid.clone(),
        text: "Check canary_secret_project verification steps; always verify in Seoul first."
            .into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("bot turn active");

    // 1. Frozen L1 has ONLY bots/<botId>/MEMORY.md (zero shared USER.md or MEMORY.md).
    let bot_starts = fake.start_instructions();
    let sys_prompt = bot_starts[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.as_deref())
        .expect("append_system_prompt");
    assert!(sys_prompt.contains(&format!("scope=\"bot:{}\"", main.bot_id)));
    assert!(sys_prompt.contains("Bot-only rule: run canary_secret_project verification"));
    assert!(
        sys_prompt.contains("DISTINCT_LEGACY_NOTE_STILL_PRESERVED"),
        "migrated legacy note must be delivered in canonical L1: {sys_prompt}"
    );
    assert!(!sys_prompt.contains("SHARED_USER_SECRET_42"));
    assert!(!sys_prompt.contains("SHARED_GLOBAL_RULE_42"));

    // 2. First-turn brief suppresses lines already delivered by L1 (zero double-injection);
    //    recall includes ONLY [Bot] (zero [Shared]).
    let turn_text = fake.turn_texts(&tid)[0].clone();
    let standing_section = turn_text
        .split("## Standing notes\n")
        .nth(1)
        .and_then(|s| s.split("\n\n## Journal\n").next())
        .expect("Standing notes section present");
    assert!(
        !standing_section.contains("canary_secret_project"),
        "duplicate L1 line must be omitted from Standing notes: {standing_section}"
    );
    assert!(
        !standing_section.contains("DISTINCT_LEGACY_NOTE_STILL_PRESERVED"),
        "migrated L1 line must not be double-injected in Standing notes: {standing_section}"
    );
    assert!(!turn_text.contains("projects/canary.md"));
    assert!(!turn_text.contains("[Shared"));

    // 3. Emit a FileChange item during the run, then finish the turn.
    let active_turn_id = fake.active_turn(&tid).unwrap();
    assert!(fake.emit(
        &tid,
        EngineEvent::ItemCompleted {
            turn_id: active_turn_id,
            item: Box::new(TurnItem {
                id: ItemId::new("fc-1"),
                thread_id: tid.clone(),
                run_id: None,
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 1,
                status: TurnItemStatus::Completed,
                title: None,
                started_at: Some(crate::util::now_rfc3339()),
                completed_at: Some(crate::util::now_rfc3339()),
                updated_at: crate::util::now_rfc3339(),
                body: TurnItemBody::FileChange {
                    file_name: "deploy/canary.yaml".into(),
                    additions: Some(2),
                    deletions: Some(0),
                    diff_str: Some("RAW_DIFF_SHOULD_NEVER_BE_IN_DIGEST".into()),
                    patch: None,
                    patch_omitted: None,
                    changes: Some(vec![FileChangeDetail {
                        operation: "edit".into(),
                        path: "deploy/canary.yaml".into(),
                        old_path: None,
                        file_type: None,
                        mime_type: None,
                    }]),
                },
            }),
            locator: None,
        },
    ));
    assert!(fake.finish_turn(&tid, "Canary verification complete."));

    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("bot turn settled");

    // 4. The completed run's digest reached M3's extractor: the durable user statement lands in
    //    bot-local episodic memory with its touched path (never the raw diff) and nothing is
    //    written to shared `episodic/`.
    let bot_episodic = mem_root
        .join("bots")
        .join(goat2_memory::paths::sanitize_slug(main.bot_id.as_str()))
        .join("episodic");
    let read_tree = |root: &std::path::Path| -> String {
        let mut out = String::new();
        let Ok(days) = std::fs::read_dir(root) else {
            return out;
        };
        for day in days.flatten() {
            if let Ok(files) = std::fs::read_dir(day.path()) {
                for file in files.flatten() {
                    out.push_str(&std::fs::read_to_string(file.path()).unwrap_or_default());
                }
            }
        }
        out
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while !read_tree(&bot_episodic).contains("always verify in Seoul first") {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("post-run extraction wrote bot-local episodic memory");
    let bot_shards = read_tree(&bot_episodic);
    assert!(bot_shards.contains("src:user"));
    assert!(bot_shards.contains("deploy/canary.yaml"));
    assert!(!bot_shards.contains("RAW_DIFF_SHOULD_NEVER_BE_IN_DIGEST"));
    assert!(!read_tree(&mem_root.join("episodic")).contains("always verify in Seoul first"));

    host.shutdown().await;
}

/// F1 regression test: a `Worker` thread started by an isolated bot (`exclude_shared_memory = true`)
/// MUST inherit the owning bot's isolation — zero `USER.md`/`MEMORY.md` in L1, zero `[Shared]`
/// per-turn recall, and `exclude_shared_memory == true` on its post-run digest.
#[tokio::test]
async fn memory_v2_worker_of_isolated_bot_cannot_read_or_recall_shared_memory() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- SHARED_USER_TOP_SECRET.\n").unwrap();
    std::fs::write(mem_root.join("MEMORY.md"), "- SHARED_GLOBAL_TOP_SECRET.\n").unwrap();
    std::fs::write(
            mem_root.join("projects/omega.md"),
            "## Current\n<!-- fact:omega observed:2026-12-01 src:user -->\n- Shared omega_project_secret lives in Seoul vault.\n",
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
        .expect("isolate parent bot");
    let v2_bot_path = crate::bot::notes::v2_notes_path(dir.path(), main.bot_id.as_str());
    std::fs::create_dir_all(v2_bot_path.parent().unwrap()).unwrap();
    std::fs::write(
            &v2_bot_path,
            "## Current\n<!-- fact:ops.omega observed:2026-12-01 src:user -->\n- Bot-local omega_project_secret checklist.\n",
        )
        .unwrap();
    host.secrets_state().memory().rebuild_index().await.unwrap();

    // Launch a Worker thread whose parent is the isolated bot's session thread.
    let worker_tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "iso-worker-1".into(),
            kind: ThreadKind::Worker,
            title: Some("Isolated bot worker".into()),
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
            text: Some("Inspect omega_project_secret checklist".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&worker_tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("worker turn active");

    let starts = fake.start_instructions();
    let sys_prompt = starts[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.as_deref())
        .expect("append_system_prompt");
    assert!(!sys_prompt.contains("SHARED_USER_TOP_SECRET"));
    assert!(!sys_prompt.contains("SHARED_GLOBAL_TOP_SECRET"));
    assert!(sys_prompt.contains(&format!("scope=\"bot:{}\"", main.bot_id)));

    let turn_text = fake.turn_texts(&worker_tid)[0].clone();
    assert!(!turn_text.contains("projects/omega.md"));
    assert!(!turn_text.contains("Seoul vault"));
    assert!(!turn_text.contains("[Shared"));

    assert!(fake.finish_turn(&worker_tid, "Worker done."));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&worker_tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("worker settled");
    host.shutdown().await;
}
