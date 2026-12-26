/// A host with `USER.md` = `user_md` and one shared fact, and a Codex user thread on it.
async fn memory_host(
    user_md: &str,
) -> (
    tempfile::TempDir,
    Arc<crate::engine::fake::FakeEngine>,
    Host,
    ThreadId,
) {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use goat2_contracts::{ClientFrame, ModelSelection, ProviderInstanceId, RuntimeMode};
    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(mem_root.join("concepts")).unwrap();
    std::fs::write(mem_root.join("USER.md"), user_md).unwrap();
    std::fs::write(
            mem_root.join("concepts/goat2.md"),
            "---\nid: 01JE9ACTOR0000000000000005\nkind: concept\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
        )
        .unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(
        crate::engine::fake::FakeScript {
            // The test finishes each turn itself: a turn that ends on its own (the default
            // script, after 50 ms) races it under load.
            auto_finish: false,
            ..Default::default()
        },
    ));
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
    let created = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "memory-host-create".into(),
            kind: ThreadKind::User,
            title: Some("Memory".into()),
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
        .unwrap();
    (dir, fake, host, created.thread_id.unwrap())
}

/// Sends a followup and waits until the fake has `turns` turns for the thread.
async fn memory_turn(
    host: &Host,
    fake: &crate::engine::fake::FakeEngine,
    tid: &ThreadId,
    id: &str,
    text: &str,
    turns: usize,
) {
    use crate::api::WsHost;
    use goat2_contracts::{ClientFrame, InputMode};
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: id.into(),
        thread_id: tid.clone(),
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
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while fake.turn_texts(tid).len() < turns {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the turn started");
}

/// Finishes the running turn and waits until the thread is idle.
async fn memory_turn_done(host: &Host, fake: &crate::engine::fake::FakeEngine, tid: &ThreadId) {
    assert!(fake.finish_turn(tid, "done"));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host.store().card(tid).unwrap().status != goat2_contracts::ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the turn settled");
}

/// The thread's engine calls as "start" / "turn" / "shutdown".
fn memory_call_shape(fake: &crate::engine::fake::FakeEngine, tid: &ThreadId) -> Vec<&'static str> {
    use crate::engine::fake::FakeCall;
    fake.calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Start { thread_id, .. } if &thread_id == tid => Some("start"),
            FakeCall::Turn { thread_id, .. } if &thread_id == tid => Some("turn"),
            FakeCall::Shutdown { thread_id } if &thread_id == tid => Some("shutdown"),
            _ => None,
        })
        .collect()
}

fn memory_start_prompts(fake: &crate::engine::fake::FakeEngine) -> Vec<String> {
    fake.start_instructions()
        .into_iter()
        .map(|i| i.and_then(|i| i.append_system_prompt).unwrap_or_default())
        .collect()
}

/// P0-01.8 (run-lifecycle lane review): every child launch records a ceiling for its new
/// thread. Another thread's ceiling (recorded or changed) neither restarts this thread's
/// session with frozen memory nor drops the memory this thread's turn recalled.
#[tokio::test]
async fn a_ceiling_on_another_thread_neither_restarts_this_session_nor_drops_its_recall() {
    use goat2_contracts::MemoryAccessCeiling;
    let (_dir, fake, host, tid) = memory_host("- Prefers Rust and strict gates.\n").await;
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::super::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("recall-pause:{tid}"),
            super::super::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    // The turn runs on a live session with frozen memory (started for it), and recalls.
    let sent = {
        let (host, fake, tid) = (host.clone(), fake.clone(), tid.clone());
        tokio::spawn(async move {
            memory_turn(
                &host,
                &fake,
                &tid,
                "other-1",
                "Where does Pen 2 memory sync mount?",
                1,
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .expect("the memory was gathered")
        .unwrap();
    // A child is launched (its ceiling recorded), and that ceiling changes.
    let child = ThreadId::new("thr_child_of_someone");
    for ceiling in [MemoryAccessCeiling::Read, MemoryAccessCeiling::None] {
        host.secrets_state()
            .memory()
            .set_thread_ceiling(child.clone(), ceiling)
            .await
            .unwrap();
    }
    release_tx.send(()).unwrap();
    sent.await.unwrap();
    assert_eq!(
        memory_call_shape(&fake, &tid),
        ["start", "turn"],
        "another thread's ceiling restarted this session"
    );
    let first = memory_start_prompts(&fake)[0].clone();
    assert!(first.contains("<goat_memory"), "{first}");
    let turn = fake.turn_texts(&tid)[0].clone();
    assert!(
        turn.contains("<recalled_memories") && turn.contains("/mesh/memory"),
        "another thread's ceiling dropped this turn's recall: {turn}"
    );
    host.shutdown().await;
}

/// P0-01.8 (review R1 P1): a frozen block persisted for a conversation is never reused once
/// memory was turned off (and on again) or the thread's ceiling changed, also when no session
/// was live at the change (idle stop, crash, a failed replacement start): the resumed session
/// builds its memory afresh under the current policy.
#[tokio::test]
async fn a_resumed_session_never_reuses_a_block_built_before_a_policy_change() {
    use crate::api::WsHost;
    use goat2_contracts::{ClientFrame, MemoryAccessCeiling};
    for off_and_on in [true, false] {
        let (dir, fake, host, tid) = memory_host("- OLD_POLICY_FACT.\n").await;
        memory_turn(&host, &fake, &tid, "durable-1", "hello there", 1).await;
        memory_turn_done(&host, &fake, &tid).await;
        // The engine process goes away: no live session sees the change below.
        assert!(fake.crash(&tid, "gone"));
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while host.sessions_table().lock().unwrap().contains_key(&tid) {
                // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the session ended");
        if off_and_on {
            for (id, on) in [("durable-off", false), ("durable-on", true)] {
                let frame: ClientFrame = serde_json::from_value(serde_json::json!({
                    "type": "update_settings",
                    "reqId": "r",
                    "clientRequestId": id,
                    "memoryEnabled": on
                }))
                .unwrap();
                host.command(frame).await.unwrap();
            }
        } else {
            host.secrets_state()
                .memory()
                .set_thread_ceiling(tid.clone(), MemoryAccessCeiling::Read)
                .await
                .unwrap();
        }
        std::fs::write(dir.path().join("memory/USER.md"), "- NEW_POLICY_FACT.\n").unwrap();
        memory_turn(&host, &fake, &tid, "durable-2", "hello again", 2).await;
        let starts = memory_start_prompts(&fake);
        assert_eq!(starts.len(), 2, "off_and_on={off_and_on}");
        assert!(starts[0].contains("OLD_POLICY_FACT"), "{}", starts[0]);
        assert!(
            starts[1].contains("<goat_memory")
                && starts[1].contains("NEW_POLICY_FACT")
                && !starts[1].contains("OLD_POLICY_FACT"),
            "off_and_on={off_and_on}: the resumed session reused the block built before the change: {}",
            starts[1]
        );
        host.shutdown().await;
    }
}

/// P0-01.8 (review R1 P1): memory turned off between the actor's two checks (the turn's
/// memory, the session's frozen memory) still keeps the turn off the old session.
#[tokio::test]
async fn memory_off_between_the_actor_checks_still_keeps_the_turn_off_the_old_session() {
    use crate::api::WsHost;
    use goat2_contracts::ClientFrame;
    let (_dir, fake, host, tid) = memory_host("- Prefers Rust and strict gates.\n").await;
    memory_turn(&host, &fake, &tid, "between-1", "hello there", 1).await;
    memory_turn_done(&host, &fake, &tid).await;
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    super::super::commands::MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(
            format!("session-check-pause:{tid}"),
            super::super::commands::MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
    let sent = {
        let (host, fake, tid) = (host.clone(), fake.clone(), tid.clone());
        tokio::spawn(async move {
            memory_turn(
                &host,
                &fake,
                &tid,
                "between-2",
                "Where does Pen 2 memory sync mount?",
                2,
            )
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .expect("between the checks")
        .unwrap();
    let off: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r",
        "clientRequestId": "between-off",
        "memoryEnabled": false
    }))
    .unwrap();
    host.command(off).await.unwrap();
    release_tx.send(()).unwrap();
    sent.await.unwrap();
    assert_eq!(
        memory_call_shape(&fake, &tid),
        ["start", "turn", "shutdown", "start", "turn"],
        "the turn went on the session that carries memory"
    );
    let starts = memory_start_prompts(&fake);
    assert!(!starts[1].contains("<goat_memory"), "{}", starts[1]);
    let turn = fake.turn_texts(&tid)[1].clone();
    assert!(!turn.contains("<recalled_memories"), "{turn}");
    host.shutdown().await;
}
