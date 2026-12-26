/// F5 regression test: resuming the same provider conversation (`EngineRef`) after an engine
/// restart preserves the exact frozen L1 (`l1_hash` + `rendered`) and `recalled_chunks` dedup
/// set even when `USER.md` was modified on disk in between.
#[tokio::test]
async fn memory_v2_resumed_session_preserves_frozen_l1_hash_and_dedup_across_restart() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("concepts")).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- ORIGINAL_FROZEN_USER_FACT.\n").unwrap();
    std::fs::write(
            mem_root.join("concepts/quartz.md"),
            "---\nid: 01JE9QUARTZ000000000000001\nkind: concept\n---\n\n## Current\n<!-- fact:quartz observed:2026-12-01 src:user -->\n- Quartz cluster runs on port 9443.\n",
        )
        .unwrap();

    // This thread has no project. A matching private page must stay out of its recall.
    std::fs::create_dir_all(mem_root.join("projects")).unwrap();
    std::fs::write(
        mem_root.join("projects/quartz.md"),
        "---\nid: 01JE9QUARTZ000000000000002\nkind: project\n---\n\n## Current\n- Quartz cluster runs on private port 8443.\n",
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

    let tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "resume-create".into(),
            kind: ThreadKind::User,
            title: Some("Resume stability".into()),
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
            text: Some("Which port does Quartz cluster run on?".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 active");
    assert_eq!(
        host.secrets_state()
            .memory()
            .model_manager()
            .active_sessions(),
        1,
        "active engine session must increment Bekko active_sessions"
    );
    let turn = &fake.turn_texts(&tid)[0];
    assert!(turn.contains("port 9443"));
    assert!(!turn.contains("projects/quartz.md"));
    assert!(!turn.contains("port 8443"));
    assert!(fake.finish_turn(&tid, "Port 9443."));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 settled");

    // Wait for the detached sidecar write to land, mutate USER.md on disk, and mark the live
    // engine session exited so the next turn resumes the same `EngineRef`.
    let sidecar = mem_root.join(".sessions").join(format!(
        "{}.json",
        goat2_memory::paths::sanitize_slug(tid.as_str())
    ));
    tokio::time::timeout(Duration::from_secs(3), async {
        while !sidecar.is_file() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("session sidecar persisted");

    std::fs::write(
        mem_root.join("USER.md"),
        "- MUTATED_AFTER_STOP_MUST_NOT_BUST_RESUMED_CACHE.\n",
    )
    .unwrap();
    fake.mark_exited(&tid);

    // Turn 2 resumes the same `EngineRef`: must keep the EXACT same frozen L1 (`l1_hash` +
    // original fact) and MUST NOT re-inject the already-recalled Quartz chunk!
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "resume-in-2".into(),
        thread_id: tid.clone(),
        text: "Confirm Quartz cluster port again?".into(),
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
        "resumed engine session must increment Bekko active_sessions"
    );

    let starts = fake.start_instructions();
    assert_eq!(starts.len(), 2, "resumed engine started second process");
    assert_eq!(
        starts[0]
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_deref()),
        starts[1]
            .as_ref()
            .and_then(|i| i.append_system_prompt.as_deref()),
        "resumed session must preserve identical frozen L1 block and l1_hash"
    );
    assert!(
        !fake.turn_texts(&tid)[1].contains("<recalled_memories"),
        "resumed session must preserve recalled_chunks dedup set: {}",
        fake.turn_texts(&tid)[1]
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
    assert!(fake.crash(&tid, "session ended"));
    tokio::time::timeout(Duration::from_secs(3), async {
        while host
            .secrets_state()
            .memory()
            .model_manager()
            .active_sessions()
            != 0
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("exited session must decrement Bekko active_sessions back to 0");
    host.shutdown().await;
    assert_eq!(
        host.secrets_state()
            .memory()
            .model_manager()
            .active_sessions(),
        0,
        "host shutdown must leave zero leaked Bekko active_sessions"
    );
}
