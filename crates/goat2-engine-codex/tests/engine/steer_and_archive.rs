use super::*;
use goat2_contracts::{ProviderOptionSelection, ProviderOptionSelectionValue};

fn turn_settings_with(
    model: &str,
    effort: Option<&str>,
    service_tier: Option<&str>,
    mode: RuntimeMode,
) -> TurnSettings {
    let mut options = Vec::new();
    if let Some(effort) = effort {
        options.push(ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: ProviderOptionSelectionValue::Text(effort.into()),
        });
    }
    if let Some(tier) = service_tier {
        options.push(ProviderOptionSelection {
            id: "serviceTier".into(),
            value: ProviderOptionSelectionValue::Text(tier.into()),
        });
    }
    TurnSettings {
        run_id: Some(goat2_contracts::RunId::new("run-steer-1")),
        ..TurnSettings::new(
            ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: model.into(),
                options: (!options.is_empty()).then_some(options),
            },
            mode,
        )
    }
}

#[tokio::test]
async fn steer_declines_when_model_effort_or_service_tier_changed_via_set_config() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = basic_turn_start_template(&thread);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(later_turn(&template, 60, &thread, "turn-60"));
    // This Codex cannot change a running turn: it is asked once.
    entries.push(expect(
        json!({"id": 59, "method": "turn/settings/update", "params": {
        "threadId": thread, "turnId": "turn-60", "model": "gpt-6.1-terra", "effort": "low",
        "serviceTier": null, "approvalsReviewer": "user"}}),
    ));
    entries.push(emit(
        json!({"id": 59, "error": {"code": -32601, "message": "method not found"}}),
    ));
    // Only the matching steer after restoring (model, effort, service_tier) should hit the wire.
    entries.push(adopting_steer(61, &thread, "turn-60", "goat-input-ok"));
    entries.push(steer_taken(61, "turn-60"));
    entries.push(turn_completed(&thread, "turn-60", "completed"));

    let mut h = start(
        &synthetic("steer-settings-mismatch", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;

    let base = settings(RuntimeMode::ApprovalRequired);
    let turn = accepted(
        h.session
            .start_turn(input("goat-input-1", "hi"), &base)
            .await,
    );
    assert_eq!(turn, "turn-60");
    until(&mut h, |e| matches!(e, EngineEvent::TurnStarted { .. })).await;

    // 1. Model change via set_config -> steer declines to queue without sending turn/steer.
    h.session
        .set_config(&turn_settings_with(
            "gpt-6.1-terra",
            Some("low"),
            None,
            RuntimeMode::ApprovalRequired,
        ))
        .await
        .unwrap();
    let declined_model = h
        .session
        .steer(&turn, input("goat-input-model", "switch model"))
        .await;
    assert!(
        matches!(&declined_model, SteerResult::Declined { reason } if reason.contains("turn/steer")),
        "{declined_model:?}"
    );

    // 2. Reasoning effort change -> steer declines to queue.
    h.session
        .set_config(&turn_settings_with(
            &base.model_selection.model,
            Some("high"),
            None,
            RuntimeMode::ApprovalRequired,
        ))
        .await
        .unwrap();
    let declined_effort = h
        .session
        .steer(&turn, input("goat-input-effort", "raise effort"))
        .await;
    assert!(
        matches!(&declined_effort, SteerResult::Declined { reason } if reason.contains("effort")),
        "{declined_effort:?}"
    );

    // 3. Service tier change -> steer declines to queue.
    h.session
        .set_config(&turn_settings_with(
            &base.model_selection.model,
            Some("low"),
            Some("fast"),
            RuntimeMode::ApprovalRequired,
        ))
        .await
        .unwrap();
    let declined_tier = h
        .session
        .steer(&turn, input("goat-input-tier", "enable fast"))
        .await;
    assert!(
        matches!(&declined_tier, SteerResult::Declined { reason } if reason.contains("service tier")),
        "{declined_tier:?}"
    );

    // 4. Matching (model, effort, service_tier) with only RuntimeMode changed -> steer succeeds.
    h.session
        .set_config(&settings(RuntimeMode::FullAccess))
        .await
        .unwrap();
    let ok = h.session.steer(&turn, input("goat-input-ok", "hi")).await;
    assert_eq!(ok, SteerResult::Accepted);

    until(&mut h, is_finished).await;
    finish(h).await;
}

#[tokio::test]
async fn adopting_steer_refuses_when_settings_differ_from_previous_turn() {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = basic_turn_start_template(&thread);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(later_turn(&template, 60, &thread, "turn-60"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    entries.extend(foreign_started(&thread, "foreign-turn"));
    entries.push(marker(1));
    // Only the matching start adopts the foreign turn.
    entries.push(adopting_steer(
        61,
        &thread,
        "foreign-turn",
        "goat-input-match",
    ));
    entries.push(steer_taken(61, "foreign-turn"));
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "foreign-turn", "completed"));

    let mut h = start(
        &synthetic("adopt-settings-mismatch", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;

    let base = settings(RuntimeMode::ApprovalRequired);
    assert_eq!(
        accepted(
            h.session
                .start_turn(input("goat-input-1", "hi"), &base)
                .await
        ),
        "turn-60"
    );
    // Read before the start's answer, the marker overtakes the turn's own frames.
    let ended = until(&mut h, is_finished).await;
    if !ended.iter().any(is_marker) {
        until_marker(&mut h).await;
    }

    for changed in [
        turn_settings_with(
            "gpt-6.1-terra",
            Some("low"),
            None,
            RuntimeMode::ApprovalRequired,
        ),
        turn_settings_with(
            &base.model_selection.model,
            Some("high"),
            None,
            RuntimeMode::ApprovalRequired,
        ),
        turn_settings_with(
            &base.model_selection.model,
            Some("low"),
            Some("fast"),
            RuntimeMode::ApprovalRequired,
        ),
    ] {
        let refused = h
            .session
            .start_turn(input("goat-input-changed", "hi"), &changed)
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

    let adopted = h
        .session
        .start_turn(input("goat-input-match", "hi"), &base)
        .await;
    assert_eq!(accepted(adopted), "foreign-turn");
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

#[tokio::test]
async fn archived_child_thread_notification_cancels_subagent_and_skips_reopen() {
    archived_child_scenario(false).await;
}

/// Codex can report the whole life of a child before GOAT has its turn/start answer. The spawn waits
/// for the answer, so the archive behind it must wait too: handled at once it overtook the spawn,
/// which was then refused as an archived thread, and the subagent never showed.
#[tokio::test]
async fn a_child_archived_before_the_turn_start_answer_still_shows_and_is_cancelled() {
    archived_child_scenario(true).await;
}

/// `late_answer`: the turn/start answer comes only after every frame of the child.
async fn archived_child_scenario(late_answer: bool) {
    let t = load("codex-0.167.0/basic.json");
    let thread = recorded_thread(&t);
    let template = basic_turn_start_template(&thread);
    let mut entries = entries_until(&t, |e| method_of(e) == Some("thread/started"));
    entries.extend(later_turn(&template, 60, &thread, "turn-60"));
    // later_turn ends with the turn/start answer, then turn/started.
    let answer = entries.remove(entries.len() - 2);
    let answer_at = entries.len() - 1;
    // Spawn a child subagent during turn-60.
    entries.push(emit(json!({
        "method": "item/completed",
        "params": {
            "threadId": thread,
            "turnId": "turn-60",
            "item": {
                "type": "collabAgentToolCall",
                "id": "call-spawn-1",
                "tool": "spawnAgent",
                "status": "completed",
                "prompt": "Check logs",
                "receiverThreadIds": ["child-thr-1"],
                "agentsStates": {
                    "child-thr-1": { "status": "running" }
                }
            }
        }
    })));
    // Child gets archived -> cancels subagent cleanly and drops terminal watch.
    entries.push(emit(json!({
        "method": "thread/archived",
        "params": { "threadId": "child-thr-1" }
    })));
    // A late turn/started on the archived child must be ignored cleanly.
    entries.push(emit(json!({
        "method": "turn/started",
        "params": {
            "threadId": "child-thr-1",
            "turn": { "id": "child-late-turn", "status": "inProgress" }
        }
    })));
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
    entries.push(thread_idle(&thread));
    entries.push(turn_completed(&thread, "turn-60", "completed"));
    // Once quiet, only the parent thread is polled for background terminals (never the archived child).
    entries.extend(terminals_list(62, &thread, json!([])));

    let mut h = start(
        &synthetic("archived-child-hygiene", entries),
        RuntimeMode::ApprovalRequired,
        None,
        |_| {},
    )
    .await;

    assert_eq!(
        accepted(
            h.session
                .start_turn(
                    input("goat-input-1", "hi"),
                    &settings(RuntimeMode::ApprovalRequired)
                )
                .await
        ),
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
