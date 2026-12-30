/// P0-01.8, ACP review R1 P3: a refusal for the turn's own memory is resent without it on
/// the same session, through the ungated start_turn. An engine that passes that turn through
/// the session's own gate (ACP's first prompt carrying the preamble, the SDK helper's and
/// Pi's turn starts) refuses the resend too when memory went off in between: the session's
/// memory is then withdrawn, so the run ends unsent, its inputs go back to the queue and
/// run on a fresh session without memory (never the generic declined-resend hold).
#[tokio::test]
async fn a_resend_the_session_gate_refuses_restarts_the_session_without_memory() {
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
    let (host, tid) =
        start_memory_thread(dir.path(), &fake, "resend-create", "Resend refused").await;
    send_actor_input(
        &host,
        &tid,
        "r",
        "resend-in-1",
        "hello",
        InputMode::Followup,
    )
    .await;
    wait_for_actor(Duration::from_secs(10), || fake.ungated_turns_held() != 0)
        .await
        .expect("the resend without the turn's memory reached the engine");
    // The person turns memory off while the engine holds the resend before its session gate.
    host.command(memory_off("resend-memory-off")).await.unwrap();
    resend_hold.release();
    let ran = wait_for_actor(Duration::from_secs(10), || fake.active_turn(&tid).is_some()).await;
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
    use crate::engine::fake::FakeCall;

    let dir = tempfile::tempdir().unwrap();
    write_project_memory(dir.path(), "01JE9ACTOR0000000000000004");
    let fake = Arc::new(FakeEngine::new(crate::engine::fake::FakeScript {
        // The test finishes each turn itself: a turn that ends on its own (the default
        // script, after 50 ms) races it under load.
        auto_finish: false,
        ..Default::default()
    }));
    let (host, tid) =
        start_memory_thread(dir.path(), &fake, "withdraw-create", "Memory withdrawn").await;
    send_actor_input(
        &host,
        &tid,
        "r",
        "withdraw-in-1",
        "Where does Pen 2 memory sync mount?",
        InputMode::Followup,
    )
    .await;
    wait_for_actor(Duration::from_secs(10), || fake.active_turn(&tid).is_some())
        .await
        .expect("turn 1 started");
    let first = fake.start_instructions()[0]
        .as_ref()
        .and_then(|i| i.append_system_prompt.clone())
        .unwrap_or_default();
    assert!(first.contains("<goat_memory"), "{first}");

    // The person turns memory off (Settings) while turn 1 runs, then steers it.
    host.command(memory_off("withdraw-memory-off"))
        .await
        .unwrap();
    send_actor_input(
        &host,
        &tid,
        "r",
        "withdraw-steer",
        "Also say which capability it needs.",
        InputMode::Steer,
    )
    .await;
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
    wait_for_actor(Duration::from_secs(10), || {
        host.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await
    .expect("turn 1 settled");

    send_actor_input(
        &host,
        &tid,
        "r",
        "withdraw-in-2",
        "And where does it mount on the phone?",
        InputMode::Followup,
    )
    .await;
    wait_for_actor(Duration::from_secs(10), || fake.turn_texts(&tid).len() >= 2)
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
    let (host, tid) =
        start_memory_thread(dir.path(), &fake, "ceiling-create", "Ceiling change").await;
    send_actor_input(
        &host,
        &tid,
        "r",
        "ceiling-in-1",
        "hello",
        InputMode::Followup,
    )
    .await;
    wait_for_actor(Duration::from_secs(10), || fake.active_turn(&tid).is_some())
        .await
        .expect("turn 1 started");
    assert!(fake.finish_turn(&tid, "hi"));
    wait_for_actor(Duration::from_secs(10), || {
        host.store().card(&tid).unwrap().status == goat2_contracts::ThreadStatus::Idle
    })
    .await
    .expect("turn 1 settled");
    std::fs::write(mem_root.join("USER.md"), "- NEW_CEILING_FACT.\n").unwrap();
    host.secrets_state()
        .memory()
        .set_thread_ceiling(tid.clone(), goat2_contracts::MemoryAccessCeiling::Read)
        .await
        .unwrap();
    send_actor_input(
        &host,
        &tid,
        "r",
        "ceiling-in-2",
        "hello",
        InputMode::Followup,
    )
    .await;
    wait_for_actor(Duration::from_secs(10), || fake.turn_texts(&tid).len() >= 2)
        .await
        .expect("turn 2 started");
    let starts = memory_start_prompts(&fake);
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
