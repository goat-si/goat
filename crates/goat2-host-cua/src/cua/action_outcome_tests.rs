//! Tests for action_outcome.rs (split out to keep that file under the line budget).

use super::*;
use serde_json::json;

fn input(effect: EffectKind, status: OutcomeStatus) -> ActionOutcomeInput {
    ActionOutcomeInput::new(effect, status)
}

// v1 packages/shared/src/actionOutcomeSafety.ts classifyActionOutcome, every branch.
#[test]
fn classifies_every_status_like_v1() {
    use EffectKind::*;
    use OutcomeStatus::*;
    let code = |i| classify_action_outcome(i).code;
    assert_eq!(code(input(Read, Completed)), "read_completed");
    assert_eq!(code(input(Read, Refused)), "read_failed_pre_dispatch");
    assert_eq!(
        classify_action_outcome(input(Read, Refused)).retry_class,
        RetryClass::FixInput
    );
    assert_eq!(
        classify_action_outcome(input(Read, Unapplied).category(RefusalCategory::Reobserve))
            .retry_class,
        RetryClass::NewKey
    );
    assert_eq!(code(input(Read, TimedOut)), "read_timed_out");
    assert_eq!(code(input(Read, Partial)), "read_indeterminate");
    assert_eq!(code(input(Write, Completed)), "write_committed");
    assert_eq!(code(input(Write, Unapplied)), "write_unapplied");
    assert_eq!(
        code(input(Write, Unapplied).dispatched(true)),
        "write_indeterminate"
    );
    assert_eq!(code(input(Write, Refused)), "write_refused_terminal");
    assert_eq!(
        code(input(Write, Refused).dispatched(true)),
        "write_indeterminate"
    );
    assert_eq!(
        code(input(Write, Refused).category(RefusalCategory::Transient)),
        "write_refused_transient"
    );
    assert_eq!(
        code(input(Write, Refused).category(RefusalCategory::Reobserve)),
        "write_refused_reobserve"
    );
    assert_eq!(
        code(input(Write, Refused).category(RefusalCategory::FixInput)),
        "write_refused_fix_input"
    );
    assert_eq!(code(input(Write, Partial)), "write_partial");
    assert_eq!(code(input(Write, TimedOut)), "write_timed_out");
    assert_eq!(
        code(input(Write, TimedOut).dispatched(false)),
        "write_refused_transient"
    );
    assert_eq!(code(input(Write, Indeterminate)), "write_indeterminate");
    assert_eq!(
        code(input(Write, Indeterminate).dispatched(false)),
        "write_refused_transient"
    );
    assert!(is_safe_to_auto_retry(&classify_action_outcome(
        input(Write, Indeterminate).dispatched(false)
    )));
    assert!(!is_safe_to_auto_retry(&classify_action_outcome(input(
        Write,
        Indeterminate
    ))));
}

#[test]
fn reads_driver_answers_like_v1() {
    let read = |is_error, text: &str, structured: Value| {
        action_result_from_driver(&DriverToolResult {
            tool: None,
            is_error,
            text,
            structured: &structured,
        })
    };
    assert_eq!(
        read(
            false,
            "",
            json!({"status": "refused", "refusal": {"code": "stale_element_token"}})
        ),
        ActionResult::Refused {
            reason: "staleElement",
            message: "The driver refused: stale_element_token.".into()
        }
    );
    assert_eq!(
        read(
            true,
            "  first line\nsecond",
            json!({"code": "secure_field"})
        ),
        ActionResult::Refused {
            reason: "privateMode",
            message: "first line".into()
        }
    );
    // An error code that can follow input stays unverifiable.
    assert!(matches!(
        read(true, "", json!({"code": "delivery_failed"})),
        ActionResult::Sent {
            outcome: SentOutcome::Unverifiable,
            ..
        }
    ));
    assert_eq!(
        read(
            false,
            "",
            json!({"effect": "confirmed", "focus_confirmed": false})
        ),
        ActionResult::Sent {
            outcome: SentOutcome::Unverifiable,
            dispatch: Dispatch::DispatchedUnknown,
            detail: Some("Target focus was not confirmed.".into())
        }
    );
    assert!(matches!(
        read(false, "", json!({"effect": "not_applied"})),
        ActionResult::Sent {
            outcome: SentOutcome::SuspectedNoop,
            dispatch: Dispatch::Verified,
            ..
        }
    ));
    let timed_out = read(false, "Deadline passed", json!({"effect": "unverifiable"}));
    assert_eq!(
        classify_computer_use_action_outcome(&timed_out, None).code,
        "write_timed_out"
    );
    let refused = read(
        false,
        "",
        json!({"effect": "refused", "code": "lock_timeout"}),
    );
    assert_eq!(
        classify_computer_use_action_outcome(&refused, None).code,
        "write_refused_transient"
    );
}

#[test]
fn a_value_write_needs_read_back_proof_to_read_as_confirmed() {
    let read = |tool: Option<&str>, structured: Value| {
        action_result_from_driver(&DriverToolResult {
            tool,
            is_error: false,
            text: "",
            structured: &structured,
        })
    };
    for tool in VALUE_WRITE_TOOLS {
        let bare = read(Some(tool), json!({"effect": "confirmed"}));
        assert_eq!(
            bare,
            ActionResult::Sent {
                outcome: SentOutcome::Unverifiable,
                dispatch: Dispatch::DispatchedUnknown,
                detail: Some("The driver did not read the value back.".into())
            },
            "{tool}"
        );
        let safety = classify_computer_use_action_outcome(&bare, None);
        assert_eq!(safety.code, "write_indeterminate");
        assert!(safety.possible_commit);
        assert!(!is_safe_to_auto_retry(&safety));
        assert!(matches!(
            read(Some(tool), json!({"effect": "confirmed", "verified": true})),
            ActionResult::Sent {
                outcome: SentOutcome::Confirmed,
                dispatch: Dispatch::Verified,
                ..
            }
        ));
        assert!(matches!(
            read(
                Some(tool),
                json!({"effect": "confirmed", "evidence": [{"kind": "value_readback"}]})
            ),
            ActionResult::Sent {
                outcome: SentOutcome::Confirmed,
                ..
            }
        ));
    }
    // A pointer or key action, or a reader that does not know the tool, reads as before.
    for tool in [Some("click"), Some("press_key"), None] {
        assert!(matches!(
            read(tool, json!({"effect": "confirmed"})),
            ActionResult::Sent {
                outcome: SentOutcome::Confirmed,
                ..
            }
        ));
    }
}

#[test]
fn unknown_refusal_reasons_default_to_reobserve_not_terminal() {
    for unknown in ["futureReason", "unknownOperationalRefusal", "custom_code"] {
        assert_eq!(
            classify_computer_use_refusal_reason(unknown),
            RefusalCategory::Reobserve,
            "unknown reason {unknown} must not default to Terminal"
        );
    }
    for tier1 in [
        "userStoppedSession",
        "userIntervened",
        "screenLocked",
        "permissionsNotGranted",
        "permissionsPending",
        "appNotAllowed",
        "blockedURL",
        "privateMode",
    ] {
        assert_eq!(
            classify_computer_use_refusal_reason(tier1),
            RefusalCategory::Terminal,
            "Tier 1 reason {tier1} must remain Terminal"
        );
    }
}

#[test]
fn an_explicit_effect_outranks_a_refused_status() {
    let read = |structured: Value| {
        action_result_from_driver(&DriverToolResult {
            tool: None,
            is_error: true,
            text: "Stopped (Esc).",
            structured: &structured,
        })
    };
    // A Windows stroke the person aborted after two keys went in.
    assert!(matches!(
        read(json!({
            "status": "refused",
            "code": "aborted_by_user",
            "effect": "partial",
            "effect_started": true,
            "inserted": 2,
            "refusal": {"code": "aborted_by_user"}
        })),
        ActionResult::Sent {
            outcome: SentOutcome::Partial,
            ..
        }
    ));
    // Aborted before any key: refused.
    assert!(matches!(
        read(json!({
            "status": "refused",
            "code": "aborted_by_user",
            "effect": "refused",
            "inserted": 0
        })),
        ActionResult::Refused {
            reason: "userStoppedSession",
            ..
        }
    ));
    // The pinned Windows driver's refusals read with their reasons.
    for (code, reason) in [
        ("target_elevated", "appNotAllowed"),
        ("input_preflight_failed", "appNotAllowed"),
        ("background_uipi_blocked", "appNotAllowed"),
        ("sendinput_swallowed", "appNotAllowed"),
        ("capture_excluded", "targetRefused"),
        ("window_occluded", "backgroundUnavailable"),
        ("point_outside_desktop", "invalidRequest"),
        ("input_delivery_unavailable", "targetRefused"),
    ] {
        let result = read(json!({"code": code, "effect": "refused"}));
        assert!(
            matches!(result, ActionResult::Refused { reason: r, .. } if r == reason),
            "{code}: {result:?}"
        );
    }
    // A pre-input code without an effect still reads as refused.
    assert!(matches!(
        read(json!({"code": "sendinput_swallowed"})),
        ActionResult::Refused { .. }
    ));

    // Driver-owned window-stack, Stage Manager, and password-field refusals map cleanly and
    // stay pre-dispatch even when `"effect": "refused"` is omitted.
    for (code, expected_reason, expected_retry) in [
        ("security_prompt_active", "appNotAllowed", RetryClass::Never),
        ("password_field_protected", "privateMode", RetryClass::Never),
        (
            "window_stack_occluded",
            "backgroundUnavailable",
            RetryClass::FixInput,
        ),
        (
            "stage_manager_thumbnail",
            "backgroundUnavailable",
            RetryClass::FixInput,
        ),
    ] {
        assert!(
            PRE_DISPATCH_CODES.contains(&code),
            "{code} must be in PRE_DISPATCH_CODES"
        );
        let result = read(json!({"code": code}));
        assert!(
            matches!(result, ActionResult::Refused { reason: r, .. } if r == expected_reason),
            "{code} without effect: {result:?}"
        );
        let safety = classify_computer_use_action_outcome(&result, Some(EffectKind::Write));
        assert!(
            !safety.possible_commit,
            "{code} must not set possible_commit"
        );
        assert_eq!(safety.retry_class, expected_retry, "{code}");
    }
}

#[test]
fn denylist_input_cancelled_fresh_view_and_hyprland_abi_are_pre_dispatch() {
    let read = |structured: Value| {
        action_result_from_driver(&DriverToolResult {
            tool: Some("click"),
            is_error: true,
            text: "Driver refused.",
            structured: &structured,
        })
    };

    for (code, expected_reason, expected_retry) in [
        (
            "computer_denylist_refused",
            "appNotAllowed",
            RetryClass::Never,
        ),
        ("hard_denied_app", "appNotAllowed", RetryClass::Never),
        ("input_cancelled", "userStoppedSession", RetryClass::Never),
        (
            "inter_field_fresh_view_blocked",
            "staleElement",
            RetryClass::NewKey,
        ),
        (
            "linux-hyprland-plugin-abi",
            "backgroundUnavailable",
            RetryClass::FixInput,
        ),
        (
            "linux_hyprland_plugin_abi",
            "backgroundUnavailable",
            RetryClass::FixInput,
        ),
    ] {
        assert!(
            PRE_DISPATCH_CODES.contains(&code),
            "{code} must be in PRE_DISPATCH_CODES"
        );
        let result = read(json!({"code": code}));
        assert!(
            matches!(result, ActionResult::Refused { reason: r, .. } if r == expected_reason),
            "{code} without effect: {result:?}"
        );
        let safety = classify_computer_use_action_outcome(&result, Some(EffectKind::Write));
        assert!(
            !safety.possible_commit,
            "{code} must not set possible_commit"
        );
        assert_eq!(safety.retry_class, expected_retry, "{code}");
    }
}
