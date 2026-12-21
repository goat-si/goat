use super::*;

fn claude_descriptors_json() -> &'static str {
    r#"[
        {
            "type": "select",
            "id": "effort",
            "label": "Reasoning",
            "role": "reasoning",
            "options": [
                {"id": "low", "label": "Low"},
                {"id": "medium", "label": "Medium", "isDefault": true},
                {"id": "high", "label": "High"},
                {"id": "max", "label": "Max"},
                {"id": "ultrathink", "label": "Ultrathink"}
            ],
            "promptInjectedValues": ["ultrathink"]
        },
        {"type": "boolean", "id": "ultracode", "label": "Ultracode", "currentValue": false},
        {"type": "boolean", "id": "fastMode", "label": "Fast mode", "currentValue": false},
        {"type": "boolean", "id": "persistenceMode", "label": "Persistent", "currentValue": false}
    ]"#
}

fn codex_descriptors_json() -> &'static str {
    r#"[
        {
            "type": "select",
            "id": "reasoningEffort",
            "label": "Reasoning",
            "role": "reasoning",
            "options": [
                {"id": "minimal", "label": "Minimal"},
                {"id": "low", "label": "Low"},
                {"id": "medium", "label": "Medium", "isDefault": true},
                {"id": "high", "label": "High"},
                {"id": "xhigh", "label": "Extra High"},
                {"id": "persistent", "label": "Persistent"}
            ]
        },
        {
            "type": "select",
            "id": "serviceTier",
            "label": "Speed",
            "options": [
                {"id": "default", "label": "Standard", "isDefault": true},
                {"id": "fast", "label": "Fast"},
                {"id": "ultrafast", "label": "Ultrafast"}
            ]
        },
        {"type": "boolean", "id": "persistenceMode", "label": "Persistent", "currentValue": false}
    ]"#
}

fn gemini_descriptors_json() -> &'static str {
    r#"[
        {
            "type": "select",
            "id": "thinkingLevel",
            "label": "Thinking",
            "role": "reasoning",
            "options": [
                {"id": "low", "label": "Low"},
                {"id": "medium", "label": "Medium", "isDefault": true},
                {"id": "high", "label": "High"}
            ]
        }
    ]"#
}

#[test]
fn model_switch_never_downgrades_provider_instance_id_to_default() {
    let plan = model_switch_plan(
        "gpt-6.1-sol",
        Some("default"),
        Some("codex:work"),
        Some(r#"[{"id":"reasoningEffort","value":"high"}]"#),
        Some(codex_descriptors_json()),
    )
    .expect("preserves prior real providerInstanceId");

    assert_eq!(plan.resolved_provider_instance_id, "codex:work");
    assert!(plan.preserved_prior_provider_instance_id);
    assert_eq!(plan.switch_kind, ModelSwitchKind::SameProvider);
    assert_eq!(plan.command_type, "thread.model-selection.set");
    assert!(!plan.requires_handoff);
    assert!(
        plan.model_selection_json
            .contains(r#""instanceId":"codex:work""#)
    );

    let err = model_switch_plan("gpt-6.1-sol", Some("default"), None, None, None)
        .expect_err("must refuse placeholder default when no prior real provider exists");
    assert_eq!(err, ThreadControlError::MissingProviderInstanceId);

    let err_both = model_switch_plan("gpt-6.1-sol", None, Some("DEFAULT"), None, None)
        .expect_err("must refuse case-insensitive default");
    assert_eq!(err_both, ThreadControlError::MissingProviderInstanceId);
}

#[test]
fn model_switch_maps_codex_options_to_claude_and_strips_incompatibles() {
    let plan = model_switch_plan(
        "claude-opus-4-6",
        Some("claudeAgent"),
        Some("codex"),
        Some(
            r#"[
                {"id":"reasoningEffort","value":"xhigh"},
                {"id":"serviceTier","value":"fast"},
                {"id":"codexOnlyFlag","value":"on"}
            ]"#,
        ),
        Some(claude_descriptors_json()),
    )
    .expect("cross-provider plan");

    assert_eq!(plan.switch_kind, ModelSwitchKind::CrossProvider);
    assert_eq!(plan.command_type, "provider.switch");
    assert!(plan.requires_handoff);
    assert!(!plan.preserved_prior_provider_instance_id);
    assert_eq!(plan.stripped_option_ids, vec!["codexOnlyFlag"]);
    assert_eq!(plan.mapped_options.len(), 2);
    assert_eq!(plan.mapped_options[0].from_id, "reasoningEffort");
    assert_eq!(plan.mapped_options[0].to_id, "effort");
    assert_eq!(plan.mapped_options[0].to_value_json, "\"max\"");
    assert_eq!(plan.mapped_options[1].from_id, "serviceTier");
    assert_eq!(plan.mapped_options[1].to_id, "fastMode");
    assert_eq!(plan.mapped_options[1].to_value_json, "true");

    let parsed: serde_json::Value =
        serde_json::from_str(&plan.model_selection_json).expect("valid json");
    assert_eq!(parsed["instanceId"], "claudeAgent");
    assert_eq!(parsed["model"], "claude-opus-4-6");
    assert_eq!(
        parsed["options"],
        serde_json::json!([
            {"id": "effort", "value": "max"},
            {"id": "fastMode", "value": true}
        ])
    );
}

#[test]
fn model_switch_maps_claude_options_to_codex_and_strips_ultracode() {
    let json = sanitize_model_options(
        "gpt-6.1-sol",
        Some("codex"),
        Some("claudeAgent"),
        Some(
            r#"[
                {"id":"effort","value":"max"},
                {"id":"ultracode","value":true},
                {"id":"fastMode","value":true}
            ]"#,
        ),
        Some(codex_descriptors_json()),
    )
    .expect("sanitized json");

    let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid json");
    assert_eq!(parsed["instanceId"], "codex");
    assert_eq!(parsed["model"], "gpt-6.1-sol");
    assert_eq!(
        parsed["options"],
        serde_json::json!([
            {"id": "reasoningEffort", "value": "xhigh"},
            {"id": "serviceTier", "value": "fast"}
        ])
    );
}

#[test]
fn model_switch_handles_thought_level_thinking_level_and_cursor_booleans() {
    // thought_level -> thinkingLevel
    let plan = model_switch_plan(
        "gemini-2.5-pro",
        Some("antigravity"),
        Some("codex"),
        Some(r#"[{"id":"thought_level","value":"high"}]"#),
        Some(gemini_descriptors_json()),
    )
    .expect("gemini plan");
    assert_eq!(plan.sanitized_options.len(), 1);
    assert_eq!(plan.sanitized_options[0].id, "thinkingLevel");
    assert_eq!(
        plan.sanitized_options[0].value_string.as_deref(),
        Some("high")
    );

    // Unsupported tier (xhigh) on Gemini (only low/medium/high) is stripped safely
    let stripped_plan = model_switch_plan(
        "gemini-2.5-pro",
        Some("antigravity"),
        Some("codex"),
        Some(r#"[{"id":"reasoningEffort","value":"xhigh"}]"#),
        Some(gemini_descriptors_json()),
    )
    .expect("gemini stripped plan");
    assert!(stripped_plan.sanitized_options.is_empty());
    assert_eq!(stripped_plan.stripped_option_ids, vec!["reasoningEffort"]);

    // Cursor boolean thinking + implicit fastMode: false safety guard
    let cursor_descriptors = r#"[
        {"type": "boolean", "id": "thinking", "label": "Thinking", "currentValue": false},
        {"type": "boolean", "id": "fastMode", "label": "Fast", "currentValue": true}
    ]"#;
    let cursor_plan = model_switch_plan(
        "cursor-composer",
        Some("cursor"),
        Some("codex"),
        Some(r#"[{"id":"reasoningEffort","value":"high"}]"#),
        Some(cursor_descriptors),
    )
    .expect("cursor plan");
    let parsed: serde_json::Value =
        serde_json::from_str(&cursor_plan.model_selection_json).expect("valid json");
    assert_eq!(
        parsed["options"],
        serde_json::json!([
            {"id": "thinking", "value": true},
            {"id": "fastMode", "value": false}
        ])
    );
}

#[test]
fn model_switch_expands_legacy_ultracode_and_persistent_and_strips_prompt_injected() {
    // Legacy effort=ultracode on Claude -> effort=max (mapped from xhigh) + ultracode=true
    let claude_with_xhigh = r#"[
        {
            "type": "select",
            "id": "effort",
            "label": "Reasoning",
            "role": "reasoning",
            "options": [
                {"id": "low", "label": "Low"},
                {"id": "high", "label": "High"},
                {"id": "xhigh", "label": "Extra High"}
            ]
        },
        {"type": "boolean", "id": "ultracode", "label": "Ultracode"}
    ]"#;
    let legacy = model_switch_plan(
        "claude-opus-4-6",
        Some("claudeAgent"),
        Some("claudeAgent"),
        Some(r#"[{"id":"effort","value":"ultracode"}]"#),
        Some(claude_with_xhigh),
    )
    .expect("legacy ultracode");
    assert_eq!(legacy.sanitized_options.len(), 2);
    assert_eq!(legacy.sanitized_options[0].id, "effort");
    assert_eq!(
        legacy.sanitized_options[0].value_string.as_deref(),
        Some("xhigh")
    );
    assert_eq!(legacy.sanitized_options[1].id, "ultracode");
    assert_eq!(legacy.sanitized_options[1].value_bool, Some(true));

    // Prompt-injected choice (ultrathink) must be stripped
    let injected = model_switch_plan(
        "claude-opus-4-6",
        Some("claudeAgent"),
        Some("claudeAgent"),
        Some(r#"[{"id":"effort","value":"ultrathink"}]"#),
        Some(claude_descriptors_json()),
    )
    .expect("prompt injected stripped");
    assert!(injected.sanitized_options.is_empty());
    assert_eq!(injected.stripped_option_ids, vec!["effort"]);

    // Legacy reasoningEffort=persistent -> persistenceMode=true
    let persistent = model_switch_plan(
        "gpt-6.1-sol",
        Some("codex"),
        Some("codex"),
        Some(r#"[{"id":"reasoningEffort","value":"persistent"}]"#),
        Some(codex_descriptors_json()),
    )
    .expect("legacy persistent");
    assert_eq!(persistent.sanitized_options.len(), 1);
    assert_eq!(persistent.sanitized_options[0].id, "persistenceMode");
    assert_eq!(persistent.sanitized_options[0].value_bool, Some(true));
}

#[test]
fn model_switch_empty_descriptors_strips_all_and_omitted_cross_provider_strips_all() {
    let empty_desc = model_switch_plan(
        "claude-haiku-4-5",
        Some("claudeAgent"),
        Some("claudeAgent"),
        Some(r#"[{"id":"effort","value":"high"}]"#),
        Some("[]"),
    )
    .expect("empty descriptors");
    assert!(empty_desc.sanitized_options.is_empty());
    assert_eq!(empty_desc.stripped_option_ids, vec!["effort"]);

    let cross_omitted = model_switch_plan(
        "claude-opus-4-6",
        Some("claudeAgent"),
        Some("codex"),
        Some(r#"[{"id":"reasoningEffort","value":"high"}]"#),
        None,
    )
    .expect("cross omitted");
    assert!(cross_omitted.sanitized_options.is_empty());
    assert_eq!(cross_omitted.stripped_option_ids, vec!["reasoningEffort"]);

    let same_omitted = model_switch_plan(
        "gpt-6.1-sol",
        Some("codex"),
        Some("codex"),
        Some(r#"[{"id":"reasoningEffort","value":"high"}]"#),
        None,
    )
    .expect("same omitted");
    assert_eq!(same_omitted.sanitized_options.len(), 1);
    assert_eq!(same_omitted.sanitized_options[0].id, "reasoningEffort");
}

#[test]
fn model_switch_guard_prevents_snap_back_and_handles_confirm_echo_and_rapid_switches() {
    let mut guard = ModelSwitchGuard::default();
    let sel_a = r#"{"instanceId":"codex","model":"gpt-6.1-sol","options":[{"id":"reasoningEffort","value":"high"}]}"#;
    let sel_b = r#"{"instanceId":"claudeAgent","model":"claude-opus-4-6","options":[{"id":"effort","value":"max"}]}"#;
    let sel_b_with_fast_off = r#"{"instanceId":"claudeAgent","model":"claude-opus-4-6","options":[{"id":"effort","value":"max"},{"id":"fastMode","value":false}]}"#;
    let sel_c = r#"{"instanceId":"antigravity","model":"gemini-2.5-pro"}"#;

    // Seed initial host snapshot A at seq 10
    let init = guard
        .reconcile_snapshot("env1:t1", sel_a, Some(10), 1_000)
        .expect("init reconcile");
    assert_eq!(init.action, ModelSwitchReconcileAction::AdoptSnapshot);

    // Begin switch A -> B
    let pending = guard
        .begin_switch("env1:t1", "req-1", sel_b, None, Some(10), 2_000)
        .expect("begin switch");
    assert_eq!(pending.phase, PendingSwitchPhase::InFlight);
    assert_eq!(pending.switch_kind, ModelSwitchKind::CrossProvider);

    // Stale card_updated with A arrives while RPC is in flight -> snap-back prevented!
    let stale1 = guard
        .reconcile_snapshot("env1:t1", sel_a, Some(10), 2_500)
        .expect("stale in-flight");
    assert_eq!(
        stale1.action,
        ModelSwitchReconcileAction::HoldPendingStaleBaseline
    );
    assert!(stale1.snapped_back_prevented);
    assert!(stale1.effective_selection_json.contains("claude-opus-4-6"));

    // RPC confirms at seq 11 -> transitions to AwaitingEcho
    let confirmed = guard
        .confirm_switch("env1:t1", "req-1", Some(11), 3_000)
        .expect("confirm");
    assert_eq!(confirmed.outcome, SwitchConfirmOutcome::AwaitingHostEcho);

    // Stale checkpoint with older seq 9 carrying another model -> HoldPendingStaleSeq
    let stale_seq = guard
        .reconcile_snapshot("env1:t1", sel_c, Some(9), 3_200)
        .expect("stale seq");
    assert_eq!(
        stale_seq.action,
        ModelSwitchReconcileAction::HoldPendingStaleSeq
    );
    assert!(stale_seq.snapped_back_prevented);

    // Host echoes B (with fastMode: false equivalent to omitted fastMode) -> ConfirmedBySnapshot!
    let echoed = guard
        .reconcile_snapshot("env1:t1", sel_b_with_fast_off, Some(12), 3_500)
        .expect("echo");
    assert_eq!(
        echoed.action,
        ModelSwitchReconcileAction::ConfirmedBySnapshot
    );
    assert!(!echoed.snapped_back_prevented);
    assert!(echoed.pending.is_none());

    // Rapid switches: B -> C (req-2), then immediately C -> A (req-3)
    guard
        .begin_switch("env1:t1", "req-2", sel_c, None, Some(12), 4_000)
        .expect("begin B->C");
    let p3 = guard
        .begin_switch("env1:t1", "req-3", sel_a, None, Some(12), 4_100)
        .expect("begin C->A");
    assert_eq!(p3.generation, 3);
    // Original host baseline stays B (not unconfirmed C)
    assert!(
        p3.baseline_selection_json
            .as_deref()
            .is_some_and(|s| s.contains("claude-opus-4-6"))
    );

    // Late failure of req-2 is ignored as stale
    let stale_fail = guard
        .fail_switch("env1:t1", "req-2", Some("timeout"))
        .expect("stale fail");
    assert_eq!(stale_fail.outcome, SwitchFailOutcome::StaleRequestIgnored);
    assert!(stale_fail.pending.is_some());

    // Failure of req-3 rolls back to real host baseline B
    let real_fail = guard
        .fail_switch("env1:t1", "req-3", Some("host refused"))
        .expect("real fail");
    assert_eq!(real_fail.outcome, SwitchFailOutcome::RolledBack);
    assert!(real_fail.pending.is_none());
    assert!(
        real_fail
            .effective_selection_json
            .as_deref()
            .is_some_and(|s| s.contains("claude-opus-4-6"))
    );
}

#[test]
fn model_switch_guard_expires_after_timeout_and_allows_external_supersede() {
    let mut guard = ModelSwitchGuard::new(ModelSwitchGuardConfig {
        in_flight_timeout_ms: 5_000,
        echo_timeout_ms: 2_000,
    });
    let sel_a = r#"{"instanceId":"codex","model":"gpt-6.1-sol"}"#;
    let sel_b = r#"{"instanceId":"claudeAgent","model":"claude-opus-4-6"}"#;
    let sel_c = r#"{"instanceId":"antigravity","model":"gemini-2.5-pro"}"#;

    guard
        .reconcile_snapshot("t1", sel_a, Some(1), 1_000)
        .unwrap();
    guard
        .begin_switch("t1", "req-1", sel_b, None, Some(1), 2_000)
        .unwrap();
    guard.confirm_switch("t1", "req-1", Some(2), 2_500).unwrap();

    // External switch to C arrives at seq 3 while AwaitingEcho -> supersedes!
    let superseded = guard
        .reconcile_snapshot("t1", sel_c, Some(3), 3_000)
        .unwrap();
    assert_eq!(
        superseded.action,
        ModelSwitchReconcileAction::SupersededByExternalSnapshot
    );
    assert!(
        superseded
            .effective_selection_json
            .contains("gemini-2.5-pro")
    );

    // Timeout case
    guard
        .begin_switch("t1", "req-2", sel_b, None, Some(3), 4_000)
        .unwrap();
    let expired = guard
        .reconcile_snapshot("t1", sel_c, Some(4), 10_000)
        .unwrap();
    assert_eq!(
        expired.action,
        ModelSwitchReconcileAction::ExpiredAdoptSnapshot
    );
    assert!(expired.pending.is_none());
}

#[test]
fn resend_fold_projects_checkpoint_and_live_queue_steer_resend_lifecycle() {
    let fold_json = r#"{
        "activeRunId": "run-1",
        "activeRunStartedAt": "2026-12-21T10:00:00Z",
        "activeRunInputIds": ["in-run"],
        "activeRunReachedEngine": false,
        "queuedInputs": [
            {"inputId": "in-run", "text": "running prompt", "mode": "followup", "source": {"kind": "user"}},
            {"inputId": "in-start", "text": "starting next", "mode": "followup", "source": {"kind": "user"}},
            {"inputId": "in-q1", "text": "queued follow-up", "mode": "followup", "source": {"kind": "user"}},
            {"inputId": "in-steer", "text": "steer me", "mode": "steer", "source": {"kind": "user"}}
        ],
        "startingInputIds": ["in-start"],
        "steeredInputs": [],
        "pendingSteers": [],
        "heldInputs": [],
        "openRequests": []
    }"#;
    let card_json = r#"{
        "queueRevision": 7,
        "startHold": {
            "runId": "run-1",
            "reason": "unowned_turn",
            "nativeTurnId": "turn-42"
        }
    }"#;

    let mut projector = ThreadControlFoldProjector::new();
    projector
        .apply_checkpoint_fold_json(fold_json, Some(card_json))
        .expect("checkpoint fold");

    let snap0 = projector.snapshot();
    assert_eq!(snap0.queue_revision, Some(7));
    assert_eq!(snap0.visible_queued_inputs.len(), 2);
    assert_eq!(snap0.visible_queued_inputs[0].input_id, "in-q1");
    assert_eq!(snap0.visible_queued_inputs[1].input_id, "in-steer");
    assert_eq!(snap0.starting_inputs.len(), 1);
    assert_eq!(snap0.starting_inputs[0].input_id, "in-start");
    let hold = snap0.start_hold.as_ref().expect("active startHold");
    assert!(hold.is_active);
    assert_eq!(hold.stoppable_native_turn_id.as_deref(), Some("turn-42"));
    assert_eq!(
        snap0.switch_blocker.primary_kind,
        SwitchBlockerKind::StartHold
    );
    assert!(snap0.switch_blocker.blocked_by_active_run);
    assert!(snap0.switch_blocker.blocked_by_start_hold);
    assert!(!snap0.switch_blocker.can_switch_cross_provider);

    // Live events: steer enters send window, then run finishes with unknown outcome -> holds both
    // the unconfirmed run input and the pending steer behind resend:run-1!
    let events = r#"[
        {"type": "input.steering", "inputId": "in-steer", "runId": "run-1", "at": "2026-12-21T10:00:05Z"},
        {"type": "input.changed", "inputId": "in-start", "startsRun": false, "at": "2026-12-21T10:00:06Z"},
        {"type": "run.finished", "runId": "run-1", "outcome": "unknown", "at": "2026-12-21T10:00:10Z"}
    ]"#;
    let applied = projector.apply_events_json(events).expect("apply events");
    assert_eq!(applied, 3);

    let snap1 = projector.snapshot();
    assert!(snap1.active_run_id.is_none());
    assert!(
        snap1.start_hold.is_none(),
        "startHold cleared on run.finished"
    );
    assert!(snap1.starting_inputs.is_empty());
    assert_eq!(snap1.visible_queued_inputs.len(), 2);
    assert_eq!(snap1.visible_queued_inputs[0].input_id, "in-start");
    assert_eq!(snap1.visible_queued_inputs[1].input_id, "in-q1");
    assert_eq!(snap1.open_resend_items.len(), 1);
    let resend = &snap1.open_resend_items[0];
    assert_eq!(resend.request_id, "resend:run-1");
    assert_eq!(resend.run_id.as_deref(), Some("run-1"));
    assert_eq!(resend.held_input_texts, vec!["running prompt", "steer me"]);
    assert_eq!(
        snap1.switch_blocker.primary_kind,
        SwitchBlockerKind::UnconfirmedResend
    );
    assert!(snap1.switch_blocker.blocked_by_resend);

    // Resolving with outcome "resend" returns held inputs to the FRONT of queuedInputs!
    projector
        .apply_event_json(
            r#"{"type":"request.resolved","requestId":"resend:run-1","outcome":"resend","at":"2026-12-21T10:00:20Z"}"#,
        )
        .expect("resolve resend");
    let snap2 = projector.snapshot();
    assert!(snap2.open_resend_items.is_empty());
    let queued_ids: Vec<&str> = snap2
        .visible_queued_inputs
        .iter()
        .map(|q| q.input_id.as_str())
        .collect();
    assert_eq!(queued_ids, vec!["in-run", "in-steer", "in-start", "in-q1"]);
    assert!(snap2.switch_blocker.can_switch_cross_provider);
    assert_eq!(snap2.switch_blocker.primary_kind, SwitchBlockerKind::None);
}

#[test]
fn resend_fold_handles_steer_declines_steer_read_and_input_edits() {
    let events = r#"[
        {"type":"input.accepted","inputId":"i1","text":"first","mode":"followup","from":{"kind":"user"},"contextRecords":[{"kind":"file"}]},
        {"type":"input.accepted","inputId":"i2","text":"second","mode":"steer","from":{"kind":"user"}},
        {"type":"run.started","runId":"r1","inputIds":[],"at":"2026-12-21T11:00:00Z"},
        {"type":"input.steering","inputId":"i2","runId":"r1"},
        {"type":"input.delivered","inputId":"i2","runId":"r1","as":"steer","outcome":"declined"},
        {"type":"input.changed","inputId":"i1","text":"edited first","position":0}
    ]"#;
    let snap = project_thread_control_fold(None, None, Some(events)).expect("project");
    // Declined pending steer went to FRONT ([i2, i1]), then i1 moved to position 0 -> [i1, i2]
    assert_eq!(snap.visible_queued_inputs.len(), 2);
    assert_eq!(snap.visible_queued_inputs[0].input_id, "i1");
    assert_eq!(snap.visible_queued_inputs[0].text, "edited first");
    assert_eq!(snap.visible_queued_inputs[0].context_records_count, 0);
    assert_eq!(snap.visible_queued_inputs[1].input_id, "i2");

    // Accepted steer then cancelled (declined) -> goes to END as followup; steer_read clears steered
    let steer_cancel = r#"[
        {"type":"input.accepted","inputId":"s1","text":"steer 1","mode":"steer","from":{"kind":"user"}},
        {"type":"input.accepted","inputId":"s2","text":"steer 2","mode":"steer","from":{"kind":"user"}},
        {"type":"input.accepted","inputId":"q1","text":"queued","mode":"followup","from":{"kind":"user"}},
        {"type":"run.started","runId":"r1","inputIds":[],"at":"2026-12-21T11:00:00Z"},
        {"type":"input.steering","inputId":"s1","runId":"r1"},
        {"type":"input.delivered","inputId":"s1","runId":"r1","as":"steer","outcome":"accepted"},
        {"type":"input.steer_read","inputId":"s1","runId":"r1"},
        {"type":"input.steering","inputId":"s2","runId":"r1"},
        {"type":"input.delivered","inputId":"s2","runId":"r1","as":"steer","outcome":"accepted"},
        {"type":"input.delivered","inputId":"s2","runId":"r1","as":"steer","outcome":"declined"}
    ]"#;
    let snap2 = project_thread_control_fold(None, None, Some(steer_cancel)).expect("steer cancel");
    assert!(snap2.steered_inputs.is_empty());
    let ids: Vec<(&str, &str)> = snap2
        .visible_queued_inputs
        .iter()
        .map(|q| (q.input_id.as_str(), q.mode.as_str()))
        .collect();
    assert_eq!(ids, vec![("q1", "followup"), ("s2", "followup")]);
}

#[test]
fn resend_fold_classifies_open_runless_requests_and_switch_blockers_with_host_parity() {
    let events = r#"[
        {
            "type": "request.opened",
            "requestId": "req-engine-session",
            "runId": null,
            "itemId": "engine-session:auth-1",
            "kind": "approval",
            "summary": "Sign in to engine",
            "at": "2026-12-21T12:00:00Z"
        },
        {
            "type": "request.opened",
            "requestId": "req-agent",
            "runId": null,
            "kind": "decision",
            "origin": "agent",
            "summary": "Agent decision",
            "at": "2026-12-21T12:00:01Z"
        },
        {
            "type": "request.opened",
            "requestId": "usage_limit:1:r0",
            "runId": null,
            "kind": "usage_limit",
            "summary": "Limit reached",
            "at": "2026-12-21T12:00:02Z"
        }
    ]"#;
    let snap = project_thread_control_fold(None, None, Some(events)).expect("runless");
    assert_eq!(snap.open_runless_requests.len(), 3);
    assert!(snap.open_runless_requests[0].is_engine_session_request);
    assert!(snap.open_runless_requests[0].blocks_provider_switch);
    assert!(!snap.open_runless_requests[1].blocks_provider_switch);
    assert!(!snap.open_runless_requests[2].blocks_provider_switch);
    assert!(!snap.open_runless_requests[2].blocks_composer_input);

    // Engine session runless request is NOT blocked before session stop, IS blocked after session stop
    assert!(!snap.switch_blocker.blocked_before_session_stop);
    assert!(snap.switch_blocker.blocked_after_session_stop);
    assert!(snap.switch_blocker.blocked_by_open_runless_request);
    assert!(!snap.switch_blocker.blocked_by_non_engine_runless_request);
    assert_eq!(
        snap.switch_blocker.primary_kind,
        SwitchBlockerKind::OpenRunlessRequest
    );

    // Add a non-engine runless question -> now blocked_before_session_stop is ALSO true!
    let mut proj = ThreadControlFoldProjector::new();
    proj.apply_events_json(events).unwrap();
    proj.apply_event_json(
        r#"{"type":"request.opened","requestId":"req-q","runId":null,"kind":"question","summary":"Need path","at":"2026-12-21T12:00:03Z"}"#,
    )
    .unwrap();
    let snap2 = proj.snapshot();
    assert!(snap2.switch_blocker.blocked_before_session_stop);
    assert!(snap2.switch_blocker.blocked_by_non_engine_runless_request);

    // Resolving both blocking runless requests clears the switch blocker
    proj.apply_event_json(
        r#"{"type":"request.resolved","requestId":"req-engine-session","outcome":"accept"}"#,
    )
    .unwrap();
    proj.apply_event_json(
        r#"{"type":"request.resolved","requestId":"req-q","outcome":"answered"}"#,
    )
    .unwrap();
    let snap3 = proj.snapshot();
    assert!(snap3.switch_blocker.can_switch_cross_provider);
    assert_eq!(snap3.switch_blocker.primary_kind, SwitchBlockerKind::None);
}

#[test]
fn resend_fold_respects_fenced_and_restart_survivor_start_hold() {
    let card_unowned = r#"{
        "activeRunId": "run-9",
        "startHold": {"runId": "run-9", "reason": "restart_survivor", "nativeTurnId": "t-9"}
    }"#;
    let snap = project_thread_control_fold(None, Some(card_unowned), None).expect("start hold");
    let hold = snap.start_hold.as_ref().expect("start hold present");
    assert!(hold.is_active);
    assert_eq!(hold.reason, StartHoldReasonKind::RestartSurvivor);
    assert!(hold.stoppable_native_turn_id.is_none());
    assert!(hold.title.contains("earlier Codex turn"));

    let card_fenced = r#"{
        "activeRunId": "run-9",
        "fenced": {"reason": "corrupt"},
        "startHold": {"runId": "run-9", "reason": "unowned_turn", "nativeTurnId": "t-9"}
    }"#;
    let snap_fenced = project_thread_control_fold(None, Some(card_fenced), None).expect("fenced");
    assert!(snap_fenced.fenced);
    assert!(!snap_fenced.start_hold.as_ref().unwrap().is_active);
    assert!(
        snap_fenced
            .start_hold
            .as_ref()
            .unwrap()
            .stoppable_native_turn_id
            .is_none()
    );
    assert_eq!(
        snap_fenced.switch_blocker.primary_kind,
        SwitchBlockerKind::Fenced
    );
}

#[test]
fn cgate_regression_execution_fence_is_not_log_fence_and_checkpoint_preserves_live_card_state() {
    // P1-1: B-08 executionFence must NOT trigger log-failure fenced state
    let bot_card = r#"{
        "id": "t-bot",
        "status": "idle",
        "executionFence": "bot_api_confined"
    }"#;
    let snap = project_thread_control_fold(None, Some(bot_card), None).expect("bot card");
    assert!(!snap.fenced);
    assert!(snap.switch_blocker.can_switch_cross_provider);

    // P1-5: persisted checkpoint line omits wire-only fenced/startHold -> must NOT wipe live state
    let mut proj = ThreadControlFoldProjector::new();
    proj.apply_card_overlay_json(
        r#"{"id":"t1","status":"running","activeRunId":"r1","fenced":{"reason":"disk"},"startHold":{"runId":"r1","reason":"unowned_turn","nativeTurnId":"nt-1"}}"#,
    )
    .unwrap();
    proj.apply_event_json(
        r#"{"type":"checkpoint","fold":{"activeRunId":"r1","activeRunInputIds":[],"activeRunReachedEngine":false,"queuedInputs":[],"heldInputs":[],"openRequests":[]},"card":{"id":"t1","status":"running","queueRevision":9}}"#,
    )
    .unwrap();
    let after_cp = proj.snapshot();
    assert!(
        after_cp.fenced,
        "persisted checkpoint must not wipe live fenced"
    );
    assert!(
        after_cp.start_hold.is_some(),
        "persisted checkpoint must not wipe live startHold"
    );
    assert_eq!(after_cp.queue_revision, Some(9));

    // Partial card overlay with only queueRevision must not wipe fenced/startHold
    proj.apply_card_overlay_json(r#"{"queueRevision":10}"#)
        .unwrap();
    let after_partial = proj.snapshot();
    assert!(after_partial.fenced);
    assert!(after_partial.start_hold.is_some());
    assert_eq!(after_partial.queue_revision, Some(10));

    // Full served card (card_changed) omitting fenced/startHold clears them
    proj.apply_event_json(r#"{"type":"card_changed","card":{"id":"t1","status":"idle"}}"#)
        .unwrap();
    let after_live = proj.snapshot();
    assert!(!after_live.fenced);
    assert!(after_live.start_hold.is_none());
}

#[test]
fn cgate_regression_guard_stale_seq_aba_race_fail_rollback_and_unsequenced_clobber() {
    let mut guard = ModelSwitchGuard::default();
    let sel_a = r#"{"instanceId":"codex","model":"gpt-6.1-sol"}"#;
    let sel_b = r#"{"instanceId":"claudeAgent","model":"claude-opus-4-6"}"#;
    let sel_c = r#"{"instanceId":"antigravity","model":"gemini-2.5-pro"}"#;

    // P1-2: A -> B confirmed at seq 11, then begin B -> A; stale snapshot A at seq 10 must NOT confirm!
    guard
        .reconcile_snapshot("t1", sel_b, Some(11), 1_000)
        .unwrap();
    guard
        .begin_switch("t1", "req-ba", sel_a, None, Some(11), 2_000)
        .unwrap();
    let stale_a = guard
        .reconcile_snapshot("t1", sel_a, Some(10), 2_500)
        .unwrap();
    assert_eq!(
        stale_a.action,
        ModelSwitchReconcileAction::HoldPendingStaleSeq
    );
    assert!(stale_a.snapped_back_prevented);
    assert!(
        stale_a.pending.is_some(),
        "pending switch must remain active"
    );

    // P1-4: unsequenced snapshot during pending switch must NOT overwrite sequenced latest_host_snapshot
    let _ = guard.reconcile_snapshot("t1", sel_b, None, 2_600).unwrap();
    // P1-3: external snapshot C at seq 12 arrives while InFlight, then fail_switch rolls back to C (not stale B)!
    guard
        .begin_switch("t1", "req-bc", sel_a, None, Some(11), 3_000)
        .unwrap();
    let held_c = guard
        .reconcile_snapshot("t1", sel_c, Some(12), 3_200)
        .unwrap();
    assert_eq!(
        held_c.action,
        ModelSwitchReconcileAction::HoldPendingInFlight
    );
    let rolled = guard.fail_switch("t1", "req-bc", Some("refused")).unwrap();
    assert_eq!(rolled.outcome, SwitchFailOutcome::RolledBack);
    assert!(
        rolled
            .effective_selection_json
            .as_deref()
            .is_some_and(|s| s.contains("gemini-2.5-pro")),
        "must roll back to freshest host snapshot C at seq 12"
    );
}

#[test]
fn cgate_regression_resend_summary_upgrade_inactive_hold_handoff_id_and_ultracode_mapping() {
    // P2-1: real request.opened after ensure_resend updates summary while keeping original openedAt
    let mut proj = ThreadControlFoldProjector::new();
    proj.apply_events_json(
        r#"[
            {"type":"input.accepted","inputId":"i1","text":"hi","mode":"followup","from":{"kind":"user"}},
            {"type":"run.started","runId":"r1","inputIds":["i1"],"at":"2026-12-21T10:00:00Z"},
            {"type":"run.finished","runId":"r1","outcome":"unknown","at":"2026-12-21T10:00:05Z"},
            {"type":"request.opened","requestId":"resend:r1","runId":"r1","kind":"resend","summary":"Engine crashed before start. Retry?","at":"2026-12-21T10:00:06Z"}
        ]"#,
    )
    .unwrap();
    let s1 = proj.snapshot();
    assert_eq!(
        s1.open_resend_items[0].summary,
        "Engine crashed before start. Retry?"
    );
    assert_eq!(
        s1.open_resend_items[0].opened_at.as_deref(),
        Some("2026-12-21T10:00:05Z")
    );

    // P2-2: inactive startHold (activeRunId != hold.runId) must NOT expose stoppable_native_turn_id
    let inactive_hold = project_thread_control_fold(
        Some(r#"{"activeRunId":null,"activeRunInputIds":[],"activeRunReachedEngine":false,"queuedInputs":[],"heldInputs":[],"openRequests":[]}"#),
        Some(r#"{"startHold":{"runId":"r-old","reason":"unowned_turn","nativeTurnId":"nt-9"}}"#),
        None,
    )
    .unwrap();
    let h = inactive_hold.start_hold.as_ref().expect("hold present");
    assert!(!h.is_active);
    assert!(h.stoppable_native_turn_id.is_none());

    // P2-3: superseded handoff completion does not clear newer handoff; branch.switched clears handoff
    let mut hp = ThreadControlFoldProjector::new();
    hp.apply_events_json(
        r#"[
            {"type":"provider.switched","contextHandoffId":"h-2"},
            {"type":"item.completed","runId":"r1","item":{"type":"handoff","contextHandoffId":"h-1","handoffStatus":"ready"}}
        ]"#,
    )
    .unwrap();
    assert!(
        hp.snapshot().has_pending_handoff,
        "older h-1 must not clear h-2"
    );
    hp.apply_event_json(r#"{"type":"branch.switched"}"#)
        .unwrap();
    assert!(
        !hp.snapshot().has_pending_handoff,
        "branch.switched clears handoff"
    );

    // P2-5 + P3-1 + P3-2: effort=ultracode on low/medium/high/max emits ONE accurate mapping,
    // "extra high" alias works, and duplicate ID followed by null strips cleanly without dual membership.
    let ultra = model_switch_plan(
        "claude-opus-4-6",
        Some("claudeAgent"),
        Some("claudeAgent"),
        Some(r#"[{"id":"effort","value":"ultracode"}]"#),
        Some(claude_descriptors_json()),
    )
    .unwrap();
    assert_eq!(ultra.stripped_option_ids, Vec::<String>::new());
    assert_eq!(ultra.mapped_options.len(), 2);
    assert_eq!(ultra.mapped_options[0].to_value_json, "\"max\"");
    assert_eq!(ultra.mapped_options[1].to_id, "ultracode");

    let dup_null = model_switch_plan(
        "claude-opus-4-6",
        Some("claudeAgent"),
        Some("claudeAgent"),
        Some(r#"[{"id":"effort","value":"high"},{"id":"effort","value":null}]"#),
        Some(claude_descriptors_json()),
    )
    .unwrap();
    assert!(dup_null.sanitized_options.is_empty());
    assert_eq!(dup_null.stripped_option_ids, vec!["effort"]);

    let space_extra = model_switch_plan(
        "claude-opus-4-6",
        Some("claudeAgent"),
        Some("codex"),
        Some(r#"[{"id":"reasoningEffort","value":"extra high"}]"#),
        Some(claude_descriptors_json()),
    )
    .unwrap();
    assert_eq!(
        space_extra.sanitized_options[0].value_string.as_deref(),
        Some("max")
    );
}
