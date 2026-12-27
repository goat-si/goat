/// P0-01.8, ACP review R1 P3: a refusal for the turn's own memory is resent without it on
/// the same session, through the ungated start_turn. An engine that passes that turn through
/// the session's own gate (ACP's first prompt carrying the preamble, the SDK helper's and
/// Pi's turn starts) refuses the resend too when memory went off in between: the session's
/// memory is then withdrawn, so the run ends unsent, its inputs go back to the queue and
/// run on a fresh session without memory (never the generic declined-resend hold).
#[tokio::test]
async fn a_resend_the_session_gate_refuses_restarts_the_session_without_memory() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(&mem_root).unwrap();
    std::fs::write(
        mem_root.join("USER.md"),
        "- Prefers Rust and strict gates.\n",
    )
    .unwrap();
    let fake = Arc::new(FakeEngine::new(Default::default()));
    fake.ungated_turns_use_the_session_gate();
    // The first (gated) turn start is refused for its own memory only.
    fake.refuse_next_gated_turn();
    let resend_hold = fake.hold_ungated_turns();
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
            client_request_id: "resend-create".into(),
            kind: ThreadKind::User,
            title: Some("Resend refused".into()),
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
    let tid = created.thread_id.unwrap();
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: "resend-in-1".into(),
        thread_id: tid.clone(),
        text: "hello".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.ungated_turns_held() == 0 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the resend without the turn's memory reached the engine");
    // The person turns memory off while the engine holds the resend before its session gate.
    let memory_off: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r",
        "clientRequestId": "resend-memory-off",
        "memoryEnabled": false
    }))
    .unwrap();
    host.command(memory_off).await.unwrap();
    resend_hold.release();
    let ran = tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        ran.is_ok(),
        "the inputs never ran on a fresh session: {:?}",
        fake.calls()
    );
    assert_eq!(
        fake.refused_sends(),
        2,
        "the turn's refusal and the resend's"
    );
    assert_turn_on_a_fresh_session_without_memory(&fake, &tid);
    host.shutdown().await;
}

/// P0-01.8 (coordinator decision 2026-12-04): the thread's only turn went out on a second
/// engine session, started after the first one (which carried `<goat_memory>`) was shut
/// down, resuming the same conversation without that memory.
fn assert_turn_on_a_fresh_session_without_memory(
    fake: &crate::engine::fake::FakeEngine,
    tid: &ThreadId,
) {
    use crate::engine::fake::FakeCall;
    let calls: Vec<FakeCall> = fake
        .calls()
        .into_iter()
        .filter(|c| match c {
            FakeCall::Start { thread_id, .. }
            | FakeCall::Turn { thread_id, .. }
            | FakeCall::Shutdown { thread_id } => thread_id == tid,
            _ => false,
        })
        .collect();
    let shape: Vec<&str> = calls
        .iter()
        .map(|c| match c {
            FakeCall::Start { .. } => "start",
            FakeCall::Turn { .. } => "turn",
            _ => "shutdown",
        })
        .collect();
    assert_eq!(shape, ["start", "shutdown", "start", "turn"], "{calls:?}");
    let starts = fake.start_instructions();
    let first = starts[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(first.contains("<goat_memory"), "{first}");
    let second = starts[1]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(
        !second.contains("<goat_memory") && !second.contains("Prefers Rust"),
        "the session the turn went on still carries memory: {second}"
    );
}

/// P0-01.8 (v1 #3973; coordinator decision 2026-12-04): a live session keeps its frozen
/// `<goat_memory>` only while memory stays on. Codex sends a session's instructions with
/// every turn (turn/start additionalContext), so after the person turns memory off the next
/// turn goes on a fresh session started without memory (the same conversation, resumed),
/// never on the old one. A steer into the turn that was already running carries no memory.
#[tokio::test]
async fn memory_off_restarts_a_session_with_frozen_memory_before_its_next_turn() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeCall, FakeEngine};
    use goat2_contracts::{
        ClientFrame, InputMode, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadStatus,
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
    std::fs::write(
            mem_root.join("projects/goat2.md"),
            "---\nid: 01JE9ACTOR0000000000000004\nkind: project\n---\n\n## Current\n<!-- fact:goat2.sync observed:2026-12-01 src:user -->\n- Pen 2 memory sync mounts exclusively on /mesh/memory with PeerCapability::MemorySync.\n",
        )
        .unwrap();
    let fake = Arc::new(FakeEngine::new(crate::engine::fake::FakeScript {
        // The test finishes each turn itself: a turn that ends on its own (the default
        // script, after 50 ms) races it under load.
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
    let created = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "withdraw-create".into(),
            kind: ThreadKind::User,
            title: Some("Memory withdrawn".into()),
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
    let tid = created.thread_id.unwrap();
    let send = |id: &str, text: &str, mode: InputMode| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: id.into(),
        thread_id: tid.clone(),
        text: text.into(),
        mode,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    host.command(send(
        "withdraw-in-1",
        "Where does Pen 2 memory sync mount?",
        InputMode::Followup,
    ))
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 started");
    let first = fake.start_instructions()[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(first.contains("<goat_memory"), "{first}");

    // The person turns memory off (Settings) while turn 1 runs, then steers it.
    let memory_off: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r",
        "clientRequestId": "withdraw-memory-off",
        "memoryEnabled": false
    }))
    .unwrap();
    host.command(memory_off).await.unwrap();
    host.command(send(
        "withdraw-steer",
        "Also say which capability it needs.",
        InputMode::Steer,
    ))
    .await
    .unwrap();
    let (steer_turn, steer_ids, steer) = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some((turn_id, input_ids, texts)) =
                fake.calls().into_iter().find_map(|c| match c {
                    FakeCall::Steer {
                        turn_id,
                        input_ids,
                        texts,
                        ..
                    } => Some((turn_id, input_ids, texts)),
                    _ => None,
                })
            {
                return (turn_id, input_ids, texts.join("\n"));
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the steer reached the running turn");
    assert!(
        !steer.contains("<goat_memory")
            && !steer.contains("<recalled_memories")
            && !steer.contains("Prefers Rust"),
        "the steer carried memory after memory was turned off: {steer}"
    );
    fake.emit(
        &tid,
        EngineEvent::SteerUpdated {
            turn_id: steer_turn,
            input_ids: steer_ids.into_iter().map(InputId::new).collect(),
            status: crate::engine::SteerStatus::Completed,
        },
    );
    assert!(fake.finish_turn(&tid, "It mounts on /mesh/memory."));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 settled");

    host.command(send(
        "withdraw-in-2",
        "And where does it mount on the phone?",
        InputMode::Followup,
    ))
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.turn_texts(&tid).len() < 2 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 started");
    let calls: Vec<FakeCall> = fake
        .calls()
        .into_iter()
        .filter(|c| {
            matches!(
                c,
                FakeCall::Start { .. } | FakeCall::Turn { .. } | FakeCall::Shutdown { .. }
            )
        })
        .collect();
    let shape: Vec<&str> = calls
        .iter()
        .map(|c| match c {
            FakeCall::Start { .. } => "start",
            FakeCall::Turn { .. } => "turn",
            _ => "shutdown",
        })
        .collect();
    assert_eq!(
        shape,
        ["start", "turn", "shutdown", "start", "turn"],
        "turn 2 must go on a fresh session: {calls:?}"
    );
    let FakeCall::Start { resume, .. } = &calls[3] else {
        unreachable!()
    };
    assert!(
        resume.is_some(),
        "the fresh session resumes the conversation"
    );
    let second = fake.start_instructions()[1]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(
        !second.contains("<goat_memory") && !second.contains("Prefers Rust"),
        "the fresh session started with memory: {second}"
    );
    let turn2 = fake.turn_texts(&tid)[1].clone();
    assert!(
        !turn2.contains("<goat_memory") && !turn2.contains("<recalled_memories"),
        "{turn2}"
    );
    host.shutdown().await;
}

/// P0-01.8: a session withdrawn because the thread's ceiling changed (memory still on)
/// restarts with memory built afresh under the new ceiling; it never reuses the frozen block
/// persisted for the conversation it resumes (built under the old ceiling).
#[tokio::test]
async fn a_ceiling_change_restarts_the_session_with_memory_built_afresh() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use goat2_contracts::{
        ClientFrame, InputMode, MemoryAccessCeiling, ModelSelection, ProviderInstanceId,
        RuntimeMode, ThreadStatus,
    };
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let mem_root = dir.path().join("memory");
    std::fs::create_dir_all(&mem_root).unwrap();
    std::fs::write(mem_root.join("USER.md"), "- OLD_CEILING_FACT.\n").unwrap();
    let fake = Arc::new(FakeEngine::new(crate::engine::fake::FakeScript {
        // The test finishes each turn itself: a turn that ends on its own (the default
        // script, after 50 ms) races it under load.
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
    let created = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "ceiling-create".into(),
            kind: ThreadKind::User,
            title: Some("Ceiling change".into()),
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
    let tid = created.thread_id.unwrap();
    let send = |id: &str| ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r".into(),
        client_request_id: id.into(),
        thread_id: tid.clone(),
        text: "hello".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    host.command(send("ceiling-in-1")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 started");
    assert!(fake.finish_turn(&tid, "hi"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while host.store().card(&tid).unwrap().status != ThreadStatus::Idle {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 1 settled");
    std::fs::write(mem_root.join("USER.md"), "- NEW_CEILING_FACT.\n").unwrap();
    host.secrets_state()
        .memory()
        .set_thread_ceiling(tid.clone(), MemoryAccessCeiling::Read)
        .await
        .unwrap();
    host.command(send("ceiling-in-2")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.turn_texts(&tid).len() < 2 {
            // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn 2 started");
    let starts: Vec<String> = fake
        .start_instructions()
        .into_iter()
        .map(|i| i.and_then(|i| i.append_system_prompt).unwrap_or_default())
        .collect();
    assert_eq!(starts.len(), 2, "turn 2 goes on a fresh session");
    assert!(starts[0].contains("OLD_CEILING_FACT"), "{}", starts[0]);
    assert!(
        starts[1].contains("<goat_memory")
            && starts[1].contains("NEW_CEILING_FACT")
            && !starts[1].contains("OLD_CEILING_FACT"),
        "the fresh session reused the block built under the old ceiling: {}",
        starts[1]
    );
    host.shutdown().await;
}
