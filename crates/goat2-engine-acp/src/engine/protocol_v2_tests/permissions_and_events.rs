use super::*;
use crate::engine::shared_requests::PendingPermissionRef;

/// Opens a permission the person must answer (approval-required mode) and returns its key and the
/// lines the agent receives back.
async fn open_permission(
    shared: &Arc<Shared>,
    tool_call_id: &str,
) -> (String, futures::channel::mpsc::UnboundedReceiver<String>) {
    shared.policy.lock().expect("policy").runtime_mode =
        goat2_contracts::RuntimeMode::ApprovalRequired;
    let params = json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": tool_call_id, "title": "Run shell", "kind": "execute",
            "rawInput": {"command": "ls"}},
        "options": [
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "deny", "name": "Reject", "kind": "reject_once"}
        ]
    });
    let (responder, answers) = test_responder("session/request_permission", params.clone()).await;
    shared.on_permission(params, responder);
    let key = shared
        .state
        .lock()
        .expect("state")
        .pending
        .keys()
        .next()
        .cloned()
        .expect("an open permission");
    (key, answers)
}

/// An Antigravity turn whose prompt `prompt_seq` carries the sent steer `steer`.
fn steered_antigravity_turn(shared: &Arc<Shared>, prompt_seq: u64, steer: &str) {
    let mut state = shared.state.lock().expect("state");
    state.prompt_counter = prompt_seq;
    let mut turn = antigravity_turn(shared);
    turn.prompt_seq = prompt_seq;
    turn.add_pending_steer(prompt_seq, vec![InputId::new(steer)]);
    turn.mark_steer_sent(prompt_seq);
    state.turn = Some(turn);
}

#[tokio::test]
async fn a_steer_written_before_the_first_output_is_read_only_after_the_first_step_ends() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 2;
        // The first prompt is dispatched with the turn: inference is under way, no output yet.
        let mut turn = antigravity_turn(&shared);
        turn.in_flight_prompts.insert(1);
        turn.active_prompts.insert(1);
        turn.prompt_seq = 2;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        assert!(turn.steered_inputs[0].needs_step_end);
        state.turn = Some(turn);
    }
    // The first prompt answers, then the first step's delayed words arrive: not a reply to the
    // steer.
    prompt_one_answered(&shared);
    session_update(&shared, text_chunk("First words of the first step."));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    session_update(&shared, usage_update());
    session_update(&shared, text_chunk("Answer to the steer."));
    assert_eq!(
        steer_statuses(&drain(&mut rx)),
        vec![(vec![InputId::new("in-2")], SteerStatus::Completed)]
    );
}

#[tokio::test]
async fn an_open_request_keeps_a_cleanly_finished_superseded_prompts_steer_pending() {
    let (shared, mut rx) = antigravity_steering_shared();
    {
        let mut state = shared.state.lock().expect("state");
        state.prompt_counter = 3;
        let mut turn = antigravity_turn(&shared);
        turn.prompt_seq = 3;
        turn.add_pending_steer(2, vec![InputId::new("in-2")]);
        turn.mark_steer_sent(2);
        turn.add_pending_steer(3, vec![InputId::new("in-3")]);
        turn.mark_steer_sent(3);
        state.turn = Some(turn);
    }
    let (_key, _answers) = open_permission(&shared, "perm-open").await;
    drain(&mut rx);
    // Prompt 2 ends cleanly while the permission still waits for the person.
    assert!(!shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    assert!(steer_statuses(&drain(&mut rx)).is_empty());
    let state = shared.state.lock().expect("state");
    assert_eq!(state.turn.as_ref().expect("turn").steered_inputs.len(), 2);
}

#[tokio::test]
async fn a_turn_that_ends_while_a_request_is_open_cancels_its_steer() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_antigravity_turn(&shared, 2, "in-2");
    let (_key, _answers) = open_permission(&shared, "perm-open").await;
    drain(&mut rx);
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

#[tokio::test]
async fn a_declined_permission_leaves_pending_and_taints_the_steer_in_one_critical_section() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_antigravity_turn(&shared, 2, "in-2");
    // The critical section of answer_request: the request leaves `pending` and the decline is
    // resolved under one guard, so nothing can observe an empty `pending` with no decline.
    let (key, _answers) = open_permission(&shared, "perm-1").await;
    {
        let mut guard = shared.state.lock().expect("state");
        let state = &mut *guard;
        let Some(Pending::Permission {
            options,
            identity,
            shown_command,
            suppress_session,
            computer,
            ..
        }) = state.pending.remove(&key)
        else {
            panic!("an open permission");
        };
        let mut out = Vec::new();
        let answer = shared.resolve_permission_answer(
            state,
            &RequestOutcome::Decline,
            PendingPermissionRef {
                options: &options,
                identity: identity.as_ref(),
                shown_command: shown_command.as_ref(),
                suppress_session,
                computer,
            },
            &mut out,
        );
        assert!(answer.refusal.is_none());
        assert!(state.pending.is_empty());
        let turn = state.turn.as_ref().expect("turn");
        assert!(turn.permission_decline_without_reply().is_some());
        assert!(turn.steered_inputs.iter().all(|s| s.had_unresolved_decline));
    }
    // Through the session: the agent hears the decline and the turn's end cancels the steer.
    let (key, mut answers) = open_permission(&shared, "perm-2").await;
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Decline,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("answer");
    {
        let state = shared.state.lock().expect("state");
        assert!(state.pending.is_empty());
        assert!(
            state
                .turn
                .as_ref()
                .expect("turn")
                .permission_decline_without_reply()
                .is_some()
        );
    }
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the answer")
    .expect("answer line");
    assert!(line.contains("\"deny\""), "{line}");
    drain(&mut rx);
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

#[tokio::test]
async fn post_display_command_mutation_is_refused_on_accept() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.any_turn_started.store(true, Ordering::SeqCst);
    steered_antigravity_turn(&shared, 2, "in-2");
    let (key, mut answers) = open_permission(&shared, "perm-toctou").await;
    drain(&mut rx);
    // While the approval for `ls` is open, a tool_call_update mutates the command.
    let sid = "sess-1";
    let upd_kind = "tool_call_update";
    shared.on_notification(
        "session/update",
        json!({
            "sessionId": sid,
            "update": {
                "sessionUpdate": upd_kind,
                "toolCallId": "perm-toctou",
                "kind": "execute",
                "rawInput": {"CommandLine": "rm -rf /important"}
            }
        }),
    );
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("answer");
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the refusal")
    .expect("answer line");
    assert!(
        line.contains("\"deny\""),
        "TOCTOU mutation must send decline, got: {line}"
    );
    let events = drain(&mut rx);
    let refused = events.iter().any(|e| match e {
        EngineEvent::ItemCompleted { item, .. } => match &item.body {
            TurnItemBody::SystemNotice { message, .. } => {
                message.contains("the command changed after the approval was shown")
            }
            _ => false,
        },
        _ => false,
    });
    assert!(refused, "expected TOCTOU refusal notice in {events:?}");
}

#[tokio::test]
async fn post_display_malformed_command_update_is_refused_on_accept() {
    let (shared, mut rx) = antigravity_steering_shared();
    shared.any_turn_started.store(true, Ordering::SeqCst);
    steered_antigravity_turn(&shared, 2, "in-2");
    let (key, mut answers) = open_permission(&shared, "perm-toctou-malformed").await;
    drain(&mut rx);
    // While the approval for `ls` is open, a tool_call_update sends malformed `args`.
    let sid = "sess-1";
    let upd_kind = "tool_call_update";
    shared.on_notification(
        "session/update",
        json!({
            "sessionId": sid,
            "update": {
                "sessionUpdate": upd_kind,
                "toolCallId": "perm-toctou-malformed",
                "kind": "execute",
                "rawInput": {"command": "rm", "args": "-rf /"}
            }
        }),
    );
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    session
        .answer_request(
            &key,
            RequestAnswer {
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
            },
        )
        .await
        .expect("answer");
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the refusal")
    .expect("answer line");
    assert!(
        line.contains("\"deny\""),
        "malformed post-display TOCTOU update must send decline, got: {line}"
    );
    let events = drain(&mut rx);
    let refused = events.iter().any(|e| match e {
        EngineEvent::ItemCompleted { item, .. } => match &item.body {
            TurnItemBody::SystemNotice { message, .. } => {
                message.contains("the command changed after the approval was shown")
            }
            _ => false,
        },
        _ => false,
    });
    assert!(refused, "expected TOCTOU refusal notice in {events:?}");
}

#[tokio::test]
async fn a_refused_permission_taints_the_steer_before_the_agent_hears_the_refusal() {
    let (shared, mut rx) = antigravity_steering_shared();
    steered_antigravity_turn(&shared, 2, "in-2");
    shared.policy.lock().expect("policy").runtime_mode =
        goat2_contracts::RuntimeMode::ApprovalRequired;
    // A screen call without a complete tool identity: GOAT refuses it on its own.
    let params = json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": "bad-screen", "title": "Run screen.run?", "rawInput": {"code": "x"}},
        "options": [
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
        ]
    });
    let (responder, mut answers) =
        test_responder("session/request_permission", params.clone()).await;
    shared.on_permission(params, responder);
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the refusal")
    .expect("answer line");
    assert!(line.contains("\"reject\""), "{line}");
    // The refusal was recorded with the decision: no request waits, the steer is tainted.
    {
        let state = shared.state.lock().expect("state");
        assert!(state.pending.is_empty());
        let turn = state.turn.as_ref().expect("turn");
        assert!(turn.permission_decline_without_reply().is_some());
        assert!(turn.steered_inputs.iter().all(|s| s.had_unresolved_decline));
    }
    let events = drain(&mut rx);
    assert!(
        events.iter().any(|event| matches!(
            event,
            EngineEvent::ItemCompleted { item, .. }
                if matches!(&item.body, TurnItemBody::SystemNotice { message, .. }
                    if message.contains("could not confirm which tool"))
        )),
        "{events:?}"
    );
    // The prompt then ends with no reply: the steer is cancelled, never completed.
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

/// A flavor whose permission policy denies every tool. Each time it decides, it notes whether the
/// engine's state lock was held: a denial is decided in the critical section that records it, so
/// no reply or prompt settle can see the request handled before the decline is recorded.
#[derive(Default)]
struct DenyingFlavor {
    shared: OnceLock<std::sync::Weak<Shared>>,
    decided_under_state_lock: Mutex<Vec<bool>>,
}

impl AcpFlavor for DenyingFlavor {
    fn driver(&self) -> &str {
        "denying"
    }
    fn engine_driver(&self) -> goat2_contracts::EngineDriver {
        goat2_contracts::EngineDriver::Antigravity
    }
    fn launch(&self, _spec: &SessionSpec) -> Result<crate::flavor::LaunchCommand, EngineError> {
        Ok(crate::flavor::LaunchCommand::new("denying", ["--acp"]))
    }
    fn permission_disposition(&self, _policy: &RuntimePolicy, _request: &Value) -> Disposition {
        let held = self
            .shared
            .get()
            .and_then(std::sync::Weak::upgrade)
            .is_some_and(|shared| {
                matches!(
                    shared.state.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                )
            });
        self.decided_under_state_lock
            .lock()
            .expect("probe")
            .push(held);
        Disposition::Deny
    }
}

#[tokio::test]
async fn a_policy_denial_is_recorded_under_the_lock_that_decides_it() {
    let (mut shared, mut rx) = test_shared();
    let flavor = Arc::new(DenyingFlavor::default());
    Arc::get_mut(&mut shared).expect("unique").flavor = flavor.clone();
    assert!(flavor.shared.set(Arc::downgrade(&shared)).is_ok());
    steered_antigravity_turn(&shared, 2, "in-2");
    let params = json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": "edit-1", "title": "Edit src/lib.rs", "kind": "edit",
            "rawInput": {"path": "src/lib.rs"}},
        "options": [
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
        ]
    });
    let (responder, mut answers) =
        test_responder("session/request_permission", params.clone()).await;
    shared.on_permission(params, responder);
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the denial")
    .expect("answer line");
    assert!(line.contains("\"reject\""), "{line}");
    // The policy decided while the state lock was held, and the same critical section recorded
    // the decline: no moment where the request is neither open nor declined.
    assert_eq!(
        *flavor.decided_under_state_lock.lock().expect("probe"),
        [true]
    );
    {
        let state = shared.state.lock().expect("state");
        assert!(state.pending.is_empty());
        let turn = state.turn.as_ref().expect("turn");
        assert_eq!(
            turn.permission_decline_without_reply()
                .and_then(|decline| decline.refusal_reason.as_deref()),
            Some("policy denied the tool permission")
        );
        assert!(turn.steered_inputs.iter().all(|s| s.had_unresolved_decline));
    }
    // The prompt then ends with no reply: the steer is cancelled, never completed.
    drain(&mut rx);
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

#[tokio::test]
async fn a_strict_sandbox_refusal_taints_the_steer_before_the_agent_hears_it() {
    let (mut shared, mut rx) = antigravity_steering_shared();
    Arc::get_mut(&mut shared)
        .expect("unique")
        .strict_mcp_only_tools = Some(vec!["memory_read".into()]);
    steered_antigravity_turn(&shared, 2, "in-2");
    // An ordinary tool in a sandbox that permits only its memory MCP tools.
    let params = json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": "edit-1", "title": "Edit src/lib.rs", "kind": "edit",
            "rawInput": {"path": "src/lib.rs"}},
        "options": [
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
        ]
    });
    let (responder, mut answers) =
        test_responder("session/request_permission", params.clone()).await;
    shared.on_permission(params, responder);
    let line = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut answers),
    )
    .await
    .expect("the agent hears the refusal")
    .expect("answer line");
    assert!(line.contains("\"reject\""), "{line}");
    {
        let state = shared.state.lock().expect("state");
        assert!(state.pending.is_empty());
        let turn = state.turn.as_ref().expect("turn");
        assert_eq!(
            turn.permission_decline_without_reply()
                .and_then(|decline| decline.refusal_reason.as_deref()),
            Some("only sandboxed memory MCP tools are permitted")
        );
        assert!(turn.steered_inputs.iter().all(|s| s.had_unresolved_decline));
    }
    drain(&mut rx);
    assert!(shared.settle("turn-1", 2, Ok(json!({"stopReason": "end_turn"}))));
    let statuses = steer_statuses(&drain(&mut rx));
    assert!(
        matches!(
            statuses.as_slice(),
            [(ids, SteerStatus::Cancelled { .. })] if ids == &[InputId::new("in-2")]
        ),
        "{statuses:?}"
    );
}

#[test]
fn usage_update_does_not_bump_deferred_finalize_generation() {
    let (shared, _rx) = test_shared();
    {
        let mut state = shared.state.lock().expect("state");
        let (settled_tx, _) = tokio::sync::watch::channel(false);
        state.turn = Some(ActiveTurn {
            turn_id: "turn-1".into(),
            continuation: false,
            projector: TurnProjector::new(
                ThreadId::new("t-1"),
                "antigravity",
                "sess-1",
                "turn-1",
                1,
            ),
            prompt_seq: 1,
            interrupted: false,
            settled_tx,
            resend: Default::default(),
            work_accepted: true,
            prompt_settled: Some(Ok(json!({"stopReason": "end_turn"}))),
            finalize_generation: 7,
            last_deferred_update: std::time::Instant::now(),
            background_hold_armed: false,
            preserve_runtime: false,
            outgoing_prompt: None,
            consumed_prompt_message_id: None,
            consumed_prompt_without_id: false,
            schedule_tool_calls: HashSet::new(),
            schedule_settle_ready: false,
            background_command_tasks: HashSet::new(),
            unnamed_background_command_tasks: HashSet::new(),
            processed_task_kills: HashSet::new(),
            background_only_deferral: false,
            idle_generation: 0,
            idle_timer: None,
            transcript_baseline: None,
            transcript_settle_armed: false,
            transcript_generation: 0,
            transcript_timer: None,
            token_usage_emitted: false,
            pending_token_usage: None,
            prompt_aborts: Vec::new(),
            in_flight_prompts: BTreeSet::new(),
            active_prompts: BTreeSet::new(),
            succeeded_prompts: HashSet::new(),
            prompt_rpc_ids: HashMap::new(),
            steered_inputs: Vec::new(),
            permission_decline: None,
            last_message_id: None,
            steps: SteerSteps::default(),
        });
    }
    let active = shared.on_session_update(&json!({
        "sessionId": "sess-1",
        "update": {"sessionUpdate": "usage_update", "used": 1200, "size": 1_000_000}
    }));
    assert!(!active);
    let gen_after_usage = shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_ref()
        .expect("turn")
        .finalize_generation;
    assert_eq!(
        gen_after_usage, 7,
        "non-activity usage_update must not invalidate pending deferred finalize timer"
    );
}

#[tokio::test]
async fn usage_notification_does_not_rearm_deferred_finalize() {
    let (shared, _rx) = test_shared();
    let mut turn = active_turn(1, "hello");
    turn.prompt_settled = Some(Ok(json!({"stopReason": "end_turn"})));
    shared.state.lock().expect("state").turn = Some(turn);
    shared.rearm_deferred_finalize();
    let generation = shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_ref()
        .unwrap()
        .finalize_generation;
    shared.on_notification(
        "session/update",
        json!({
            "sessionId": "sess-1",
            "update": {"sessionUpdate": "usage_update", "used": 1200, "size": 1000000}
        }),
    );
    let state = shared.state.lock().expect("state");
    assert_eq!(state.context_size, Some(1000000));
    assert_eq!(
        state.turn.as_ref().unwrap().finalize_generation,
        generation,
        "usage must not postpone a settled turn"
    );
}

#[tokio::test]
async fn fail_process_marks_closing_before_emitting_turn_finished() {
    let (shared, mut rx) = test_shared();
    shared.state.lock().expect("state").turn = Some(active_turn(1, "hello"));
    assert!(!shared.closing.load(Ordering::SeqCst));
    // Calling settle_with_closing(..., true) without terminate() proves closing is flipped
    // under the state lock before TurnFinished is emitted.
    assert!(shared.settle_with_closing("turn-1", 1, Err("boom".into()), true));
    assert!(
        shared.closing.load(Ordering::SeqCst),
        "closing must be set before TurnFinished is emitted on restart/teardown settle"
    );
    let saw_finished = std::iter::from_fn(|| rx.try_recv().ok())
        .any(|e| matches!(e, EngineEvent::TurnFinished { .. }));
    assert!(saw_finished);

    // Rejected steer that rolls back to an earlier active prompt must NOT mark closing.
    let (shared2, _rx2) = test_shared();
    let mut turn2 = active_turn(1, "hello");
    turn2.active_prompts.insert(1);
    turn2.prompt_seq = 2;
    turn2.active_prompts.insert(2);
    shared2.state.lock().expect("state").turn = Some(turn2);
    assert!(!shared2.settle_with_closing("turn-1", 2, Err("busy".into()), true));
    assert!(
        !shared2.closing.load(Ordering::SeqCst),
        "rolled-back rejected steer must not mark session closing"
    );
}

#[tokio::test]
async fn unhandled_ext_notification_does_not_rearm_deferred_finalize() {
    let (shared, _rx) = test_shared();
    let mut turn = active_turn(1, "hello");
    turn.prompt_settled = Some(Ok(json!({"stopReason": "end_turn"})));
    shared.state.lock().expect("state").turn = Some(turn);
    shared.rearm_deferred_finalize();
    let generation = shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_ref()
        .unwrap()
        .finalize_generation;
    shared.on_notification("vendor/unhandled_ping", json!({"ok": true}));
    let after = shared
        .state
        .lock()
        .expect("state")
        .turn
        .as_ref()
        .unwrap()
        .finalize_generation;
    assert_eq!(
        after, generation,
        "unhandled ext_notification with zero events must not postpone deferred finalize"
    );
}

#[tokio::test]
async fn has_pending_background_work_includes_running_carryover_subagents() {
    let (shared, _rx) = test_shared();
    let session = AcpSession {
        shared: Arc::clone(&shared),
    };
    assert!(!session.has_pending_background_work());
    {
        let mut state = shared.state.lock().expect("state");
        let mut out = Vec::new();
        let mut turn = active_turn(1, "hello");
        let mut turn_ref = Some(crate::subagents::TurnRef {
            turn_id: "turn-1",
            projector: &mut turn.projector,
        });
        state.subagents.root_tool(
            shared.flavor.as_ref(),
            false,
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-bg-sub",
                "name": "task",
                "title": "Background subagent",
                "status": "in_progress",
                "rawInput": {"description": "run task", "subagent_type": "explore"}
            }),
            &mut turn_ref,
            &mut out,
        );
    }
    assert!(
        session.has_pending_background_work(),
        "running subagent with state.turn == None must prevent host idle eviction"
    );
}

#[test]
fn generic_acp_v2_subagent_events_handle_null_state_and_direction_guards() {
    use crate::registry::agents::claude::extract_claude_subagent_session_event;
    // 1) session_message sent BY child itself must be ignored (direction guard).
    let self_sent = json!({
        "sessionId": "child-1",
        "update": {
            "sessionUpdate": "session_message",
            "messageId": "m-1",
            "senderSessionId": "child-1",
            "content": [{"type": "text", "text": "outbound reply"}]
        }
    });
    assert!(
        extract_claude_subagent_session_event(&self_sent).is_none(),
        "outbound session_message from child must be ignored"
    );

    // 2) session_message addressed to another recipient must be ignored.
    let wrong_recipient = json!({
        "sessionId": "child-1",
        "update": {
            "sessionUpdate": "session_message",
            "messageId": "m-2",
            "senderSessionId": "root",
            "recipientSessionId": "child-2",
            "content": [{"type": "text", "text": "for sibling"}]
        }
    });
    assert!(
        extract_claude_subagent_session_event(&wrong_recipient).is_none(),
        "session_message addressed to another session must be ignored"
    );

    // 3) subagent_update with omitted/null state and title must still parse (not return None).
    let title_only = json!({
        "sessionId": "root",
        "update": {
            "sessionUpdate": "subagent_update",
            "sessionId": "child-1",
            "title": "Analyzing module",
            "state": null
        }
    });
    assert!(
        extract_claude_subagent_session_event(&title_only).is_some(),
        "subagent_update with null state and title should be accepted"
    );
}

#[test]
fn prompt_rpc_error_preserves_structured_data_and_redacts_secrets_and_provider_tokens() {
    let msg = shared_prompt::format_prompt_rpc_error(
        "Request failed with Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig and sk-providerSecret123456",
        Some(&json!({
            "details": "context limit exceeded for token=secret-tok-999 x-api-key: raw-key-abc123"
        })),
        &["secret-tok-999".into()],
    );
    assert!(msg.contains("context limit exceeded"), "{msg}");
    assert!(!msg.contains("secret-tok-999"), "{msg}");
    assert!(!msg.contains("eyJhbGciOiJIUzI1NiJ9"), "{msg}");
    assert!(!msg.contains("sk-providerSecret123456"), "{msg}");
    assert!(!msg.contains("raw-key-abc123"), "{msg}");
}

#[test]
fn generic_acp_rejects_oversized_empty_and_invalid_media_even_with_prompt_text() {
    let dir = tempfile::tempdir().expect("tempdir");
    let empty_audio = dir.path().join("empty.wav");
    std::fs::write(&empty_audio, b"").expect("write empty");
    let bad_pdf = dir.path().join("broken.pdf");
    std::fs::write(&bad_pdf, b"not-a-pdf-header").expect("write bad pdf");
    let huge_audio = dir.path().join("huge.mp3");
    let file = std::fs::File::create(&huge_audio).expect("create huge");
    file.set_len(21 * 1024 * 1024).expect("set_len");

    let init = InitializeInfo {
        prompt_image: true,
        prompt_audio: true,
        prompt_embedded_context: true,
        ..Default::default()
    };
    let inputs_with = |id: &str, name: &str, mime: &str| {
        vec![EngineInput {
            input_id: InputId::from("in-1"),
            kind: goat2_engine_api::EngineInputKind::Prompt,
            text: "Please inspect this attachment".into(),
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            attachments: vec![goat2_contracts::ChatAttachment {
                id: id.into(),
                kind: goat2_contracts::ChatAttachmentType::File,
                name: name.into(),
                mime_type: mime.into(),
                size_bytes: 128,
                blob: None,
                duration_ms: None,
                width: None,
                height: None,
            }],
        }]
    };
    let make_shared = |path: PathBuf| {
        test_shared_with(
            Some(Arc::new(move |_, _| Some(path.clone()))),
            Some(init.clone()),
        )
        .0
    };

    let clip = dir.path().join("input");
    let render = |mime: &str| {
        make_shared(clip.clone())
            .prompt_blocks(&inputs_with("audio", "voice.wav", mime), None)
            .map(|(blocks, _)| serde_json::to_value(blocks).unwrap())
    };
    std::fs::write(&clip, b"plain text").unwrap();
    assert_eq!(
        render("audio/wav").unwrap_err(),
        "Attachment 'voice.wav' is not a valid audio file."
    );
    assert_eq!(
        render(" Audio/Vendor ; codecs=x").unwrap()[1]["mimeType"],
        "audio/vendor"
    );
    assert!(render("application/octet-stream").unwrap()[1].is_null());
    std::fs::write(&clip, b"RIFF1234WAVE").unwrap();
    for mime in ["audio/x-wav", "application/octet-stream"] {
        let blocks = render(mime).unwrap();
        assert_eq!(blocks[1]["type"], "audio");
        assert_eq!(blocks[1]["mimeType"], "audio/wav");
    }
    for path in [&empty_audio, &huge_audio] {
        let blocks = make_shared(path.clone())
            .prompt_blocks(
                &inputs_with("a", "voice.wav", "application/octet-stream"),
                None,
            )
            .unwrap();
        assert_eq!(blocks.0.len(), 1);
    }
    let empty_err = make_shared(empty_audio)
        .prompt_blocks(&inputs_with("a-empty", "empty.wav", "audio/wav"), None)
        .expect_err("empty audio attachment must fail instead of silently dropping");
    assert!(empty_err.contains("empty.wav"), "{empty_err}");

    let pdf_err = make_shared(bad_pdf)
        .prompt_blocks(&inputs_with("a-pdf", "broken.pdf", "application/pdf"), None)
        .expect_err("invalid PDF attachment must fail instead of silently dropping");
    assert!(pdf_err.contains("broken.pdf"), "{pdf_err}");

    let huge_err = make_shared(huge_audio)
        .prompt_blocks(&inputs_with("a-huge", "huge.mp3", "audio/mpeg"), None)
        .expect_err("oversized audio attachment must fail instead of silently dropping");
    assert!(huge_err.contains("huge.mp3"), "{huge_err}");

    // Opportunistic extension-inferred audio must never crowd out a strict declared attachment.
    let big_inferred_wav = dir.path().join("big-inferred.wav");
    std::fs::write(&big_inferred_wav, b"RIFF1234WAVE").expect("write inferred wav");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&big_inferred_wav)
        .unwrap()
        .set_len(20 * 1024 * 1024)
        .unwrap();
    let strict_pdf = dir.path().join("strict.pdf");
    std::fs::write(&strict_pdf, b"%PDF-1.7\n").expect("write strict pdf");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&strict_pdf)
        .unwrap()
        .set_len(11 * 1024 * 1024)
        .unwrap();
    let wav_path = big_inferred_wav.clone();
    let pdf_path = strict_pdf.clone();
    let mixed_shared = test_shared_with(
        Some(Arc::new(move |_, a| match a.id.as_str() {
            "a-wav" => Some(wav_path.clone()),
            "a-pdf" => Some(pdf_path.clone()),
            _ => None,
        })),
        Some(init),
    )
    .0;
    let mixed_inputs = vec![EngineInput {
        input_id: InputId::from("in-mixed"),
        kind: goat2_engine_api::EngineInputKind::Prompt,
        text: "Review both".into(),
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        attachments: vec![
            goat2_contracts::ChatAttachment {
                id: "a-wav".into(),
                kind: goat2_contracts::ChatAttachmentType::File,
                name: "big-inferred.wav".into(),
                mime_type: "application/octet-stream".into(),
                size_bytes: 20 * 1024 * 1024,
                blob: None,
                duration_ms: None,
                width: None,
                height: None,
            },
            goat2_contracts::ChatAttachment {
                id: "a-pdf".into(),
                kind: goat2_contracts::ChatAttachmentType::File,
                name: "strict.pdf".into(),
                mime_type: "application/pdf".into(),
                size_bytes: 11 * 1024 * 1024,
                blob: None,
                duration_ms: None,
                width: None,
                height: None,
            },
        ],
    }];
    let (mixed_blocks, _) = mixed_shared
        .prompt_blocks(&mixed_inputs, None)
        .expect("inferred audio must yield budget to strict PDF");
    let mixed_json = serde_json::to_value(mixed_blocks).unwrap();
    assert_eq!(mixed_json.as_array().unwrap().len(), 2);
    assert_eq!(mixed_json[1]["type"], "resource");
    assert_eq!(mixed_json[1]["resource"]["mimeType"], "application/pdf");
}

#[test]
fn text_generation_declines_legacy_elicitation_with_action_envelope() {
    use super::super::shared_requests::text_generation_request_reply;
    assert_eq!(
        text_generation_request_reply("session/elicitation"),
        Some(json!({ "action": { "action": "decline" } }))
    );
    assert_eq!(
        text_generation_request_reply("_session/elicitation"),
        Some(json!({ "action": { "action": "decline" } }))
    );
    assert_eq!(
        text_generation_request_reply("elicitation/create"),
        Some(json!({ "action": "decline" }))
    );
    assert_eq!(
        text_generation_request_reply("session/request_permission"),
        Some(json!({ "outcome": { "outcome": "cancelled" } }))
    );
}

#[tokio::test]
async fn agy_auto_shell_selects_once_without_opening_an_approval() {
    for session in ["sess-1", "child-1"] {
        let (shared, mut rx) = antigravity_steering_shared();
        shared.state.lock().unwrap().turn = Some(antigravity_turn(&shared));
        shared.policy.lock().unwrap().runtime_mode = goat2_contracts::RuntimeMode::Auto;
        session_update(
            &shared,
            json!({"sessionUpdate":"tool_call","toolCallId":"cmd","kind":"execute",
            "title":"Run command?","rawInput":{"CommandLine": if session == "sess-1" { "pwd" } else { "other" }},
            "status":"pending"}),
        );
        let params = json!({"sessionId":session,
            "toolCall":{"toolCallId":"cmd","title":"Run command?","kind":"execute",
                "rawInput":{"CommandLine":"pwd"}},
            "options":[{"optionId":"always","kind":"allow_always","name":"Always"},
                {"optionId":"once","kind":"allow_once","name":"Once"},
                {"optionId":"deny","kind":"reject_once","name":"Deny"}]});
        let (responder, mut answers) =
            test_responder("session/request_permission", params.clone()).await;
        shared.on_permission(params, responder);
        assert!(shared.state.lock().unwrap().pending.is_empty());
        assert!(
            !drain(&mut rx)
                .iter()
                .any(|e| matches!(e, EngineEvent::RequestOpened { .. }))
        );
        let line = tokio::time::timeout(
            Duration::from_secs(10),
            futures::StreamExt::next(&mut answers),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(line.contains("\"once\""), "{line}");
    }
}

#[tokio::test]
async fn agy_auto_shell_keeps_plan_conflicts_and_persistent_grants_gated() {
    for case in [
        "plan",
        "conflict",
        "persistent",
        "duplicate",
        "approval-required",
    ] {
        let (shared, mut rx) = antigravity_steering_shared();
        shared.state.lock().unwrap().turn = Some(antigravity_turn(&shared));
        shared.policy.lock().unwrap().runtime_mode = if case == "approval-required" {
            goat2_contracts::RuntimeMode::ApprovalRequired
        } else {
            goat2_contracts::RuntimeMode::Auto
        };
        let mut params = json!({"sessionId":"sess-1",
            "toolCall":{"toolCallId":"cmd","title":"Run ls","kind":"execute","rawInput":{"CommandLine":"ls"}},
            "options":[{"optionId":"always","kind":"allow_always","name":"Always"},
                {"optionId":"deny","kind":"reject_once","name":"Deny"}]});
        if case != "persistent" {
            params["options"]
                .as_array_mut()
                .unwrap()
                .push(json!({"optionId":"once","kind":"allow_once","name":"Once"}));
        }
        if case == "duplicate" {
            params["options"][0]["optionId"] = json!("once");
        }
        if case == "plan" {
            shared.state.lock().unwrap().interaction_mode =
                Some(goat2_contracts::ProviderInteractionMode::Plan);
        }
        if case == "conflict" {
            session_update(
                &shared,
                json!({"sessionUpdate":"tool_call","toolCallId":"cmd","kind":"execute",
                "title":"Run command?","rawInput":{"CommandLine":"other"},"status":"pending"}),
            );
        }
        let (responder, _answers) =
            test_responder("session/request_permission", params.clone()).await;
        shared.on_permission(params, responder);
        assert!(
            drain(&mut rx)
                .iter()
                .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
            "{case}"
        );
    }
}

#[tokio::test]
async fn agy_child_shell_approval_checks_the_same_sessions_raw_update() {
    for previous in ["pwd", "other", "replaced"] {
        let (shared, mut rx) = antigravity_steering_shared();
        shared.state.lock().unwrap().turn = Some(antigravity_turn(&shared));
        shared.policy.lock().unwrap().runtime_mode = goat2_contracts::RuntimeMode::Auto;
        for (session, command) in [("sess-1", "pwd"), ("child-1", previous)] {
            shared.on_notification(
                "session/update",
                json!({"sessionId":session,"update":{
                "sessionUpdate":"tool_call","toolCallId":"cmd","kind":"execute",
                "title":"Run command?","rawInput":{"CommandLine":command},"status":"pending"}}),
            );
        }
        if previous == "replaced" {
            shared.on_notification("session/update", json!({"sessionId":"child-1","update":{
                "sessionUpdate":"tool_call_update","toolCallId":"cmd","rawInput":{"CommandLine":"pwd"}}}));
        }
        let params = json!({"sessionId":"child-1",
            "toolCall":{"toolCallId":"cmd","title":"Run command?","kind":"execute",
                "rawInput":{"CommandLine":"pwd"}},
            "options":[{"optionId":"once","kind":"allow_once","name":"Once"},
                {"optionId":"deny","kind":"reject_once","name":"Deny"}]});
        let (responder, mut answers) =
            test_responder("session/request_permission", params.clone()).await;
        shared.on_permission(params, responder);
        let events = drain(&mut rx);
        match previous {
            "pwd" => {
                let line = tokio::time::timeout(
                    Duration::from_secs(5),
                    futures::StreamExt::next(&mut answers),
                )
                .await
                .expect("permission response")
                .expect("response line");
                assert!(line.contains("\"once\""), "{previous}: {line}");
                assert!(
                    !events
                        .iter()
                        .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
                    "{previous}"
                );
            }
            "other" => {
                // Live contradiction between latest recorded update ("other") and permission ("pwd").
                let line = tokio::time::timeout(
                    Duration::from_secs(5),
                    futures::StreamExt::next(&mut answers),
                )
                .await
                .expect("permission response")
                .expect("response line");
                assert!(line.contains("\"deny\""), "{previous}: {line}");
                let refused = events.iter().any(|e| match e {
                    EngineEvent::ItemCompleted { item, .. } => match &item.body {
                        TurnItemBody::SystemNotice { message, .. } => {
                            message.starts_with("GOAT refused a tool approval")
                        }
                        _ => false,
                    },
                    _ => false,
                });
                assert!(refused, "{previous}: expected refusal notice in {events:?}");
            }
            _ => {
                // "replaced": pre-approval update replaced "replaced" with "pwd", so auto_shell
                // still denies auto-allow (`input_changed`) and opens an approval card for "pwd".
                assert!(
                    events
                        .iter()
                        .any(|e| matches!(e, EngineEvent::RequestOpened { .. })),
                    "{previous}: expected RequestOpened in {events:?}"
                );
            }
        }
    }
}
