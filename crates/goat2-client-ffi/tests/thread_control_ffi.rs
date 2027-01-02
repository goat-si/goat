//! Integration tests for Wave 20-R (R-20A + R-20B) UniFFI exports in `thread_control_ffi`:
//! - `model_switch_plan` / `sanitize_model_options`
//! - `ModelSwitchGuardHandle` snap-back state machine
//! - `project_thread_control_fold` / `ThreadControlFoldProjectorHandle`
//! - Input validation, size caps, and Swift/Kotlin UniFFI binding presence for new exports.

use camino::{Utf8Path, Utf8PathBuf};
use goat2_client_core::thread_control::{
    MAX_MODEL_SWITCH_JSON_BYTES, MAX_THREAD_CONTROL_FOLD_JSON_BYTES,
};
use goat2_client_ffi::thread_control_ffi::{
    FfiModelSwitchKind, FfiModelSwitchReconcileAction, FfiPendingSwitchPhase,
    FfiStartHoldReasonKind, FfiSwitchBlockerKind, FfiSwitchConfirmOutcome, FfiSwitchFailOutcome,
    FfiThreadControlError, ModelSwitchGuardHandle, ThreadControlFoldProjectorHandle,
    model_switch_plan, project_thread_control_fold, sanitize_model_options,
};
use uniffi::{GenerateOptions, TargetLanguage};

#[test]
fn ffi_model_switch_plan_and_sanitize_preserve_provider_and_map_options() {
    let claude_descriptors = r#"[
        {
            "type": "select",
            "id": "effort",
            "label": "Reasoning",
            "role": "reasoning",
            "options": [
                {"id": "low", "label": "Low"},
                {"id": "medium", "label": "Medium", "isDefault": true},
                {"id": "high", "label": "High"},
                {"id": "max", "label": "Max"}
            ]
        },
        {"type": "boolean", "id": "fastMode", "label": "Fast", "currentValue": false}
    ]"#;

    let plan = model_switch_plan(
        "claude-opus-4-6".into(),
        Some("claudeAgent:pro".into()),
        Some("codex:work".into()),
        Some(
            r#"[
                {"id": "reasoningEffort", "value": "xhigh"},
                {"id": "serviceTier", "value": "fast"},
                {"id": "unknownOption", "value": "x"}
            ]"#
            .into(),
        ),
        Some(claude_descriptors.into()),
    )
    .expect("plan succeeds");

    assert_eq!(plan.target_model_id, "claude-opus-4-6");
    assert_eq!(plan.resolved_provider_instance_id, "claudeAgent:pro");
    assert_eq!(
        plan.prior_provider_instance_id.as_deref(),
        Some("codex:work")
    );
    assert!(!plan.preserved_prior_provider_instance_id);
    assert_eq!(plan.switch_kind, FfiModelSwitchKind::CrossProvider);
    assert_eq!(plan.command_type, "provider.switch");
    assert!(plan.requires_handoff);
    assert_eq!(plan.stripped_option_ids, vec!["unknownOption"]);
    assert_eq!(plan.mapped_options.len(), 2);

    let sanitized_json = sanitize_model_options(
        "claude-opus-4-6".into(),
        Some("default".into()),
        Some("claudeAgent:pro".into()),
        Some(r#"[{"id": "thought_level", "value": "high"}]"#.into()),
        Some(claude_descriptors.into()),
    )
    .expect("sanitized json preserves real prior providerInstanceId");
    let parsed: serde_json::Value = serde_json::from_str(&sanitized_json).expect("valid json");
    assert_eq!(parsed["instanceId"], "claudeAgent:pro");
    assert_eq!(parsed["model"], "claude-opus-4-6");
    assert_eq!(
        parsed["options"],
        serde_json::json!([{"id": "effort", "value": "high"}])
    );

    let missing_err = model_switch_plan(
        "claude-opus-4-6".into(),
        Some("default".into()),
        None,
        None,
        None,
    )
    .expect_err("must refuse downgrading to default");
    assert_eq!(
        missing_err,
        FfiThreadControlError::MissingProviderInstanceId
    );
}

#[test]
fn ffi_model_switch_guard_handle_end_to_end_lifecycle() {
    let guard = ModelSwitchGuardHandle::with_timeouts(10_000, 5_000);
    let sel_a = r#"{"instanceId":"codex","model":"gpt-6.1-sol"}"#;
    let sel_b = r#"{"instanceId":"claudeAgent","model":"claude-opus-4-6","options":[{"id":"effort","value":"high"}]}"#;

    let init = guard
        .reconcile_snapshot("env:t1".into(), sel_a.into(), Some(5), 1_000)
        .expect("init");
    assert_eq!(init.action, FfiModelSwitchReconcileAction::AdoptSnapshot);

    let pending = guard
        .begin_switch(
            "env:t1".into(),
            "req-1".into(),
            sel_b.into(),
            None,
            Some(5),
            2_000,
        )
        .expect("begin");
    assert_eq!(pending.phase, FfiPendingSwitchPhase::InFlight);
    assert_eq!(pending.switch_kind, FfiModelSwitchKind::CrossProvider);

    // Stale snapshot of A does not snap back UI
    let held = guard
        .reconcile_snapshot("env:t1".into(), sel_a.into(), Some(5), 2_500)
        .expect("held");
    assert_eq!(
        held.action,
        FfiModelSwitchReconcileAction::HoldPendingStaleBaseline
    );
    assert!(held.snapped_back_prevented);
    assert!(held.effective_selection_json.contains("claude-opus-4-6"));

    // Confirm RPC -> AwaitingHostEcho
    let conf = guard
        .confirm_switch("env:t1".into(), "req-1".into(), Some(6), 3_000)
        .expect("confirm");
    assert_eq!(conf.outcome, FfiSwitchConfirmOutcome::AwaitingHostEcho);

    // Host echoes B at seq 6 -> ConfirmedBySnapshot
    let echoed = guard
        .reconcile_snapshot("env:t1".into(), sel_b.into(), Some(6), 3_500)
        .expect("echo");
    assert_eq!(
        echoed.action,
        FfiModelSwitchReconcileAction::ConfirmedBySnapshot
    );
    assert!(echoed.pending.is_none());

    // Begin switch back to A, then fail -> rolls back to B
    guard
        .begin_switch(
            "env:t1".into(),
            "req-2".into(),
            sel_a.into(),
            None,
            Some(6),
            4_000,
        )
        .expect("begin req-2");
    let failed = guard
        .fail_switch("env:t1".into(), "req-2".into(), Some("open request".into()))
        .expect("fail");
    assert_eq!(failed.outcome, FfiSwitchFailOutcome::RolledBack);
    assert!(
        failed
            .effective_selection_json
            .as_deref()
            .is_some_and(|s| s.contains("claude-opus-4-6"))
    );
    assert_eq!(failed.error_message.as_deref(), Some("open request"));

    assert!(guard.clear_thread("env:t1".into()).expect("clear_thread"));
    assert!(
        guard
            .pending_switch("env:t1".into())
            .expect("pending after clear")
            .is_none()
    );
}

#[test]
fn ffi_thread_control_fold_projector_and_one_shot_helper() {
    let projector = ThreadControlFoldProjectorHandle::new();
    let fold_json = r#"{
        "activeRunId": "run-1",
        "activeRunInputIds": ["i-run"],
        "activeRunReachedEngine": false,
        "queuedInputs": [
            {"inputId": "i-run", "text": "ship build", "mode": "followup", "source": {"kind": "user"}},
            {"inputId": "i-q1", "text": "follow up", "mode": "followup", "source": {"kind": "user"}}
        ],
        "heldInputs": [],
        "openRequests": []
    }"#;
    let card_json = r#"{
        "queueRevision": 4,
        "startHold": {"runId": "run-1", "reason": "unowned_turn", "nativeTurnId": "nt-7"}
    }"#;

    projector
        .apply_checkpoint_fold_json(fold_json.into(), Some(card_json.into()))
        .expect("apply checkpoint");

    let snap0 = projector.snapshot().expect("snap0");
    assert_eq!(snap0.queue_revision, Some(4));
    assert_eq!(snap0.visible_queued_inputs.len(), 1);
    assert_eq!(snap0.visible_queued_inputs[0].input_id, "i-q1");
    let hold = snap0.start_hold.expect("startHold");
    assert!(hold.is_active);
    assert_eq!(hold.reason, FfiStartHoldReasonKind::UnownedTurn);
    assert_eq!(hold.stoppable_native_turn_id.as_deref(), Some("nt-7"));
    assert_eq!(
        snap0.switch_blocker.primary_kind,
        FfiSwitchBlockerKind::StartHold
    );
    assert!(snap0.switch_blocker.blocked_by_active_run);

    let events = r#"[
        {"type": "run.finished", "runId": "run-1", "outcome": "unknown", "at": "2026-12-21T15:00:00Z"},
        {"type": "request.opened", "requestId": "req-q1", "runId": null, "kind": "question", "summary": "Which branch?", "at": "2026-12-21T15:00:05Z"}
    ]"#;
    let count = projector
        .apply_events_json(events.into())
        .expect("apply events");
    assert_eq!(count, 2);

    let snap1 = projector.snapshot().expect("snap1");
    assert_eq!(snap1.open_resend_items.len(), 1);
    assert_eq!(snap1.open_resend_items[0].request_id, "resend:run-1");
    assert_eq!(
        snap1.open_resend_items[0].held_input_texts,
        vec!["ship build"]
    );
    assert_eq!(snap1.open_runless_requests.len(), 1);
    assert_eq!(snap1.open_runless_requests[0].request_id, "req-q1");
    assert!(snap1.open_runless_requests[0].blocks_provider_switch);
    assert_eq!(
        snap1.switch_blocker.primary_kind,
        FfiSwitchBlockerKind::UnconfirmedResend
    );

    // One-shot helper matches incremental projector snapshot identically
    let one_shot = project_thread_control_fold(
        Some(fold_json.into()),
        Some(card_json.into()),
        Some(events.into()),
    )
    .expect("one shot");
    assert_eq!(one_shot, snap1);

    projector.reset().expect("reset");
    let empty = projector.snapshot().expect("empty");
    assert!(empty.open_resend_items.is_empty());
    assert!(empty.switch_blocker.can_switch_cross_provider);
}

#[test]
fn ffi_thread_control_enforces_payload_caps_and_rejects_bad_json() {
    let oversized_opts = " ".repeat(MAX_MODEL_SWITCH_JSON_BYTES + 1);
    let err_ws = model_switch_plan(
        "gpt-6.1-sol".into(),
        Some("codex".into()),
        None,
        Some(oversized_opts),
        None,
    )
    .expect_err("oversized whitespace-only string must fail size check before trim");
    assert!(matches!(
        err_ws,
        FfiThreadControlError::PayloadTooLarge { .. }
    ));

    let oversized_real = format!("[{}]", "\"a\",".repeat(MAX_MODEL_SWITCH_JSON_BYTES / 3));
    let err_large = model_switch_plan(
        "gpt-6.1-sol".into(),
        Some("codex".into()),
        None,
        Some(oversized_real),
        None,
    )
    .expect_err("oversized requested_options_json must fail");
    assert!(matches!(
        err_large,
        FfiThreadControlError::PayloadTooLarge { .. }
    ));

    let oversized_fold = format!(
        "{{\"x\":\"{}\"}}",
        "a".repeat(MAX_THREAD_CONTROL_FOLD_JSON_BYTES)
    );
    let err_fold = project_thread_control_fold(Some(oversized_fold), None, None)
        .expect_err("oversized fold must fail");
    assert!(matches!(
        err_fold,
        FfiThreadControlError::PayloadTooLarge { .. }
    ));

    let bad_json = project_thread_control_fold(Some("{not valid".into()), None, None)
        .expect_err("bad json must fail");
    assert!(matches!(
        bad_json,
        FfiThreadControlError::InvalidJson { .. }
    ));
}

#[test]
fn ffi_thread_control_exports_present_in_swift_and_kotlin_bindings() {
    let exe = std::env::current_exe().expect("test executable path");
    let deps = exe.parent().expect("deps folder");
    let lib_name = if cfg!(target_os = "macos") {
        "libgoat2_client_ffi.dylib"
    } else if cfg!(windows) {
        "goat2_client_ffi.dll"
    } else {
        "libgoat2_client_ffi.so"
    };
    let cdylib = Utf8PathBuf::from_path_buf(deps.join(lib_name)).expect("UTF-8 cdylib path");
    assert!(cdylib.is_file(), "expected built cdylib at {cdylib}");

    let dir = tempfile::tempdir().expect("tempdir");
    let out_dir = Utf8PathBuf::from_path_buf(dir.path().to_owned()).expect("UTF-8 tempdir");
    uniffi::generate(GenerateOptions {
        languages: vec![TargetLanguage::Swift, TargetLanguage::Kotlin],
        source: cdylib,
        out_dir: out_dir.clone(),
        format: false,
        crate_filter: Some("goat2_client_ffi".to_owned()),
        metadata_no_deps: true,
        features: Vec::new(),
        all_features: false,
        no_default_features: false,
        target: None,
        config_override: None,
    })
    .expect("generate UniFFI bindings");

    let swift_path = Utf8Path::new(&out_dir).join("GoatClientCore.swift");
    let swift = std::fs::read_to_string(&swift_path).expect("read Swift bindings");
    for sym in [
        "public func modelSwitchPlan(",
        "public func sanitizeModelOptions(",
        "public func summarizeModelCapabilities(",
        "public func formatContextWindowTokens(",
        "public func projectThreadControlFold(",
        "open class ModelSwitchGuardHandle: ModelSwitchGuardHandleProtocol, @unchecked Sendable",
        "open class ThreadControlFoldProjectorHandle: ThreadControlFoldProjectorHandleProtocol, @unchecked Sendable",
        "public struct FfiModelSwitchPlan",
        "public struct FfiModelCapabilitySummary",
        "public struct FfiModelEffortOption",
        "public struct FfiThreadControlFoldSnapshot",
        "public struct FfiProjectedResendItem",
        "public struct FfiSwitchBlockerState",
    ] {
        assert!(swift.contains(sym), "Swift bindings missing {sym:?}");
    }
    assert!(!swift.contains(" async "), "FFI must remain sync-only");

    let kotlin_path =
        Utf8Path::new(&out_dir).join("expo/modules/goatpenrs/core/goat_client_core.kt");
    let kotlin = std::fs::read_to_string(&kotlin_path).expect("read Kotlin bindings");
    for sym in [
        "fun `modelSwitchPlan`(",
        "fun `sanitizeModelOptions`(",
        "fun `summarizeModelCapabilities`(",
        "fun `formatContextWindowTokens`(",
        "fun `projectThreadControlFold`(",
        "open class ModelSwitchGuardHandle: Disposable, AutoCloseable, ModelSwitchGuardHandleInterface",
        "open class ThreadControlFoldProjectorHandle: Disposable, AutoCloseable, ThreadControlFoldProjectorHandleInterface",
        "data class FfiModelSwitchPlan",
        "data class FfiModelCapabilitySummary",
        "data class FfiModelEffortOption",
        "data class FfiThreadControlFoldSnapshot",
        "data class FfiProjectedResendItem",
        "data class FfiSwitchBlockerState",
    ] {
        assert!(kotlin.contains(sym), "Kotlin bindings missing {sym:?}");
    }
    assert!(!kotlin.contains("suspend fun"), "FFI must remain sync-only");
}
