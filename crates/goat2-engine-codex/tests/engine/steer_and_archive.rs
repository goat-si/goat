use super::*;

fn turn_settings_with(
    model: &str,
    effort: Option<&str>,
    service_tier: Option<&str>,
    mode: RuntimeMode,
) -> TurnSettings {
    let mut options = Vec::new();
    if let Some(effort) = effort {
        options.push(json!({"id": "reasoningEffort", "value": effort}));
    }
    if let Some(tier) = service_tier {
        options.push(json!({"id": "serviceTier", "value": tier}));
    }
    let selection = serde_json::from_value(json!({
        "instanceId": "codex",
        "model": model,
        "options": (!options.is_empty()).then_some(options),
    }))
    .unwrap();
    TurnSettings {
        run_id: Some(goat2_contracts::RunId::new("run-steer-1")),
        ..TurnSettings::new(selection, mode)
    }
}

#[tokio::test]
async fn steer_declines_when_model_effort_or_service_tier_changed_via_set_config() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        60,
        &thread,
        "turn-60",
    ));
    // This Codex cannot change a running turn: it is asked once.
    entries.extend(rpc_err(
        59,
        "turn/settings/update",
        json!({
            "threadId": thread, "turnId": "turn-60", "model": "gpt-6.1-terra", "effort": "low",
            "serviceTier": null, "approvalsReviewer": "user"
        }),
        -32601,
        "method not found",
    ));
    // Only the matching steer after restoring (model, effort, service_tier) should hit the wire.
    entries.extend([
        adopting_steer(61, &thread, "turn-60", "goat-input-ok"),
        steer_taken(61, "turn-60"),
        turn_completed(&thread, "turn-60", "completed"),
    ]);

    let mut h = start_syn("steer-settings-mismatch", entries).await;
    let base = settings(RuntimeMode::ApprovalRequired);
    let turn = accepted(start_msg(&h, "goat-input-1", "hi").await);
    assert_eq!(turn, "turn-60");
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;

    for (model, effort, tier, id, text, expected) in [
        (
            "gpt-6.1-terra",
            "low",
            None,
            "goat-input-model",
            "switch model",
            "turn/steer",
        ),
        (
            base.model_selection.model.as_str(),
            "high",
            None,
            "goat-input-effort",
            "raise effort",
            "effort",
        ),
        (
            base.model_selection.model.as_str(),
            "low",
            Some("fast"),
            "goat-input-tier",
            "enable fast",
            "service tier",
        ),
    ] {
        h.session
            .set_config(&turn_settings_with(
                model,
                Some(effort),
                tier,
                RuntimeMode::ApprovalRequired,
            ))
            .await
            .unwrap();
        let declined = h.session.steer(&turn, input(id, text)).await;
        assert!(
            matches!(&declined, SteerResult::Declined { reason } if reason.contains(expected)),
            "{declined:?}"
        );
    }

    // Matching (model, effort, service_tier) with only RuntimeMode changed -> steer succeeds.
    h.session
        .set_config(&settings(RuntimeMode::FullAccess))
        .await
        .unwrap();
    assert_eq!(
        h.session.steer(&turn, input("goat-input-ok", "hi")).await,
        SteerResult::Accepted
    );

    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn adopting_steer_refuses_when_settings_differ_from_previous_turn() {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        60,
        &thread,
        "turn-60",
    ));
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "turn-60", "completed"),
    ]);
    entries.extend(foreign_started(&thread, "foreign-turn"));
    // Only the matching start adopts the foreign turn.
    entries.extend([
        marker(1),
        adopting_steer(61, &thread, "foreign-turn", "goat-input-match"),
        steer_taken(61, "foreign-turn"),
        thread_idle(&thread),
        turn_completed(&thread, "foreign-turn", "completed"),
    ]);

    let mut h = start_syn("adopt-settings-mismatch", entries).await;
    let base = settings(RuntimeMode::ApprovalRequired);
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "hi").await),
        "turn-60"
    );
    // Read before the start's answer, the marker overtakes the turn's own frames.
    let ended = until(&mut h, is_finished).await;
    if !ended.iter().any(is_marker) {
        until_marker(&mut h).await;
    }

    for (model, effort, tier) in [
        ("gpt-6.1-terra", "low", None),
        (base.model_selection.model.as_str(), "high", None),
        (base.model_selection.model.as_str(), "low", Some("fast")),
    ] {
        let refused = h
            .session
            .start_turn(
                input("goat-input-changed", "hi"),
                &turn_settings_with(model, Some(effort), tier, RuntimeMode::ApprovalRequired),
            )
            .await;
        assert!(
            matches!(
                &refused,
                TurnStartResult::RefusedUnowned { reason }
                    if reason.contains("model, effort, or service tier")
            ),
            "{refused:?}"
        );
    }

    assert_eq!(
        accepted(start_msg(&h, "goat-input-match", "hi").await),
        "foreign-turn"
    );
    until(&mut h, is_finished).await;
    finish(h).await;
}

#[test]
fn archived_child_subagents_are_skipped_cleanly() {
    use goat2_engine_codex::protocol::server::CollabAgentState;
    use goat2_engine_codex::subagents::{Emit, Spawn, Subagents, TurnStart, collab_status};
    use std::collections::BTreeMap;

    assert_eq!(collab_status("archived"), Some(TurnItemStatus::Cancelled));

    let mut subagents = Subagents::default();
    // 1. Archiving an active child settles it as Cancelled and clears activity.
    assert_eq!(
        subagents.register(Spawn {
            thread: "child-live",
            item_id: "call:child-live".into(),
            origin_turn: "turn-1",
            ordinal: 0,
            started_ms: 1_000,
            prompt: "Investigate",
            title: None,
        }),
        Some(Emit::Live("child-live".into()))
    );
    assert!(subagents.any_active());
    assert_eq!(
        subagents.archive("child-live"),
        Some(Emit::Final("child-live".into()))
    );
    assert!(subagents.is_archived("child-live"));
    assert!(!subagents.any_active());

    // 2. Subsequent turns, resumes, or state updates for an archived child are skipped.
    assert_eq!(
        subagents.turn_started("child-live", "late-turn"),
        TurnStart::Nothing
    );
    subagents.resume(&["child-live".into()]);
    let mut states = BTreeMap::new();
    states.insert(
        "child-live".into(),
        CollabAgentState {
            status: "running".into(),
            message: None,
        },
    );
    assert!(subagents.states(&states).is_empty());

    // 3. A child already archived before registration (e.g. during restart/recovery) is skipped.
    assert_eq!(subagents.archive("child-pre-archived"), None);
    assert_eq!(
        subagents.register(Spawn {
            thread: "child-pre-archived",
            item_id: "call:child-pre-archived".into(),
            origin_turn: "turn-2",
            ordinal: 1,
            started_ms: 2_000,
            prompt: "Stale child",
            title: None,
        }),
        None
    );
    assert!(!subagents.is_known("child-pre-archived"));
    assert!(!subagents.any_active());

    // 4. Unarchiving permits future registration again.
    subagents.unarchive("child-pre-archived");
    assert!(!subagents.is_archived("child-pre-archived"));
}

/// Covers both normal order and a late turn/start answer arriving after the child's frames.
#[tokio::test]
async fn archived_child_thread_notification_cancels_subagent_and_skips_reopen() {
    for late_answer in [false, true] {
        archived_child_scenario(late_answer).await;
    }
}

/// `late_answer`: the turn/start answer comes only after every frame of the child.
async fn archived_child_scenario(late_answer: bool) {
    let (mut entries, thread, _) = basic_prefix("thread/started");
    entries.extend(later_turn(
        &basic_turn_start_template(&thread),
        60,
        &thread,
        "turn-60",
    ));
    // later_turn ends with the turn/start answer, then turn/started.
    let answer = entries.remove(entries.len() - 2);
    let answer_at = entries.len() - 1;
    // Spawn, archive, then send a late turn/started on the archived child (must be ignored).
    entries.extend([
        item_event(
            "item/completed",
            &thread,
            "turn-60",
            json!({
                "type": "collabAgentToolCall", "id": "call-spawn-1", "tool": "spawnAgent",
                "status": "completed", "prompt": "Check logs",
                "receiverThreadIds": ["child-thr-1"],
                "agentsStates": {"child-thr-1": {"status": "running"}}
            }),
        ),
        emit(json!({"method": "thread/archived", "params": {"threadId": "child-thr-1"}})),
        child_turn_started("child-thr-1", "child-late-turn"),
    ]);
    if late_answer {
        let Entry::EmitInbound { label, frame, .. } = answer else {
            panic!("later_turn answers turn/start with an inbound frame");
        };
        // Scripted server latency: the child's frames are applied before the answer is.
        entries.push(Entry::EmitInbound {
            label,
            frame,
            after_ms: Some(200),
        });
    } else {
        entries.insert(answer_at, answer);
    }
    entries.extend([
        thread_idle(&thread),
        turn_completed(&thread, "turn-60", "completed"),
    ]);
    // Once quiet, only the parent thread is polled for background terminals (never the archived child).
    entries.extend(terminals_list(62, &thread, json!([])));

    let mut h = start_syn("archived-child-hygiene", entries).await;
    assert_eq!(
        accepted(start_msg(&h, "goat-input-1", "hi").await),
        "turn-60"
    );
    let events = until(&mut h, is_finished).await;
    let statuses: Vec<TurnItemStatus> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                ..
            } if subagent_id == "child-thr-1" => Some(status.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        statuses,
        vec![TurnItemStatus::Running, TurnItemStatus::Cancelled],
        "{events:#?}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while h.session.has_pending_background_work() {
        assert!(
            std::time::Instant::now() < deadline,
            "archived child kept session busy after parent terminals list answered empty"
        );
        // discipline-allow: test-fixed-sleep bounded poll waiting for TerminalsListed to clear busy flag
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    finish(h).await;
}
