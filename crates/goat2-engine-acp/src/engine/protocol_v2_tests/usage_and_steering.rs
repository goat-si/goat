use super::*;

#[test]
fn token_usage_cumulative_fields_never_regress_on_truncated_tail() {
    let mut state = State::default();

    // Turn 1: full transcript totals before hitting the 8 MiB tail window.
    let mut turn1 = active_turn(1, "turn 1");
    turn1.pending_token_usage = Some(ThreadTokenUsageSnapshot {
        used_tokens: 1_200,
        total_processed_tokens: Some(12_000),
        max_tokens: None,
        input_tokens: Some(9_000),
        cached_input_tokens: Some(4_000),
        output_tokens: Some(3_000),
        reasoning_output_tokens: Some(600),
        last_used_tokens: Some(1_200),
        last_input_tokens: Some(1_000),
        last_cached_input_tokens: Some(500),
        last_output_tokens: Some(200),
        last_reasoning_output_tokens: Some(80),
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        cache_miss_cause: None,
        compacts_automatically: None,
        cost: None,
    });
    state.turn = Some(turn1);
    let mut out1 = Vec::new();
    state.emit_turn_token_usage("turn-1", None, &mut out1);
    assert_eq!(out1.len(), 1);

    // Turn 2: transcript exceeded 8 MiB so older steps fell out of the tail window, yielding
    // smaller cumulative totals and omitting reasoning_output_tokens altogether.
    let mut turn2 = active_turn(1, "turn 2");
    turn2.turn_id = "turn-2".into();
    turn2.pending_token_usage = Some(ThreadTokenUsageSnapshot {
        used_tokens: 450,
        total_processed_tokens: Some(5_000),
        max_tokens: None,
        input_tokens: Some(3_800),
        cached_input_tokens: Some(1_200),
        output_tokens: Some(1_200),
        reasoning_output_tokens: None,
        last_used_tokens: Some(450),
        last_input_tokens: Some(350),
        last_cached_input_tokens: Some(150),
        last_output_tokens: Some(100),
        last_reasoning_output_tokens: None,
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        cache_miss_cause: None,
        compacts_automatically: None,
        cost: None,
    });
    state.turn = Some(turn2);
    let mut out2 = Vec::new();
    state.emit_turn_token_usage("turn-2", None, &mut out2);
    let EngineEvent::TokenUsage { usage, .. } = out2.pop().expect("token usage emitted") else {
        panic!("expected TokenUsage event");
    };
    // Context-fill gauge (`used_tokens`) reflects the latest step (can drop after compaction),
    // while cumulative fields stay at their monotonic high-water marks.
    assert_eq!(usage.used_tokens, 450);
    assert_eq!(usage.total_processed_tokens, Some(12_000));
    assert_eq!(usage.input_tokens, Some(9_000));
    assert_eq!(usage.cached_input_tokens, Some(4_000));
    assert_eq!(usage.output_tokens, Some(3_000));
    assert_eq!(usage.reasoning_output_tokens, Some(600));
    // `last_*` fields preserve the latest step's actual values.
    assert_eq!(usage.last_used_tokens, Some(450));
    assert_eq!(usage.last_input_tokens, Some(350));
    assert_eq!(usage.last_cached_input_tokens, Some(150));
    assert_eq!(usage.last_output_tokens, Some(100));
    assert_eq!(usage.last_reasoning_output_tokens, None);

    // Turn 3: cumulative totals exceed the previous floor and advance cleanly.
    let mut turn3 = active_turn(1, "turn 3");
    turn3.turn_id = "turn-3".into();
    let override_usage = ThreadTokenUsageSnapshot {
        used_tokens: 1_500,
        total_processed_tokens: Some(15_000),
        max_tokens: None,
        input_tokens: Some(11_000),
        cached_input_tokens: Some(5_000),
        output_tokens: Some(4_000),
        reasoning_output_tokens: Some(900),
        last_used_tokens: Some(1_500),
        last_input_tokens: Some(1_200),
        last_cached_input_tokens: Some(700),
        last_output_tokens: Some(300),
        last_reasoning_output_tokens: Some(90),
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        cache_miss_cause: None,
        compacts_automatically: None,
        cost: None,
    };
    state.turn = Some(turn3);
    let mut out3 = Vec::new();
    state.emit_turn_token_usage("turn-3", Some(override_usage), &mut out3);
    let EngineEvent::TokenUsage { usage, .. } = out3.pop().expect("token usage emitted") else {
        panic!("expected TokenUsage event");
    };
    assert_eq!(usage.used_tokens, 1_500);
    assert_eq!(usage.total_processed_tokens, Some(15_000));
    assert_eq!(usage.input_tokens, Some(11_000));
    assert_eq!(usage.cached_input_tokens, Some(5_000));
    assert_eq!(usage.output_tokens, Some(4_000));
    assert_eq!(usage.reasoning_output_tokens, Some(900));
    assert_eq!(usage.last_used_tokens, Some(1_500));
    assert_eq!(usage.last_reasoning_output_tokens, Some(90));
}

/// T3Code #49409: unexpected runtime exit releases held tools, clears background command
/// trackers, and interrupts carryover subagents cleanly before TurnFinished and Exited.
#[test]
fn on_exit_clears_background_trackers_and_releases_held_tools() {
    let (shared, mut rx) = registry_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state
            .subagents
            .configure(ThreadId::new("thread-1"), "acpRegistry", "test");
        state.subagents.set_session("sess-1");
        let mut turn = active_turn(1, "run work");
        turn.background_command_tasks.insert("sess-1/task-1".into());
        turn.unnamed_background_command_tasks
            .insert("tool-unnamed".into());
        turn.schedule_tool_calls.insert("sched-1".into());
        turn.projector.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "bg-1",
                "kind": "execute",
                "status": "in_progress",
                "title": "cargo test"
            }),
            &mut Vec::new(),
        );
        state.turn = Some(turn);
    }
    shared.on_exit("the agent exited (exit status: 9)".into());
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(events.iter().any(|ev| matches!(
        ev,
        EngineEvent::ItemCompleted { item, .. }
            if item.status == TurnItemStatus::Failed
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { reason },
            ..
        } if reason.contains("exit status: 9")
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        EngineEvent::Exited { reason } if reason.contains("exit status: 9")
    )));
    assert!(shared.state.lock().expect("state").turn.is_none());
}

/// T3Code #49409: settled-turn Stop (`!preserve`) clears background trackers and interrupts
/// carryover subagents from earlier turns.
#[tokio::test]
async fn settled_turn_interrupt_clears_background_work_and_carryover_subagents() {
    let (shared, mut rx) = registry_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state
            .subagents
            .configure(ThreadId::new("thread-1"), "acpRegistry", "test");
        state.subagents.set_session("sess-1");
        // Create a carryover subagent owned by an earlier completed turn-0.
        let mut prev_projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "acpRegistry",
            "sess-1",
            "turn-0",
            0,
        );
        let mut prev_out = Vec::new();
        let flavor = crate::registry::RegistryAgentFlavor::new(
            "claude-acp",
            crate::LaunchCommand::new("claude-acp", Vec::<String>::new()),
            false,
        );
        {
            let mut turn0 = Some(crate::subagents::TurnRef {
                turn_id: "turn-0",
                projector: &mut prev_projector,
            });
            let spawn = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "task-carry",
                "name": "Agent",
                "title": "Agent",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"prompt": "background worker", "description": "Worker", "run_in_background": true}
            });
            state
                .subagents
                .root_tool(&flavor, true, &spawn, &mut turn0, &mut prev_out);
        }
        state
            .subagents
            .turn_settled(&flavor, "turn-0", true, false, &mut prev_out);
        assert!(
            state.subagents.blocks_turn("turn-0"),
            "carryover subagent should still be running"
        );

        // Now install turn-1 whose prompt already settled and is held open for background work.
        let mut turn1 = active_turn(1, "wait");
        turn1.turn_id = "turn-1".into();
        turn1.prompt_settled = Some(Ok(json!({"stopReason": "end_turn"})));
        turn1
            .background_command_tasks
            .insert("sess-1/task-2".into());
        turn1.schedule_tool_calls.insert("sched-2".into());
        state.turn = Some(turn1);
    }

    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    session
        .interrupt("turn-1")
        .await
        .expect("interrupt succeeds");

    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            EngineEvent::ItemCompleted { turn_id, item, .. }
                if turn_id == "turn-0"
                    && item.status == TurnItemStatus::Interrupted
                    && matches!(item.body, TurnItemBody::Subagent { .. })
        )),
        "carryover subagent must be interrupted on settled-turn Stop: {events:?}"
    );
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            EngineEvent::TurnFinished {
                turn_id,
                outcome: TurnOutcome::Interrupted
            } if turn_id == "turn-1"
        )),
        "settled turn must finish as Interrupted: {events:?}"
    );
    let state = shared.state.lock().expect("state");
    assert!(state.turn.is_none());
    assert!(!state.subagents.blocks_turn("turn-0"));
}

#[tokio::test]
async fn steer_declines_while_turn_is_interrupted_instead_of_refusing_unowned() {
    let (shared, _rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        let mut turn = active_turn(1, "initial");
        turn.turn_id = "turn-1".into();
        turn.interrupted = true;
        state.turn = Some(turn);
    }
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    let res = session
        .steer("turn-1", steer_input("in-2", "after stop"))
        .await;
    assert!(
        matches!(res, SteerResult::Declined { .. }),
        "steer during interrupt must return Declined (requeue), not RefusedUnowned (drop), got {res:?}"
    );
}

#[tokio::test]
async fn steer_send_failure_rolls_back_prompt_seq_so_original_prompt_still_settles() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 1;
        let mut turn = active_turn(1, "initial");
        turn.turn_id = "turn-1".into();
        turn.prompt_seq = 1;
        state.turn = Some(turn);
    }
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    // No conn is set on `shared`, so `send_prompt` returns `Err(PromptNotSent::Failed(..))`.
    let res = session
        .steer("turn-1", steer_input("in-2", "cannot send"))
        .await;
    assert!(
        matches!(
            res,
            SteerResult::Unknown { .. } | SteerResult::Declined { .. }
        ),
        "got {res:?}"
    );
    {
        let state = shared.state.lock().expect("state");
        assert_eq!(
            state.turn.as_ref().expect("turn").prompt_seq,
            1,
            "prompt_seq must roll back to 1 after send_prompt error"
        );
    }
    assert!(
        shared.settle("turn-1", 1, Ok(json!({"stopReason": "end_turn"}))),
        "original prompt seq 1 must still settle the turn after steer send failure"
    );
    let done = |ev: &EngineEvent| {
        matches!(
            ev,
            EngineEvent::TurnFinished {
                outcome: TurnOutcome::Done,
                ..
            }
        )
    };
    assert!(
        drain(&mut rx).iter().any(done),
        "original prompt must emit TurnFinished::Done"
    );
}

#[tokio::test]
async fn steered_prompt_rpc_error_rolls_back_to_prior_prompt_and_cancels_only_steer() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let mut turn = active_turn(1, "initial");
        turn.turn_id = "turn-1".into();
        turn.prompt_seq = 2;
        // Simulate stdout probe already clearing in_flight_prompts for prompt 1 & 2,
        // while prompt 1 has not yet run note_prompt_finished (remains in active_prompts).
        turn.in_flight_prompts.clear();
        turn.active_prompts.insert(1);
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        turn.in_flight_prompts.remove(&2);
        state.turn = Some(turn);
    }
    let settled = shared.settle(
        "turn-1",
        2,
        Err("Can't add this prompt: waiting for permission answer".into()),
    );
    assert!(!settled, "a refused steer must not fail the whole turn");
    {
        let mut state = shared.state.lock().expect("state");
        let turn = state.turn.as_mut().expect("turn must stay open");
        assert_eq!(turn.prompt_seq, 1, "back to the prior prompt");
        // Simulate a fast steer-2 settling before its abort handle push, then steer-3 erroring:
        // rollback must still skip settled seq 2 and return to live seq 1.
        let dummy2 = tokio::spawn(std::future::pending::<()>());
        turn.prompt_aborts.push((2, dummy2.abort_handle()));
        turn.prompt_seq = 3;
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
    }
    assert!(!shared.settle("turn-1", 3, Err("still waiting on permission".into())));
    {
        let state = shared.state.lock().expect("state");
        let turn = state.turn.as_ref().expect("turn must stay open");
        assert_eq!(
            turn.prompt_seq, 1,
            "rollback must ignore settled prompt 2 and return to live prompt 1"
        );
    }
    let events = drain(&mut rx);
    let finished = |ev: &EngineEvent| matches!(ev, EngineEvent::TurnFinished { .. });
    assert!(
        !events.iter().any(finished),
        "a refusal is not the end: {events:?}"
    );
    let is_cancelled = |(ids, status): &(Vec<InputId>, SteerStatus)| {
        ids == &[InputId::new("in-2")] && matches!(status, SteerStatus::Cancelled { .. })
    };
    assert!(
        steer_statuses(&events).iter().any(is_cancelled),
        "{events:?}"
    );
    // Two refusals and the answer arrive together, and the answer settles first.
    {
        let mut state = shared.state.lock().expect("state");
        let turn = state.turn.as_mut().expect("turn must stay open");
        turn.in_flight_prompts.insert(1);
        for seq in [4, 5] {
            turn.add_pending_steer(seq, vec![InputId::new(format!("in-{seq}"))]);
            turn.register_prompt_rpc_id(seq.to_string(), seq);
        }
        turn.prompt_seq = 5;
        for id in ["4", "5"] {
            turn.note_prompt_response_by_rpc_id(id, PromptAnswer::Refused);
        }
        assert_eq!(turn.prompt_seq, 1);
        // The answer can also come before the refusals, and be a failure.
        for (id, answer) in [("1", PromptAnswer::Refused), ("1", PromptAnswer::Succeeded)] {
            turn.prompt_seq = 5;
            for (id, answer) in [
                (id, answer),
                ("4", PromptAnswer::Refused),
                ("5", PromptAnswer::Refused),
            ] {
                turn.register_prompt_rpc_id(id.into(), id.parse().unwrap());
                turn.note_prompt_response_by_rpc_id(id, answer);
            }
            assert_eq!(turn.prompt_seq, 1, "{answer:?}");
        }
    }
    assert!(shared.settle("turn-1", 1, Ok(json!({"stopReason": "end_turn"}))));
    assert!(!shared.settle("turn-1", 4, Err("too late".into())));
}

#[test]
fn transcript_fast_done_is_blocked_while_earlier_prompt_is_still_in_flight() {
    let (shared, _rx) = antigravity_steering_shared();
    let policy = Some(crate::flavor::TranscriptSettlementPolicy {
        settle_delay: Duration::from_millis(50),
        poll_interval: Duration::from_millis(50),
        ceiling: Duration::from_secs(5),
    });
    let state = shared.state.lock().expect("state");
    let mut turn = active_turn(1, "initial");
    turn.prompt_seq = 2;
    turn.in_flight_prompts.insert(1);
    turn.in_flight_prompts.insert(2);
    turn.transcript_baseline = Some(crate::agents::antigravity_transcript::TranscriptBaseline {
        file_len: 0,
        last_step_index: None,
        step_count: 0,
    });
    turn.transcript_settle_armed = true;
    assert!(
        can_fast_settle_from_transcript(policy, &state, &turn).is_none(),
        "fast-DONE must be blocked while prompt 1 (< prompt_seq 2) is still in flight"
    );
    // Once prompt 1 finishes, only prompt 2 (== prompt_seq) remains in flight -> allowed.
    turn.in_flight_prompts.remove(&1);
    assert!(
        can_fast_settle_from_transcript(policy, &state, &turn).is_some(),
        "fast-DONE must stay enabled when only current prompt_seq is in flight"
    );
}

#[test]
fn steer_closes_open_assistant_reply_as_final_answer_and_preserves_commentary() {
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "sess-1",
        "turn-1",
        0,
    );
    let mut out = Vec::new();
    // 1. Pre-tool commentary must remain phase: None when closed by a tool call.
    projector.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Checking files."}}),
        &mut out,
    );
    projector.apply(
        &json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read", "kind": "read", "status": "completed"}),
        &mut out,
    );
    let commentary = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. } if text == "Checking files." => {
                    Some(phase.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("commentary assistant item");
    assert_eq!(commentary, None, "pre-tool commentary must stay unphased");

    // 2. Reply after tool completes, then steer boundary closes it as FinalAnswer.
    out.clear();
    projector.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Here is the answer."}}),
        &mut out,
    );
    let no_ignored = HashSet::new();
    projector.close_segments_for_prompt_boundary(&no_ignored, &mut out);
    let reply_phase = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. }
                    if text == "Here is the answer." =>
                {
                    Some(phase.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("steer-boundary reply item");
    assert_eq!(
        reply_phase,
        Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
        "completed reply before steer must be stamped FinalAnswer so it is not swallowed into turn-fold"
    );

    // 3. Unfinished markdown mid-stream stays unphased (never falsely FinalAnswer).
    out.clear();
    projector.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "```rust\nfn x()"}}),
        &mut out,
    );
    projector.close_segments_for_prompt_boundary(&no_ignored, &mut out);
    let midstream_phase = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { phase, .. } => Some(phase.clone()),
                _ => None,
            },
            _ => None,
        })
        .expect("mid-stream assistant item");
    assert_eq!(
        midstream_phase, None,
        "unfinished markdown closed at steer boundary must stay unphased"
    );

    // 4. Final reply on clean finish(Completed) also gets FinalAnswer.
    out.clear();
    projector.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Post-steer final."}}),
        &mut out,
    );
    projector.finish(TurnItemStatus::Completed, &mut out);
    let final_phase = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. }
                    if text == "Post-steer final." =>
                {
                    Some(phase.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("final assistant item");
    assert_eq!(
        final_phase,
        Some(goat2_contracts::AssistantMessagePhase::FinalAnswer)
    );
}
