/// Memory v2 Invariant #6 + §4.1/§4.2 end-to-end actor proof:
/// - Frozen L1 `<goat_memory l1_hash="...">` stays identical across turns of an open session
///   even when `USER.md` / `MEMORY.md` are edited on disk mid-session, and NEVER injects
///   `TAXONOMY.md`.
/// - Per-turn `<recalled_memories id="...">` appends only to the latest turn input, never
///   re-injects already-injected chunk IDs on turn 2, skips bare `/compact`, and records both
///   `Provided` and `Recalled` receipts.
#[tokio::test]
async fn memory_v2_frozen_l1_per_turn_recall_dedup_receipts_and_slash_skip() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
        TurnMemoryEntryKind,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(
        mem_root.join("USER.md"),
        "- Prefers Rust and strict gates.\n",
    )
    .unwrap();
    std::fs::write(mem_root.join("MEMORY.md"), "- Always run fresh tests.\n").unwrap();
    std::fs::write(
        mem_root.join("TAXONOMY.md"),
        "- Filing taxonomy NEVER_INJECT_TAXONOMY_E2E.\n",
    )
    .unwrap();
    std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---\nid: 01JE9ACTOR0000000000000001\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
        )
        .unwrap();

    let fake = Arc::new(FakeEngine::new(crate::engine::fake::FakeScript {
        // Each turn is finished explicitly after inspecting its input and receipts.
        auto_finish: false,
        ..Default::default()
    }));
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
    host.secrets_state().memory().rebuild_index().await.unwrap();

    // A project page is visible only to a thread bound to that project.
    let workspace = tempfile::tempdir().unwrap();
    let project = host
        .forge_state()
        .projects()
        .as_ref()
        .unwrap()
        .create(crate::projects::ProjectCreate {
            project_id: goat2_contracts::ProjectId::new("goat2"),
            title: goat2_contracts::ProjectText::parse("GOAT 2").unwrap(),
            workspace_root: workspace.path().display().to_string(),
            create_workspace_root_if_missing: false,
            scripts: None,
            key: None,
        })
        .unwrap();
    let created = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "mem-v2-create".into(),
            kind: ThreadKind::User,
            title: Some("Memory v2 e2e".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: None,
            text: None,
            mode: None,
            workspace_strategy: None,
            project_id: Some(project.id),
        })
        .await
        .unwrap();
    let tid = created.thread_id.unwrap();

    // Turn 1: triggers session start (frozen L1) + per-turn recall of projects/goat2.md.
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "mem-v2-in-1".into(),
        thread_id: tid.clone(),
        text: "Where does Pen 2 memory sync mount?".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    // The engine has the turn before the host keeps its receipt.
    let receipts = || host.secrets_state().memory().thread_turn_receipts(&tid);
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&tid).is_none() || receipts().is_empty() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 active");

    let starts = fake.start_instructions();
    assert_eq!(starts.len(), 1);
    let sys_prompt = starts[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.as_deref())
        .expect("append_system_prompt set");
    assert!(sys_prompt.contains("<goat_memory l1_hash=\""));
    assert!(sys_prompt.contains("Prefers Rust and strict gates."));
    assert!(sys_prompt.contains("Always run fresh tests."));
    assert!(!sys_prompt.contains("NEVER_INJECT_TAXONOMY_E2E"));
    assert!(!sys_prompt.contains("TAXONOMY.md"));

    let turn1_text = fake.turn_texts(&tid)[0].clone();
    assert!(
        turn1_text.contains("<recalled_memories id=\"")
            && turn1_text.contains("projects/goat2.md#L")
            && turn1_text.contains("/mesh/memory"),
        "turn 1 should receive appended <recalled_memories>: {turn1_text}"
    );

    // Both Provided and Recalled receipts captured on turn 1.
    let receipts1 = receipts();
    assert_eq!(receipts1.len(), 1);
    assert!(
        receipts1[0]
            .entries
            .iter()
            .any(|e| e.kind == TurnMemoryEntryKind::Provided),
        "Provided receipt missing"
    );
    assert!(
        receipts1[0]
            .entries
            .iter()
            .any(|e| e.kind == TurnMemoryEntryKind::Recalled),
        "Recalled receipt missing"
    );

    assert!(fake.finish_turn(&tid, "It mounts on /mesh/memory."));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 settled");

    // Mutate USER.md on disk mid-session: frozen session L1 must NOT reload or restart session.
    std::fs::write(
        mem_root.join("USER.md"),
        "- MID_SESSION_MUTATION_MUST_NOT_BUST_CACHE.\n",
    )
    .unwrap();

    // Turn 2: asking the same query again must NOT re-inject the already-injected chunk ID!
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "mem-v2-in-2".into(),
        thread_id: tid.clone(),
        text: "Confirm where Pen 2 memory sync mounts again?".into(),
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
        while fake.turn_texts(&tid).len() < 2 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 active");
    assert_eq!(
        host.secrets_state()
            .memory()
            .model_manager()
            .active_sessions(),
        1,
        "second turn on same engine session must not double-increment Bekko active_sessions"
    );

    // Still the exact same 1 engine session (prompt cache frozen, zero L1 reload).
    assert_eq!(fake.start_instructions().len(), 1);
    let turn2_text = fake.turn_texts(&tid)[1].clone();
    assert!(
        !turn2_text.contains("<recalled_memories"),
        "already-injected chunk must NOT be re-injected on turn 2: {turn2_text}"
    );
    assert!(fake.finish_turn(&tid, "Confirmed."));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 settled");

    // Turn 3: bare `/compact` slash command skips recall completely.
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "mem-v2-in-3".into(),
        thread_id: tid.clone(),
        text: "/compact".into(),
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
        while fake.turn_texts(&tid).len() < 3 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 3 active");
    assert_eq!(fake.turn_texts(&tid)[2], "/compact");
    assert!(fake.finish_turn(&tid, "Compacted."));
    host.shutdown().await;
}
