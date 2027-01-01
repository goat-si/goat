use super::*;

#[test]
fn a_thought_closes_a_substantive_reply_as_final_answer_and_leaves_narration_unphased() {
    let mut projector = TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "sess-1",
        "turn-1",
        0,
    );
    let mut out = Vec::new();
    projector.apply(&text_chunk("Checking files."), &mut out);
    projector.apply(&thought_chunk("Looking closer."), &mut out);
    let report = "Here is what I found:\n- the cache is stale\n- the lock is never released";
    projector.apply(&text_chunk(report), &mut out);
    projector.apply(&thought_chunk("The person changed the request."), &mut out);
    // A substantive reply while a tool still runs is not a finished answer.
    projector.apply(&tool_call("t1", "in_progress"), &mut out);
    projector.apply(&text_chunk("# Partial\nStill reading."), &mut out);
    projector.apply(&thought_chunk("Waiting on the read."), &mut out);
    assert_eq!(
        assistant_messages(&out),
        vec![
            ("Checking files.".to_owned(), None),
            (report.to_owned(), FINAL),
            ("# Partial\nStill reading.".to_owned(), None),
        ]
    );
}

#[tokio::test]
async fn a_steered_step_boundary_splits_the_pre_steer_reply_from_the_answer_to_the_steer() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_turn_with_prompt_one_in_flight(&shared, "in-2");
    // The rest of the step the steer arrived in, then the agent answers prompt 1 and ends the step.
    session_update(&shared, text_chunk("Pre-steer reply."));
    prompt_one_answered(&shared);
    session_update(&shared, usage_update());
    // The next step reads the steer and answers it.
    session_update(&shared, text_chunk("Answer to the steer."));
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let events = drain(&mut rx);
    assert_eq!(
        assistant_messages(&events),
        vec![
            ("Pre-steer reply.".to_owned(), FINAL),
            ("Answer to the steer.".to_owned(), FINAL),
        ]
    );
    assert_eq!(
        steer_statuses(&events),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn usage_update_finalizes_the_answer_to_a_steer_before_a_later_wakeup_tool() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_turn_with_prompt_one_in_flight(&shared, "in-2");
    prompt_one_answered(&shared);
    session_update(&shared, text_chunk("Answer to the steer."));
    session_update(&shared, usage_update());
    // A later step schedules a wakeup: it must not downgrade the answer to unphased.
    session_update(&shared, tool_call("t-wake", "in_progress"));
    let events = drain(&mut rx);
    assert_eq!(
        assistant_messages(&events),
        vec![("Answer to the steer.".to_owned(), FINAL)]
    );
}

#[tokio::test]
async fn an_unsteered_turns_text_before_a_later_tool_stays_unphased() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Checking files."));
    session_update(&shared, usage_update());
    session_update(&shared, tool_call("t1", "in_progress"));
    assert_eq!(
        assistant_messages(&drain(&mut rx)),
        vec![("Checking files.".to_owned(), None)]
    );
}

#[tokio::test]
async fn a_tool_only_step_after_the_steer_leaves_it_pending_so_a_later_failure_cancels_it() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, tool_call("t1", "in_progress"));
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // The step the steer was written in ends; the next step only calls a tool. Without a reply
    // (or its prompt's clean end) nothing proves the agent read the steer.
    session_update(&shared, tool_call_update("t1", "completed"));
    session_update(&shared, usage_update());
    session_update(&shared, tool_call("t2", "in_progress"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    // A quota failure on the steered prompt cancels it, so the host can requeue it.
    assert!(shared.settle("turn-1", 2, Err("quota exceeded".into())));
    let after = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            after.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{after:?}"
    );
}

#[tokio::test]
async fn reasoning_and_calls_after_a_step_end_never_read_a_steer_only_a_reply_does() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Working on it."));
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    session_update(&shared, usage_update());
    // A delayed call (it may belong to the step before the steer) and reasoning prove nothing.
    session_update(&shared, tool_call("t-delayed", "in_progress"));
    session_update(&shared, thought_chunk("Looking at the new request."));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    session_update(&shared, text_chunk("Answer to the steer."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_superseded_prompt_finishing_cleanly_closes_its_reply_before_completing_its_steer() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let mut turn = antigravity_turn(&shared);
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 3;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
        state.turn = Some(turn);
    }
    session_update(&shared, text_chunk("Answer to the second message."));
    assert!(!shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let events = drain(&mut rx);
    let closed = events
        .iter()
        .position(|event| matches!(event, EngineEvent::ItemCompleted { .. }))
        .expect("the reply closes at the superseded prompt's end");
    let steered = events
        .iter()
        .position(|event| matches!(event, EngineEvent::SteerUpdated { .. }))
        .expect("its steer completes");
    assert!(closed < steered, "{events:?}");
    assert_eq!(
        assistant_messages(&events),
        vec![("Answer to the second message.".to_owned(), FINAL)]
    );
    assert_eq!(
        steer_statuses(&events),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_superseded_prompt_never_splits_text_that_arrived_after_its_answer_on_the_wire() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let mut turn = antigravity_turn(&shared);
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 3;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.register_prompt_rpc_id("7".into(), 2);
        turn.mark_steer_sent(2);
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
        state.turn = Some(turn);
    }
    session_update(&shared, text_chunk("Answer to the second message."));
    // Prompt 2's answer is read off the wire, then more text arrives before its settle runs.
    shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_mut()
        .expect("turn")
        .note_prompt_response_by_rpc_id("7", PromptAnswer::Succeeded);
    session_update(&shared, text_chunk(" And the third."));
    assert!(!shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    assert!(assistant_messages(&drain(&mut rx)).is_empty());
}

#[tokio::test]
async fn a_usage_update_from_an_agent_that_does_not_end_steps_with_it_ends_nothing() {
    // Grok reports usage mid-stream: its usage_update is not a step boundary.
    let (shared, mut rx) = test_shared();
    assert!(!shared.flavor.reply_ends_with_usage_update());
    assert!(crate::agents::antigravity::Antigravity::default().reply_ends_with_usage_update());
    let grok_turn = |shared: &Arc<Shared>| {
        let mut turn = active_turn(2, "initial");
        turn.steps = SteerSteps::for_flavor(shared.flavor.as_ref());
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        turn
    };
    // Partial text, a usage report, more text: one reply, never closed early as an answer.
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        state.turn = Some(grok_turn(&shared));
    }
    session_update(&shared, text_chunk("Partial answer"));
    session_update(&shared, usage_update());
    session_update(&shared, text_chunk(" continues here."));
    session_update(&shared, tool_call("t1", "in_progress"));
    let events = drain(&mut rx);
    assert_eq!(
        assistant_messages(&events),
        vec![("Partial answer continues here.".to_owned(), None)]
    );
    assert!(steer_statuses(&events).is_empty(), "{events:?}");
    // A tool-only update after a usage report does not read a steer either.
    {
        let mut state = shared.state.lock().expect("state");
        state.turn = Some(grok_turn(&shared));
    }
    prompt_one_answered(&shared);
    session_update(&shared, usage_update());
    session_update(&shared, tool_call("t2", "in_progress"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
}

#[tokio::test]
async fn a_steer_written_mid_step_is_read_only_after_that_step_ends() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let mut turn = antigravity_turn(&shared);
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        state.turn = Some(turn);
    }
    // The step is producing output when the steer is written.
    session_update(&shared, text_chunk("Working on it"));
    {
        let mut state = shared.state.lock().expect("state");
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    prompt_one_answered(&shared);
    // That step's trailing text and a call it made late are not the agent reading the steer.
    session_update(&shared, text_chunk(" (still the step before the steer)."));
    session_update(&shared, tool_call("t-late", "in_progress"));
    session_update(&shared, tool_call_update("t-late", "completed"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    // Once the step ends, the next step's reply reads it.
    session_update(&shared, usage_update());
    session_update(&shared, text_chunk("Answer to the steer."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_steer_written_between_steps_is_read_by_the_next_reply() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        state.turn = Some(antigravity_turn(&shared));
    }
    session_update(&shared, text_chunk("First step."));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    session_update(&shared, text_chunk("Answer to the steer."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_completed_post_steer_tool_only_step_settles_steer_read_at_usage_update() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, tool_call("t1", "in_progress"));
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // Pre-steer step finishes.
    session_update(&shared, tool_call_update("t1", "completed"));
    session_update(&shared, usage_update());
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    // Post-steer step runs a tool cleanly and ends on usage_update with no text.
    session_update(&shared, tool_call("t2", "in_progress"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    session_update(&shared, tool_call_update("t2", "completed"));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    session_update(&shared, usage_update());
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_post_steer_tool_only_step_completes_steer_only_after_all_parallel_tools_succeed() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Initial step."));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // Two parallel tools start in the post-steer step, then usage_update arrives while both run.
    session_update(&shared, tool_call("t-read", "in_progress"));
    session_update(&shared, tool_call("t-exec", "in_progress"));
    session_update(&shared, usage_update());
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    // First tool finishes while t-exec is still running (approval may still arrive & be declined).
    session_update(&shared, tool_call_update("t-read", "completed"));
    assert!(
        steer_statuses(&drain(&mut rx)).is_empty(),
        "must not mark steer_read while sibling tool t-exec is still in progress"
    );
    // Second tool finishes cleanly -> all tools in the post-steer step succeeded.
    session_update(&shared, tool_call_update("t-exec", "completed"));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn a_pre_steer_tool_completing_after_between_steps_steer_never_falsely_marks_steer_read() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    // Step 0 starts t1 and emits usage_update while t1 is still executing.
    session_update(&shared, tool_call("t1", "in_progress"));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // Pre-steer t1 finishes now, followed by a usage_update without any new post-steer tool.
    session_update(&shared, tool_call_update("t1", "completed"));
    session_update(&shared, usage_update());
    assert!(
        steer_statuses(&drain(&mut rx)).is_empty(),
        "pre-steer tool completion must never satisfy a steer sent while it was running"
    );
}

#[tokio::test]
async fn a_later_steer_is_not_completed_by_an_earlier_steers_awaiting_tool() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Step 0."));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    session_update(&shared, tool_call("t2", "in_progress"));
    session_update(&shared, usage_update());
    // Steer 3 arrives while t2 (from Steer 2's step) is still executing.
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 3;
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
    }
    session_update(&shared, tool_call_update("t2", "completed"));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)],
        "t2 finishing must complete only in-2, never in-3"
    );
    // Once prompt 2 has finished, Step 2's subsequent reply MUST settle in-3 (not strand it
    // waiting for an extra step boundary).
    shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_mut()
        .expect("turn")
        .note_prompt_finished(2, true);
    session_update(&shared, text_chunk("Now answering Steer 3."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-3")], SteerStatus::Completed)],
        "Step 2 reply after t2 finished must settle in-3"
    );
}

#[tokio::test]
async fn schedule_tool_between_steps_reopens_step_boundary_before_trailing_text() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Step 0."));
    session_update(&shared, usage_update());
    // Step 1 starts from BetweenSteps with a schedule tool (not a normal completing tool).
    session_update(
        &shared,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "sched-1",
            "title": "Schedule reminder",
            "kind": "other",
            "status": "in_progress",
            "rawInput": { "prompt": "check build", "durationSeconds": 30 },
            "_meta": { "toolName": "schedule" }
        }),
    );
    // Steer arrives while Step 1 is already open (before Step 1 emits trailing text + usage_update).
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    // Step 1's trailing text must NOT prematurely complete in-2.
    session_update(&shared, text_chunk("Scheduled."));
    assert!(
        steer_statuses(&drain(&mut rx)).is_empty(),
        "pre-steer step opened by a schedule tool must not satisfy in-2 before usage_update"
    );
    session_update(&shared, usage_update());
    // Step 2's reply after usage_update DOES satisfy in-2.
    session_update(&shared, text_chunk("Read in-2."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn interrupted_turn_quota_error_does_not_emit_usage_limited() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut turn = antigravity_turn(&shared);
        turn.interrupted = true;
        shared.state.lock().expect("state").turn = Some(turn);
    }
    assert!(shared.settle_with_options(
        "turn-1",
        1,
        Err("RESOURCE_EXHAUSTED".into()),
        false,
        Some((
            "Antigravity quota reached".into(),
            Some("2026-12-13T06:00:00Z".into()),
        )),
    ));
    let events = drain(&mut rx);
    assert!(
        !events
            .iter()
            .any(|ev| matches!(ev, EngineEvent::UsageLimited { .. })),
        "interrupted turn must never emit spurious UsageLimited: {events:?}"
    );
    assert!(events.iter().any(|ev| matches!(
        ev,
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Interrupted,
            ..
        }
    )));
}

#[tokio::test]
async fn a_failed_post_steer_tool_never_marks_steer_read() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk("Step 0."));
    session_update(&shared, usage_update());
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        let turn = state.turn.as_mut().expect("turn");
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
    }
    session_update(&shared, tool_call("t2", "in_progress"));
    session_update(&shared, tool_call_update("t2", "failed"));
    session_update(&shared, usage_update());
    assert!(
        steer_statuses(&drain(&mut rx)).is_empty(),
        "a failed tool call must never prove steer_read"
    );
}

fn followup_notices(events: &[EngineEvent]) -> usize {
    events
        .iter()
        .filter(|event| {
            matches!(event,
                EngineEvent::ItemCompleted { item, .. } if matches!(&item.body,
                    goat2_contracts::TurnItemBody::SystemNotice { message, .. }
                    if message.contains("Queued follow-ups") && message.contains("Steer"))
            )
        })
        .count()
}

#[tokio::test]
async fn agy_held_prompt_surfaces_followups_only_at_a_clean_boundary() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().unwrap().turn = Some(antigravity_turn(&shared));
    session_update(&shared, usage_update());
    assert_eq!(followup_notices(&drain(&mut rx)), 0);
    session_update(
        &shared,
        json!({"sessionUpdate":"tool_call","toolCallId":"bg",
        "title":"Run run_command","kind":"execute","status":"completed",
        "rawOutput":"Tool is running as a background task with task id: sess-1/task-2"}),
    );
    assert!(
        shared
            .state
            .lock()
            .unwrap()
            .turn
            .as_ref()
            .unwrap()
            .background_command_tasks
            .contains("sess-1/task-2")
    );
    session_update(&shared, tool_call("read", "in_progress"));
    session_update(&shared, usage_update());
    assert_eq!(followup_notices(&drain(&mut rx)), 0);
    session_update(&shared, tool_call_update("read", "completed"));
    let events = drain(&mut rx);
    assert_eq!(followup_notices(&events), 1);
    assert!(steer_statuses(&events).is_empty());
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::TurnFinished { .. }))
    );
    session_update(&shared, usage_update());
    assert_eq!(followup_notices(&drain(&mut rx)), 0);
    assert!(
        shared
            .state
            .lock()
            .unwrap()
            .turn
            .as_ref()
            .unwrap()
            .prompt_settled
            .is_none()
    );
}

#[tokio::test]
async fn agy_held_prompt_surfaces_subagent_wait_without_finishing_the_child() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().unwrap().turn = Some(antigravity_turn(&shared));
    session_update(
        &shared,
        json!({"sessionUpdate":"tool_call","toolCallId":"inv",
        "title":"Run invoke_subagent","kind":"other","status":"in_progress",
        "rawInput":{"Role":"runner","Prompt":"Run the suite"}}),
    );
    session_update(
        &shared,
        json!({"sessionUpdate":"tool_call_update","toolCallId":"inv",
        "status":"completed","rawOutput":{"conversationId":"child-1"}}),
    );
    assert_eq!(followup_notices(&drain(&mut rx)), 0);
    session_update(&shared, usage_update());
    assert!(shared.state.lock().unwrap().subagents.blocks_turn("turn-1"));
    assert_eq!(followup_notices(&drain(&mut rx)), 1);
}

#[tokio::test]
async fn agy_background_notice_does_not_mark_a_pending_steer_read() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_turn_with_prompt_one_in_flight(&shared, "in-2");
    session_update(
        &shared,
        json!({"sessionUpdate":"tool_call","toolCallId":"bg",
        "title":"Run run_command","kind":"execute","status":"completed",
        "rawOutput":"Tool is running as a background task with task id: sess-1/task-2"}),
    );
    session_update(&shared, usage_update());
    let events = drain(&mut rx);
    assert_eq!(followup_notices(&events), 0);
    assert!(steer_statuses(&events).is_empty());
    let state = shared.state.lock().unwrap();
    assert_eq!(state.turn.as_ref().unwrap().steered_inputs.len(), 1);
}

#[tokio::test]
async fn agy_background_notice_preserves_the_unsteered_final_answer() {
    let (shared, mut rx) = antigravity_steering_shared();
    let mut turn = antigravity_turn(&shared);
    turn.background_command_tasks.insert("sess-1/task-2".into());
    shared.state.lock().unwrap().turn = Some(turn);
    session_update(&shared, text_chunk("The report is ready."));
    session_update(&shared, usage_update());
    let events = drain(&mut rx);
    assert_eq!(followup_notices(&events), 1);
    assert!(assistant_messages(&events).is_empty());
    shared
        .state
        .lock()
        .unwrap()
        .turn
        .as_mut()
        .unwrap()
        .background_command_tasks
        .clear();
    assert!(shared.settle("turn-1", 1, Ok(json!({"stopReason":"end_turn"}))));
    assert_eq!(
        assistant_messages(&drain(&mut rx)),
        vec![("The report is ready.".into(), FINAL)]
    );
}

/// #7517: a prompt that ends on agy's quota notice did not do its steer's work, and the notice
/// also counts when the transcript, not the prompt's answer, ends the turn.
#[tokio::test]
async fn a_quota_notice_completes_neither_a_superseded_steer_nor_a_transcript_ended_turn() {
    const NOTICE: &str = "\n⚠ Individual quota reached. Resets in 2h.\n";
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let mut turn = antigravity_turn(&shared);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 3;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        state.turn = Some(turn);
    }
    session_update(&shared, text_chunk(NOTICE));
    assert!(!shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(statuses.as_slice(), [(ids, SteerStatus::Cancelled { .. })] if *ids == [InputId::new("in-2")]),
        "{statuses:?}"
    );

    let (mut shared, mut rx) = antigravity_steering_shared();
    Arc::get_mut(&mut shared).unwrap().transcript_settlement =
        Some(crate::flavor::TranscriptSettlementPolicy {
            settle_delay: Duration::from_secs(3),
            poll_interval: Duration::from_secs(10),
            ceiling: Duration::from_secs(60),
        });
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, text_chunk(NOTICE));
    let generation = {
        let mut state = shared.state.lock().expect("state");
        let turn = state.turn.as_mut().expect("turn");
        turn.transcript_baseline = Some(Default::default());
        turn.transcript_settle_armed = true;
        turn.transcript_generation
    };
    assert!(shared.finalize_transcript_done("turn-1", 1, generation, None));
    let events = drain(&mut rx);
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::UsageLimited {
            reset_at: Some(_),
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { .. },
            ..
        }
    )));
}

/// The notice can belong to the newer prompt: it arrived after the older one had answered.
#[tokio::test]
async fn a_quota_notice_after_a_superseded_prompts_answer_leaves_its_steer_completed() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let mut turn = antigravity_turn(&shared);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 3;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.register_prompt_rpc_id("7".into(), 2);
        turn.mark_steer_sent(2);
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
        state.turn = Some(turn);
    }
    let message = |id: &str, text: &str| json!({"sessionUpdate": "agent_message_chunk", "messageId": id, "content": {"type": "text", "text": text}});
    session_update(&shared, message("step-1", "Answer to the second message."));
    shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_mut()
        .expect("turn")
        .note_prompt_response_by_rpc_id("7", PromptAnswer::Succeeded);
    session_update(
        &shared,
        message("step-2", "\n⚠ Individual quota reached. Resets in 2h.\n"),
    );
    assert!(!shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        statuses.contains(&(vec![InputId::new("in-2")], SteerStatus::Completed)),
        "{statuses:?}"
    );
}

fn image_chunk() -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "image", "mimeType": "image/png", "data": "AAAA"}})
}

/// A step whose only output so far is an image is open: a steer written then is read by the next step.
/// Text of the same step does not settle it, and the first reply after the step does at once.
#[tokio::test]
async fn an_image_opens_a_model_step_for_a_steer_written_after_it() {
    for answer in [text_chunk("Answer to the steer."), image_chunk()] {
        let (shared, mut rx) = antigravity_steering_shared();
        shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
        session_update(&shared, text_chunk("First step."));
        session_update(&shared, usage_update());
        session_update(&shared, image_chunk());
        {
            let mut state = shared.state.lock().expect("state");
            state.prompt_counter = 2;
            let turn = state.turn.as_mut().expect("turn");
            turn.prompt_seq = 2;
            turn.add_pending_steer(2, vec![InputId::new("in-2")]);
            turn.mark_steer_sent(2);
        }
        session_update(&shared, text_chunk("That was the chart."));
        assert!(steer_statuses(&drain(&mut rx)).is_empty());
        session_update(&shared, usage_update());
        session_update(&shared, answer);
        assert_eq!(
            steer_statuses(&drain(&mut rx)),
            vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
        );
    }
}

/// An image GOAT cannot show is no output.
#[tokio::test]
async fn an_unusable_image_opens_no_model_step() {
    let (shared, _rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, usage_update());
    session_update(
        &shared,
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "image", "mimeType": "image/png", "uri": "file:///tmp/a.png"}}),
    );
    let state = shared.state.lock().expect("state");
    assert!(!state.turn.as_ref().expect("turn").steps.is_step_open());
}

/// A timer that holds the turn open does not make the text above an image unfinished.
#[tokio::test]
async fn a_turn_holding_timer_does_not_hide_the_text_above_an_image() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.state.lock().expect("state").turn = Some(antigravity_turn(&shared));
    session_update(&shared, tool_call("t-wake", "in_progress"));
    shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_mut()
        .expect("turn")
        .schedule_tool_calls
        .insert("t-wake".into());
    let chart = ("Here is the chart:".to_owned(), FINAL);
    session_update(&shared, text_chunk("Here is the chart:"));
    session_update(&shared, image_chunk());
    session_update(&shared, text_chunk("Waiting."));
    assert_eq!(assistant_messages(&drain(&mut rx)), vec![chart.clone()]);
    // The same in one message, and with an image that is a link below it.
    session_update(
        &shared,
        json!({"sessionUpdate": "agent_message", "content": [
            {"type": "image", "mimeType": "image/png", "data": "AAAA"},
            {"type": "text", "text": "Here is the chart:"},
            {"type": "image", "mimeType": "image/png", "data": "BBBB"},
            {"type": "image", "mimeType": "image/png", "uri": "https://img.example.com/b.png"}]}),
    );
    assert_eq!(
        assistant_messages(&drain(&mut rx)),
        vec![("Waiting.".to_owned(), FINAL), chart]
    );
}
