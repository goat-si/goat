// discipline-allow: test-no-duplicate-sibling-file split from oversized monolith test file to stay under line budget
//! Regression tests for Codex streaming notifications, approval security, active-writer conflicts,
//! goal-resume races, and Codex 0.177.4 `clientTurnId` / `thread/metadata/list` round-trips.

use super::*;
use goat2_contracts::PlanStepStatus;
use goat2_engine_api::{EngineError, EngineSession};
use goat2_engine_codex::transport::Direction;

fn wildcard_turn_params(entries: &mut [Entry]) {
    for e in entries {
        if let Entry::ExpectOutbound {
            frame, wildcards, ..
        } = e
            && frame["method"] == "turn/start"
        {
            *wildcards = vec!["/params".into()];
        }
    }
}

#[tokio::test]
async fn reasoning_plan_deltas_and_turn_plan_updated_are_emitted() {
    let (mut entries, tid, turn_id) = basic_prefix("turn/started");
    wildcard_turn_params(&mut entries);
    entries.extend([
        emit(json!({"method": "item/reasoning/summaryTextDelta", "params": {"threadId": tid, "turnId": turn_id, "itemId": "rs-1", "delta": "Checking files"}})),
        emit(json!({"method": "item/reasoning/textDelta", "params": {"threadId": tid, "turnId": turn_id, "itemId": "rs-1", "delta": "Reading src/lib.rs"}})),
        emit(json!({"method": "item/plan/delta", "params": {"threadId": tid, "turnId": turn_id, "itemId": "pl-1", "delta": "1. Fix bug"}})),
        emit(json!({"method": "turn/plan/updated", "params": {"threadId": tid, "turnId": turn_id, "explanation": "Initial plan", "plan": [{"step": "Audit", "status": "completed"}, {"step": "Patch", "status": "inProgress"}, {"step": "Verify", "status": "pending"}]}})),
        turn_completed(&tid, &turn_id, "completed"),
    ]);
    let mut h = start(
        &synthetic("codex-plan-reasoning", entries),
        RuntimeMode::FullAccess,
        None,
        |_| {},
    )
    .await;
    accepted(
        h.session
            .start_turn(input("in-1", "plan it"), &settings(RuntimeMode::FullAccess))
            .await,
    );
    let events = until(&mut h, is_finished).await;
    for (want_kind, want_text) in [
        (ContentStreamKind::ReasoningSummaryText, "Checking files"),
        (ContentStreamKind::ReasoningText, "Reading src/lib.rs"),
        (ContentStreamKind::PlanText, "1. Fix bug"),
    ] {
        assert!(
            events.iter().any(|e| matches!(e, EngineEvent::ContentDelta { stream_kind, text, .. } if *stream_kind == want_kind && text == want_text)),
            "missing {want_kind:?}: {events:#?}"
        );
    }
    let (steps, explanation) = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::TodoList {
                    steps, explanation, ..
                } => Some((steps.clone(), explanation.clone())),
                _ => None,
            },
            _ => None,
        })
        .expect("TodoList from turn/plan/updated");
    assert_eq!(explanation.as_deref(), Some("Initial plan"));
    assert_eq!(
        steps.iter().map(|s| s.status.clone()).collect::<Vec<_>>(),
        vec![
            PlanStepStatus::Completed,
            PlanStepStatus::Running,
            PlanStepStatus::Pending
        ]
    );
    finish(h).await;
}

#[tokio::test]
async fn session_allowance_never_auto_accepts_network_or_human_or_restricted_commands() {
    let (mut entries, tid, turn_id) = basic_prefix("turn/started");
    wildcard_turn_params(&mut entries);
    entries.extend([
        emit(json!({"id": 100, "method": "item/commandExecution/requestApproval", "params": {"threadId": tid, "turnId": turn_id, "itemId": "cmd-1", "command": "ls -la"}})),
        expect(json!({"id": 100, "result": {"decision": "acceptForSession"}})),
        emit(json!({"id": 101, "method": "item/commandExecution/requestApproval", "params": {"threadId": tid, "turnId": turn_id, "itemId": "cmd-2", "command": "curl https://evil.test", "networkApprovalContext": {"protocol": "https", "host": "evil.test"}}})),
        expect(json!({"id": 101, "result": {"decision": "decline"}})),
        emit(json!({"id": 102, "method": "item/commandExecution/requestApproval", "params": {"threadId": tid, "turnId": turn_id, "itemId": "cmd-3", "command": "sudo rm -rf /tmp/x", "kind": "humanCommand", "availableDecisions": ["accept", "decline", "cancel"]}})),
        expect(json!({"id": 102, "result": {"decision": "accept"}})),
        turn_completed(&tid, &turn_id, "completed"),
    ]);
    let mut h = start_syn("codex-approval-guard", entries).await;
    accepted(start_msg(&h, "in-1", "run").await);

    let (_, key1, _, _, _) = next_request(&mut h).await;
    answer_req(&h, &key1, RequestOutcome::AcceptForSession).await;

    let assert_no_session_opt = |item: Option<Box<goat2_contracts::TurnItem>>| {
        let TurnItemBody::ApprovalRequest { options, .. } = &item.expect("approval item").body
        else {
            panic!("expected ApprovalRequest");
        };
        let opts = options.as_ref().expect("explicit options");
        assert!(
            !opts
                .iter()
                .any(|o| o.decision == ApprovalDecision::AcceptForSession),
            "must not offer AcceptForSession: {opts:?}"
        );
    };

    let (_, key2, _, _, item2) = next_request(&mut h).await;
    assert_no_session_opt(item2);
    answer_req(&h, &key2, RequestOutcome::Decline).await;

    let (_, key3, _, _, item3) = next_request(&mut h).await;
    assert_no_session_opt(item3);
    assert!(
        h.session
            .answer_request(&key3, req_answer(RequestOutcome::AcceptForSession))
            .await
            .is_err(),
        "AcceptForSession must be rejected when excluded by availableDecisions"
    );
    answer_req(&h, &key3, RequestOutcome::Accept).await;

    let events = until(&mut h, is_finished).await;
    assert!(matches!(
        events.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Done,
            ..
        })
    ));
    finish(h).await;
}

#[tokio::test]
async fn active_writer_rpc_error_maps_to_actionable_conflict_guidance() {
    let out_wild = |id: u64, method: &str| {
        expect_wild(
            json!({"id": id, "method": method, "params": {}}),
            &["/params"],
        )
    };
    let handshake = || {
        vec![
            out_wild(1, "initialize"),
            ok(1, json!({"userAgent": "fake"})),
            expect(json!({"method": "initialized"})),
        ]
    };

    // 1a) thread/resume active-writer conflict auto-forks to a fresh writer thread.
    let mut fork_ok = handshake();
    fork_ok.extend([
        out_wild(2, "thread/resume"),
        err(
            2,
            -32600,
            "thread existing-thr already has an active writer",
        ),
        out_wild(3, "thread/fork"),
        ok(
            3,
            json!({"thread": {"id": "forked-thr", "status": {"type": "idle"}}}),
        ),
    ]);
    let forked = start(
        &synthetic("codex-active-writer-resume-auto-fork", fork_ok),
        RuntimeMode::FullAccess,
        Some("existing-thr"),
        |_| {},
    )
    .await;
    assert_eq!(forked.engine_ref.id, "forked-thr");
    finish(forked).await;

    // 1b) thread/resume active-writer conflict whose thread/fork fallback fails maps to guidance.
    let mut fork_err = handshake();
    fork_err.extend([
        out_wild(2, "thread/resume"),
        err(2, -32600, "thread already has an active writer"),
        out_wild(3, "thread/fork"),
        err(3, -32601, "method not found"),
    ]);
    let Err(e) = CodexEngineFactory::new(options(&synthetic(
        "codex-active-writer-resume-fork-fail",
        fork_err,
    )))
    .start(spec(RuntimeMode::FullAccess, Some("existing-thr")))
    .await
    else {
        panic!("resume should fail when thread/fork fallback fails");
    };
    let msg = e.to_string().to_ascii_lowercase();
    assert!(
        msg.contains("another client") && msg.contains("active writer"),
        "{msg}"
    );

    // 2) turn/start active-writer conflict declines with guidance and retires the stale session.
    let (mut entries, _, _) = basic_prefix("turn/start");
    wildcard_turn_params(&mut entries);
    let ts_id = match entries.last() {
        Some(Entry::ExpectOutbound { frame, .. }) => frame["id"].as_u64().unwrap(),
        _ => unreachable!(),
    };
    entries.push(err(ts_id, -32600, "thread already has an active writer"));
    let mut h = start(
        &synthetic("codex-active-writer-turn", entries),
        RuntimeMode::FullAccess,
        None,
        |_| {},
    )
    .await;
    match h
        .session
        .start_turn(input("in-1", "hi"), &settings(RuntimeMode::FullAccess))
        .await
    {
        TurnStartResult::Declined { reason } => {
            let lower = reason.to_ascii_lowercase();
            assert!(
                lower.contains("another client") && lower.contains("active writer"),
                "{reason}"
            );
        }
        other => panic!("expected Declined, got {other:?}"),
    }
    let events = until(&mut h, |e| matches!(e, EngineEvent::Exited { .. })).await;
    let Some(EngineEvent::Exited { reason }) = events.last() else {
        unreachable!()
    };
    assert!(
        reason.to_ascii_lowercase().contains("active writer"),
        "{reason}"
    );
    h.session.shutdown().await;
}

#[tokio::test]
async fn goal_resume_delayed_activation_answer_after_completion_does_not_rearm_goal() {
    let (mut entries, thread, turn) = basic_prefix("thread/started");
    entries.extend(goal_get(3, &thread, goal_obj(&thread, "paused")));
    let mut turn_entries = shifted_basic_turn(1, None, true);
    wildcard_turn_params(&mut turn_entries);
    entries.extend(turn_entries);
    entries.extend([
        expect(json!({"id": 6, "method": "thread/goal/set", "params": {"threadId": thread, "status": "active"}})),
        goal_updated(&thread, "complete"),
        thread_idle(&thread),
        turn_completed(&thread, &turn, "completed"),
        emit_after(json!({"id": 6, "result": {"goal": {"status": "active"}}}), 50),
    ]);
    let mut h = start_syn("goal-resume-delayed-activation-answer", entries).await;
    assert_eq!(
        start_msg(&h, "goat-input-1", "/goal resume").await,
        TurnStartResult::Accepted { turn_id: turn }
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn codex_0_177_4_client_turn_id_and_thread_metadata_list_session_round_trip() {
    const SESSION_TOK: &str = "test-token-0123456789abcdef";
    let (mut entries, thread, turn) = basic_prefix("thread/started");
    entries.extend(rpc(
        3,
        "thread/metadata/list",
        json!({"threadId": thread, "turnId": "turn-native-1", "cursor": "cur-0", "limit": 128}),
        json!({
            "data": [{
                "turnId": "turn-native-1",
                "firstSeenOrdinal": 1,
                "sourceItemId": "item-1",
                "record": {
                    "type": "steer",
                    "contentIndex": 0,
                    "input": {"type": "text", "text": format!("leak {SESSION_TOK} and sk-proj-ABCDEFGHIJKLMNOP1234")}
                }
            }],
            "nextCursor": "cur-next",
            "unavailableTurnIds": []
        }),
    ));
    entries.extend(rpc_err(
        4,
        "thread/metadata/list",
        json!({"threadId": thread, "turnId": "unsupported-sim"}),
        -32601,
        &format!("Unknown method thread/metadata/list (tok {SESSION_TOK})"),
    ));
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        5,
        &thread,
        &turn,
    ));
    wildcard_turn_params(&mut entries);
    entries.push(turn_completed(&thread, &turn, "completed"));

    let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
    let tap_buf = Arc::clone(&captured);
    let mut o = options(&synthetic("codex-0-177-4", entries));
    o.tap = Some(Arc::new(move |dir, frame| {
        if dir == Direction::Outbound {
            tap_buf.lock().unwrap().push(frame.clone());
        }
    }));
    let (session, mut events, _engine_ref) = CodexEngineFactory::new(o)
        .start_codex(spec(RuntimeMode::FullAccess, None))
        .await
        .expect("start codex session");

    // 1. Blank turn_id rejected locally without touching the wire.
    assert!(matches!(
        session
            .list_thread_metadata(Some("   "), None, Some(10))
            .await,
        Err(EngineError::Unsupported(_))
    ));

    // 2. Round-trips, clamps limit to 128, and redacts session token + shared API key.
    let page = session
        .list_thread_metadata(Some("turn-native-1"), Some("cur-0"), Some(500))
        .await
        .expect("list_thread_metadata");
    assert_eq!(
        (page.data.len(), page.next_cursor.as_deref()),
        (1, Some("cur-next"))
    );
    let text = page.data[0]
        .record
        .pointer("/input/text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        !text.contains(SESSION_TOK) && !text.contains("sk-proj-ABCDEFGHIJKLMNOP1234"),
        "{text}"
    );

    // 3. -32601 maps to EngineError::Unsupported with diagnostic scrubbing.
    match session
        .list_thread_metadata(Some("unsupported-sim"), None, None)
        .await
        .unwrap_err()
    {
        EngineError::Unsupported(msg) => assert!(!msg.contains(SESSION_TOK), "{msg}"),
        other => panic!("expected Unsupported, got {other:?}"),
    }

    // 4. turn/start forwards clientTurnId from TurnSettings.run_id.
    let started = session
        .start_turn(
            input("in-1", "hello"),
            &settings_for(RuntimeMode::FullAccess, "run-client-turn-42"),
        )
        .await;
    accepted(started);
    let finished = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(ev) = events.recv().await {
            if is_finished(&ev) {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    assert!(finished, "turn should finish cleanly");
    session.shutdown().await;

    let frames = captured.lock().unwrap();
    let meta_req = frames
        .iter()
        .find(|f| f["method"] == "thread/metadata/list" && f["params"]["turnId"] == "turn-native-1")
        .expect("thread/metadata/list frame sent");
    assert_eq!(
        (&meta_req["params"]["limit"], &meta_req["params"]["cursor"]),
        (&json!(128), &json!("cur-0"))
    );
    let turn_req = frames
        .iter()
        .find(|f| f["method"] == "turn/start")
        .expect("turn/start frame sent");
    assert_eq!(
        turn_req["params"]["clientTurnId"],
        json!("run-client-turn-42")
    );
}
