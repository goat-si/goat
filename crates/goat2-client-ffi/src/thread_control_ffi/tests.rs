use super::*;

#[test]
fn guard_handle_exposes_modes_and_expiry() {
    let plan = r#"{"instanceId":"codex","model":"m","interactionMode":"plan"}"#;
    let guard = ModelSwitchGuardHandle::with_timeouts(10, 10);
    let pending = guard
        .begin_switch("t".into(), "r".into(), plan.into(), None, None, 0)
        .expect("begin");
    assert_eq!(pending.target_interaction_mode.as_deref(), Some("plan"));
    let config = guard.effective_config("t".into()).expect("config");
    assert_eq!(config.and_then(|c| c.interaction_mode), Some("plan".into()));
    assert_eq!(guard.expire_switch("t".into(), 9), Ok(None));
    let expired = guard.expire_switch("t".into(), 10).expect("expire");
    assert!(expired.is_some_and(|result| result.pending.is_none()));
}

fn local() -> FfiLocalTurnInput {
    FfiLocalTurnInput {
        now_ms: 0,
        local_stop: None,
        thread_busy: false,
        has_pending_background_work: None,
        can_force_stop: true,
        is_cloud_task: false,
        session_owns_process: None,
        follow_up_behavior: Some(FfiFollowUpBehavior::Steer),
        alternate_modifier: false,
        redirects_approval: false,
        supports_steering: None,
        steers_during_compaction: false,
        local_compact_pending: false,
        driver: None,
        provider_display_name: None,
        last_activity_at_ms: None,
    }
}

#[test]
fn projector_handle_reports_the_running_turn() {
    let handle = ThreadControlFoldProjectorHandle::new();
    let events = r#"[
        {"type":"run.started","runId":"r1","inputIds":[],"at":"2026-12-22T01:00:00Z"},
        {"type":"input.accepted","inputId":"q1","text":"next","mode":"followup"},
        {"type":"card_updated","card":{"id":"t","status":"running","activeRunId":"r1","followUpMode":"followup",
            "canPromoteToSteer":true,"engineRef":{"driver":"codex","id":"n"}}}
    ]"#;
    handle.apply_events_json(events.into()).expect("events");
    let turn = handle.turn_control(local()).expect("turn");
    assert!(turn.can_promote_to_steer);
    assert_eq!(turn.promotable_input_ids, ["q1"]);
    assert_eq!(turn.follow_up.mode, FfiFollowUpMode::Steer);
    assert_eq!(turn.follow_up.wire_mode, "steer");
    assert_eq!(
        turn.provider_starting_label.as_deref(),
        Some("Starting Codex")
    );

    let stuck = r#"{"id":"t","status":"running","activeRunId":"r1","canPromoteToSteer":false,
        "runStop":{"runId":"r1","requestedAt":"2026-12-22T01:00:01Z","unresponsiveAt":"2026-12-22T01:00:11Z","background":false},
        "providerWait":{"state":"exhausted","runId":"r1","failure":{"class":"usage_limit","message":"slow down"},"since":"2026-12-22T01:00:00Z"}}"#;
    handle.apply_card_overlay_json(stuck.into()).expect("card");
    let turn = handle.turn_control(local()).expect("turn");
    let stop = turn.run_stop.expect("stop");
    assert_eq!(stop.phase, FfiRunStopPhase::Unresponsive);
    assert!(stop.can_force_stop);
    assert_eq!(
        turn.steer_block_reason,
        Some(FfiSteerBlockReason::StopRequested)
    );
    assert!(turn.follow_up.steer_unavailable);
    let wait = turn.provider_wait.expect("wait");
    assert!(wait.offer_recovery);
    assert_eq!(wait.detail_parts[0].text, "slow down");

    let snapshot = handle.snapshot().expect("snapshot");
    assert!(
        snapshot
            .turn
            .run_stop
            .is_some_and(|stop| !stop.can_force_stop)
    );
}

#[test]
fn stop_steer_and_starting_label_work_without_a_projector() {
    let stop = resolve_run_stop(FfiRunStopInput {
        host_stop: None,
        local_stop: Some(FfiLocalStopRequest {
            run_id: Some("r1".into()),
            requested_at_ms: 1_000,
        }),
        active_run_id: Some("r1".into()),
        thread_busy: false,
        fenced: false,
        has_pending_background_work: None,
        can_force_stop: false,
        driver: None,
        is_cloud_task: false,
        session_owns_process: None,
        now_ms: 2_000,
    })
    .expect("contained")
    .expect("stop");
    assert_eq!(
        (stop.phase, stop.recheck_at_ms),
        (FfiRunStopPhase::Stopping, Some(11_000))
    );

    let compacting = FfiSteerInput {
        run_active: true,
        fenced: false,
        run_starting: false,
        stop_requested: false,
        compact_command_active: false,
        compaction_running: true,
        steers_during_compaction: false,
        host_can_promote: Some(true),
        supports_steering: None,
    };
    assert_eq!(
        steer_block_reason(compacting),
        Ok(Some(FfiSteerBlockReason::Compacting))
    );
    assert_eq!(
        provider_starting_label(Some("acpRegistry".into()), Some("My Agent".into())),
        Ok("Starting My Agent".into())
    );
    assert_eq!(
        force_stop_supported(Some("opencode".into()), false, None),
        Ok(false)
    );
}

#[test]
fn compaction_exports_agree_on_label_mode_and_offer() {
    let done = compaction_state("completed".into(), Some(293_611), Some(12_250)).expect("state");
    assert_eq!(done.phase, FfiCompactionPhase::Completed);
    assert_eq!(done.label, "Conversation compacted 294K → 12.3K tokens");
    let mode = resolve_idle_compaction("{}".into(), "claude".into()).expect("mode");
    assert_eq!(mode, FfiIdleCompactionMode::OnReturn);
    let decision = compact_before_send(FfiCompactBeforeSendInput {
        driver: Some("claudeAgent".into()),
        idle_compaction: mode,
        supports_compact_command: true,
        thread_idle: true,
        has_conversation: true,
        has_pending_handoff: false,
        has_open_request: false,
        queue_held: false,
        dismissed: resume_compaction_dismissed("{}".into()).expect("answers"),
        keep_full_history: false,
        text: "go on".into(),
        used_tokens: Some(293_611),
        usage_updated_at_ms: Some(0),
        prompt_cache_ttl_ms: None,
        compacted_at_ms: None,
        compacted_tokens: None,
        now_ms: 4_199_999,
    })
    .expect("decision");
    assert_eq!(decision.block, Some(FfiCompactBeforeSendBlock::Recent));
    assert_eq!(decision.eligible_at_ms, Some(4_200_000));
    assert_eq!(is_compact_command("/compact".into(), None), Ok(true));
    assert_eq!(format_token_count(200_000), Ok("200K".into()));
}

#[test]
fn tool_visibility_exports_follow_the_saved_setting() {
    let mode = tool_call_visibility_from_setting("hideSuccessful".into()).expect("mode");
    assert_eq!(mode, FfiToolCallVisibility::HideSuccessful);
    assert_eq!(
        tool_call_visibility_setting(mode),
        Ok("hideSuccessful".into())
    );
    let items = r#"[
        {"id":"a","type":"command_execution","status":"completed","exitCode":0},
        {"id":"b","type":"command_execution","status":"completed","exitCode":1},
        {"id":"c","type":"approval_request","status":"pending"}
    ]"#;
    let decisions = tool_visibilities_json(items.into(), mode).expect("decisions");
    let visible: Vec<bool> = decisions.iter().map(|decision| decision.visible).collect();
    assert_eq!(visible, [false, true, true]);
    assert_eq!(decisions[1].reason, FfiToolVisibilityReason::FailedCall);
    let question = FfiToolVisibilityItem {
        item_type: "user_input_request".into(),
        status: "pending".into(),
        indicates_failure: false,
        has_answer: false,
        severity: None,
        is_running_screen_cell: false,
    };
    let zen = tool_visibility(question, FfiToolCallVisibility::Zen).expect("decision");
    assert_eq!(
        (zen.visible, zen.reason),
        (true, FfiToolVisibilityReason::OpenRequest)
    );
    assert!(matches!(
        tool_visibility_json("[]".into(), mode),
        Err(FfiThreadControlError::InvalidJson { .. })
    ));
}
