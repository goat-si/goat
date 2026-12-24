use serde_json::json;

use super::{map_observe_uds_error, map_uds_error, parse_uds_response, phone_err_to_lock_denied};
use crate::guards::ControlLockDenied;
use crate::protocol::{CommandReceipt, PhoneError};
use crate::sidecar::UdsError;

#[test]
fn mixed_case_accessibility_busy_only_proves_nothing_sent_on_reads() {
    let error = || {
        Some(UdsError {
            code: " Accessibility_Busy ".into(),
            message: "occupied".into(),
            dispatched: None,
        })
    };
    let write = map_uds_error(error());
    assert!(matches!(write, PhoneError::Transport(_)), "{write:?}");
    assert_eq!(
        crate::adapter_helpers::sidecar_error_receipt("act", &write, true).effect,
        crate::ActionEffect::Unknown
    );
    let read = map_observe_uds_error(error());
    assert!(matches!(&read, PhoneError::PolicyDenied { code, .. } if code == "accessibility_busy"));
    assert_eq!(
        crate::adapter_helpers::sidecar_error_receipt("observe", &read, false).effect,
        crate::ActionEffect::NotSent
    );
}

#[test]
fn accessibility_busy_on_a_write_is_unsent_only_when_the_sidecar_says_it_never_dispatched() {
    let write = |dispatched| {
        map_uds_error(Some(UdsError {
            code: "accessibility_busy".to_owned(),
            message: "occupied".to_owned(),
            dispatched,
        }))
    };
    let unsent = write(Some(false));
    assert!(
        matches!(&unsent, PhoneError::Busy { code, .. } if code == "accessibility_busy"),
        "{unsent:?}"
    );
    let receipt = crate::adapter_helpers::sidecar_error_receipt("act", &unsent, true);
    assert_eq!(receipt.effect, crate::ActionEffect::NotSent);
    assert!(receipt.nothing_sent);
    assert_eq!(receipt.error_code.as_deref(), Some("accessibility_busy"));

    for dispatched in [Some(true), None] {
        let unknown = write(dispatched);
        assert!(
            matches!(unknown, PhoneError::Transport(_)),
            "{dispatched:?}: {unknown:?}"
        );
        let receipt = crate::adapter_helpers::sidecar_error_receipt("act", &unknown, true);
        assert_eq!(receipt.effect, crate::ActionEffect::Unknown);
        assert!(!receipt.nothing_sent, "{dispatched:?}");
    }
}

#[test]
fn dispatched_false_never_turns_an_unknown_error_into_an_unsent_one() {
    let err = map_uds_error(Some(UdsError {
        code: "unexpected_driver_fault".to_owned(),
        message: "socket reset".to_owned(),
        dispatched: Some(false),
    }));
    assert!(matches!(err, PhoneError::Transport(_)), "{err:?}");
}

#[test]
fn dispatched_is_read_from_the_wire_and_omitted_when_absent() {
    let parse = |error: serde_json::Value| {
        let line = serde_json::to_vec(&json!({ "id": 1, "ok": false, "error": error })).unwrap();
        parse_uds_response(&line).map(|resp| resp.error.expect("error"))
    };
    let base = json!({ "code": "accessibility_busy", "message": "occupied" });
    let absent = parse(base.clone()).unwrap();
    assert_eq!(absent.dispatched, None);
    assert_eq!(serde_json::to_value(&absent).unwrap(), base);
    for sent in [true, false] {
        let mut error = base.clone();
        error["dispatched"] = json!(sent);
        assert_eq!(parse(error).unwrap().dispatched, Some(sent));
    }
    let mut malformed = base;
    malformed["dispatched"] = json!("no");
    assert!(matches!(parse(malformed), Err(PhoneError::Transport(_))));
}

#[test]
fn android_observe_refusals_map_to_policy_denied_only_for_observe_rpcs() {
    for (code, message) in [
        ("accessibility_busy", "occupied"),
        ("dex_not_bundled", "missing helper"),
        ("screenshot_consent", "consent needed"),
        ("window_not_ready", "waiting for window"),
        ("foreground_app_unknown", "unknown app"),
        ("foreground_changed", "new app"),
        ("secure_screen_detected", "secure screen"),
        ("coord_space_uncalibrated", "missing screenshot"),
        ("window_offscreen_transition", "window animating offscreen"),
        (
            "uiautomation_connect_failed",
            "UiAutomation failed to connect",
        ),
    ] {
        let observe_err = map_observe_uds_error(Some(UdsError {
            code: code.to_owned(),
            message: message.to_owned(),
            dispatched: None,
        }));
        assert!(
            matches!(
                &observe_err,
                PhoneError::PolicyDenied {
                    code: mapped_code,
                    reason,
                } if mapped_code == code && reason == message
            ),
            "expected observe PolicyDenied for {code}, got {observe_err:?}"
        );

        let read = crate::adapter_helpers::sidecar_error_receipt("observe", &observe_err, false);
        assert_eq!(read.effect, crate::ActionEffect::NotSent);
        assert!(read.nothing_sent);
        assert_eq!(crate::refusal::policy_denied_code(code), code);
        assert!(crate::recovery_next_step(code).is_some(), "{code}");

        // Mutating RPCs use map_uds_error and MUST fail closed as Transport (tainted/Unknown).
        let mutating_err = map_uds_error(Some(UdsError {
            code: code.to_owned(),
            message: message.to_owned(),
            dispatched: None,
        }));
        let write = crate::adapter_helpers::sidecar_error_receipt("act", &mutating_err, true);
        assert_eq!(write.effect, crate::ActionEffect::Unknown);
        assert!(!write.nothing_sent);
        assert!(
            matches!(mutating_err, PhoneError::Transport(_)),
            "mutating map_uds_error must keep {code} fail-closed as Transport, got {mutating_err:?}"
        );
    }

    assert!(
        crate::recovery_next_step("accessibility_busy")
            .unwrap()
            .contains("phone.observe()")
    );

    let unknown_observe = map_observe_uds_error(Some(UdsError {
        code: "unexpected_driver_fault".to_owned(),
        message: "socket reset".to_owned(),
        dispatched: None,
    }));
    assert!(
        matches!(unknown_observe, PhoneError::Transport(_)),
        "unknown UDS error codes must remain Transport even on observe, got {unknown_observe:?}"
    );
}

#[test]
fn observe_developer_mode_disabled_maps_to_actionable_policy_denied_while_writes_fail_closed() {
    for (code, msg) in [
        ("developer_mode_disabled", "Developer Mode is off"),
        ("ios.devmode.disabled", "Developer Mode is disabled"),
        (
            "transport_error",
            "Developer mode is not enabled on device (kAMDMobileImageMounterDiskImageRestricted, CoreDeviceError 12040)",
        ),
        (
            "mount_failed",
            "CoreDeviceError 12040: disk image restricted",
        ),
    ] {
        let read_err = map_observe_uds_error(Some(UdsError {
            code: code.to_owned(),
            message: msg.to_owned(),
            dispatched: None,
        }));
        assert!(
            matches!(
                &read_err,
                PhoneError::PolicyDenied { code, .. } if code == "developer_mode_disabled"
            ),
            "expected developer_mode_disabled on observe for ({code}, {msg}), got {read_err:?}"
        );
        let write_err = map_uds_error(Some(UdsError {
            code: code.to_owned(),
            message: msg.to_owned(),
            dispatched: None,
        }));
        assert!(
            matches!(write_err, PhoneError::Transport(_)),
            "mutating RPC must stay Transport for ({code}, {msg}), got {write_err:?}"
        );
    }
}

#[test]
fn alpha18_not_sent_injector_and_observe_codes_do_not_collapse_to_transport() {
    // Pre-dispatch injector busy/unavailable guarantee NotSent on both observe and act.
    let busy_obs = map_observe_uds_error(Some(UdsError {
        code: " Input_Injector_Busy ".to_owned(),
        message: "HID queue saturated".to_owned(),
        dispatched: None,
    }));
    assert!(
        matches!(
            &busy_obs,
            PhoneError::Busy { code, reason }
                if code == "input_injector_busy" && reason == "HID queue saturated"
        ),
        "expected Busy for input_injector_busy on observe, got {busy_obs:?}"
    );
    let busy_obs_receipt =
        crate::adapter_helpers::sidecar_error_receipt("observe", &busy_obs, false);
    assert_eq!(busy_obs_receipt.effect, crate::ActionEffect::NotSent);
    assert!(busy_obs_receipt.nothing_sent);
    assert_eq!(
        busy_obs_receipt.error_code.as_deref(),
        Some("input_injector_busy")
    );
    assert!(crate::refusal::is_transient_busy_code(
        "input_injector_busy"
    ));
    assert!(crate::recovery_next_step("input_injector_busy").is_some());

    let busy_act = map_uds_error(Some(UdsError {
        code: "input_injector_busy".to_owned(),
        message: "HID queue saturated".to_owned(),
        dispatched: None,
    }));
    assert!(
        matches!(
            &busy_act,
            PhoneError::Busy { code, reason }
                if code == "input_injector_busy" && reason == "HID queue saturated"
        ),
        "expected Busy for input_injector_busy on act, got {busy_act:?}"
    );
    let busy_act_receipt = crate::adapter_helpers::sidecar_error_receipt("act", &busy_act, true);
    assert_eq!(busy_act_receipt.effect, crate::ActionEffect::NotSent);
    assert!(busy_act_receipt.nothing_sent);
    assert_eq!(
        busy_act_receipt.error_code.as_deref(),
        Some("input_injector_busy")
    );

    let unavail_obs = map_observe_uds_error(Some(UdsError {
        code: "input_injector_unavailable".to_owned(),
        message: "CoreHID driver unavailable".to_owned(),
        dispatched: None,
    }));
    assert!(
        matches!(
            &unavail_obs,
            PhoneError::PolicyDenied { code, reason }
                if code == "input_injector_unavailable" && reason == "CoreHID driver unavailable"
        ),
        "expected PolicyDenied for input_injector_unavailable on observe, got {unavail_obs:?}"
    );

    let unavail_act = map_uds_error(Some(UdsError {
        code: "INPUT_INJECTOR_UNAVAILABLE".to_owned(),
        message: "CoreHID driver unavailable".to_owned(),
        dispatched: None,
    }));
    assert!(
        matches!(
            &unavail_act,
            PhoneError::PolicyDenied { code, reason }
                if code == "input_injector_unavailable" && reason == "CoreHID driver unavailable"
        ),
        "expected PolicyDenied for input_injector_unavailable on act, got {unavail_act:?}"
    );
    let unavail_receipt = crate::adapter_helpers::sidecar_error_receipt("act", &unavail_act, true);
    assert_eq!(unavail_receipt.effect, crate::ActionEffect::NotSent);
    assert!(unavail_receipt.nothing_sent);
    assert_eq!(
        unavail_receipt.error_code.as_deref(),
        Some("input_injector_unavailable")
    );
    assert!(crate::recovery_next_step("input_injector_unavailable").is_some());

    // Additional alpha.18 observe-only NotSent refusals must preserve their exact codes on observe
    // (including in emitted CommandReceipts and recovery_next_step) while remaining fail-closed
    // Transport on mutating RPCs.
    for code in [
        "app_unresponsive",
        "developer_mode_disabled",
        "developer_mode_required",
        "device_locked",
        "hid_unavailable",
        "tunnel_unavailable",
        "accessibility_unavailable",
        "screen_capture_unavailable",
    ] {
        let obs = map_observe_uds_error(Some(UdsError {
            code: code.to_owned(),
            message: format!("detail for {code}"),
            dispatched: None,
        }));
        assert!(
            matches!(&obs, PhoneError::PolicyDenied { code: c, .. } if c == code),
            "observe must preserve {code} as PolicyDenied, got {obs:?}"
        );
        let obs_receipt = crate::adapter_helpers::sidecar_error_receipt("observe", &obs, false);
        assert_eq!(obs_receipt.effect, crate::ActionEffect::NotSent);
        assert!(obs_receipt.nothing_sent);
        assert_eq!(
            obs_receipt.error_code.as_deref(),
            Some(code),
            "emitted receipt must preserve exact error_code for {code}"
        );
        assert_eq!(crate::refusal::policy_denied_code(code), code);
        assert!(
            crate::recovery_next_step(code).is_some(),
            "recovery_next_step must cover {code}"
        );

        let act = map_uds_error(Some(UdsError {
            code: code.to_owned(),
            message: format!("detail for {code}"),
            dispatched: None,
        }));
        assert!(
            matches!(act, PhoneError::Transport(_)),
            "mutating map_uds_error must keep {code} fail-closed as Transport, got {act:?}"
        );
    }

    // stale_observation on observe maps to StaleSnapshot (NotSent), not Transport.
    let stale = map_observe_uds_error(Some(UdsError {
        code: "stale_observation".to_owned(),
        message: "snapshot superseded".to_owned(),
        dispatched: None,
    }));
    assert!(
        matches!(stale, PhoneError::StaleSnapshot { .. }),
        "expected StaleSnapshot for stale_observation, got {stale:?}"
    );
}

#[test]
fn alpha18_additive_diagnostic_fields_survive_receipt_and_error_response_mapping() {
    // 1. Receipt-shaped ok:true response with top-level additive diagnostics on result & envelope.
    let raw_ok = json!({
        "id": 42,
        "ok": true,
        "driverDiagnostics": { "backend": "coredevice", "tunnelRttMs": 11 },
        "result": {
            "verdict": "confirmed",
            "effect": "done",
            "snapshotId": "snap-18",
            "errorCode": null,
            "nothingSent": false,
            "detail": { "foregroundBundle": "com.apple.Preferences" },
            "curtainTrigger": "protected_step",
            "clearCondition": "user_resume",
            "surfaceAttested": true,
            "lockStateSignals": { "hidLock": false, "springboard": "unlocked" }
        }
    });
    let mut line = serde_json::to_vec(&raw_ok).expect("serialize ok response");
    line.push(b'\n');

    let parsed = parse_uds_response(&line).expect("parse ok UDS response");
    assert!(parsed.ok);
    let receipt: CommandReceipt =
        serde_json::from_value(parsed.result.expect("result present")).expect("decode receipt");
    assert_eq!(
        receipt.detail["foregroundBundle"],
        json!("com.apple.Preferences")
    );
    assert_eq!(
        receipt.detail["driverDiagnostics"]["backend"],
        json!("coredevice")
    );
    assert_eq!(receipt.detail["curtainTrigger"], json!("protected_step"));
    assert_eq!(receipt.detail["clearCondition"], json!("user_resume"));
    assert_eq!(receipt.detail["surfaceAttested"], json!(true));
    assert_eq!(
        receipt.detail["lockStateSignals"]["springboard"],
        json!("unlocked")
    );

    // 2. Existing detail keys are never overwritten, and conflicting surfaceAttested aliases
    // are both preserved so downstream surface_leak guards fail closed on mismatch.
    let raw_conflict = json!({
        "id": 43,
        "ok": true,
        "result": {
            "verdict": "confirmed",
            "effect": "done",
            "snapshotId": "snap-19",
            "errorCode": null,
            "nothingSent": false,
            "detail": { "surfaceAttested": false },
            "surfaceAttested": true,
            "surface_attested": true
        }
    });
    let mut conflict_line = serde_json::to_vec(&raw_conflict).expect("serialize conflict");
    conflict_line.push(b'\n');
    let parsed_conflict = parse_uds_response(&conflict_line).expect("parse conflict response");
    let conflict_receipt: CommandReceipt =
        serde_json::from_value(parsed_conflict.result.expect("result")).expect("decode receipt");
    assert_eq!(
        conflict_receipt.detail["surfaceAttested"],
        json!(false),
        "existing detail.surfaceAttested must not be overwritten"
    );
    assert_eq!(
        conflict_receipt.detail["surface_attested"],
        json!(true),
        "snake_case alias must be preserved so conflict detectors see both"
    );

    // 3. Error response with additive diagnostic fields preserves them in error mapping without
    // collapsing NotSent codes into Transport.
    let raw_err = json!({
        "id": 44,
        "ok": false,
        "error": {
            "code": "input_injector_busy",
            "message": "HID injector busy",
            "driverDiagnostics": { "queueDepth": 4 },
            "curtainTrigger": "paused",
            "clearCondition": "resume_control",
            "surfaceAttested": false,
            "lockStateSignals": { "passcodeVisible": true }
        }
    });
    let mut err_line = serde_json::to_vec(&raw_err).expect("serialize err response");
    err_line.push(b'\n');
    let parsed_err = parse_uds_response(&err_line).expect("parse err UDS response");
    assert!(!parsed_err.ok);
    let mapped = map_observe_uds_error(parsed_err.error);
    match mapped {
        PhoneError::Busy { code, reason } => {
            assert_eq!(code, "input_injector_busy");
            assert!(reason.contains("HID injector busy"), "{reason}");
            assert!(reason.contains("driverDiagnostics"), "{reason}");
            assert!(reason.contains("curtainTrigger"), "{reason}");
            assert!(reason.contains("clearCondition"), "{reason}");
            assert!(reason.contains("surfaceAttested"), "{reason}");
            assert!(reason.contains("lockStateSignals"), "{reason}");
        }
        other => panic!("expected Busy with diagnostics, got {other:?}"),
    }

    // 4. Legacy response without additive fields remains 100% backward compatible.
    let legacy = json!({
        "id": 45,
        "ok": true,
        "result": { "devices": [] }
    });
    let mut legacy_line = serde_json::to_vec(&legacy).expect("serialize legacy");
    legacy_line.push(b'\n');
    let parsed_legacy = parse_uds_response(&legacy_line).expect("parse legacy response");
    assert_eq!(parsed_legacy.result, Some(json!({ "devices": [] })));
}

#[test]
fn diagnostics_fail_closed_on_same_key_attestation_conflict_and_do_not_corrupt_lock_denial() {
    // 1. Same-key conflict: detail says surfaceAttested:true while outer result or envelope says
    // false -> false MUST win fail-closed.
    let raw_detail_vs_result = json!({
        "id": 50,
        "ok": true,
        "surfaceAttested": false,
        "result": {
            "verdict": "confirmed",
            "effect": "done",
            "snapshotId": "snap-50",
            "errorCode": null,
            "nothingSent": false,
            "detail": { "surfaceAttested": true },
            "surfaceAttested": true
        }
    });
    let mut line = serde_json::to_vec(&raw_detail_vs_result).expect("serialize");
    line.push(b'\n');
    let parsed = parse_uds_response(&line).expect("parse");
    let receipt: CommandReceipt =
        serde_json::from_value(parsed.result.expect("result")).expect("decode");
    assert_eq!(
        receipt.detail["surfaceAttested"],
        json!(false),
        "outer surfaceAttested:false must override inner true fail-closed"
    );
    assert!(
        !crate::guards::detail_has_attested_surface_metadata(&receipt.detail),
        "conflicting attestation must fail closed in surface_leak guard"
    );

    // 2. control_locked with "already held" + diagnostics containing "curtainTrigger": null must
    // still map to ControlLockDenied::AlreadyHeld, NOT Paused.
    let raw_lock_err = json!({
        "id": 51,
        "ok": false,
        "error": {
            "code": "control_locked",
            "message": "lock already held by another owner",
            "curtainTrigger": null,
            "clearCondition": "resume_after_pause"
        }
    });
    let mut lock_line = serde_json::to_vec(&raw_lock_err).expect("serialize");
    lock_line.push(b'\n');
    let parsed_lock = parse_uds_response(&lock_line).expect("parse lock err");
    let phone_err = map_uds_error(parsed_lock.error);
    assert_eq!(
        phone_err_to_lock_denied("dev-1", phone_err),
        ControlLockDenied::AlreadyHeld {
            device_id: "dev-1".to_owned(),
        }
    );

    // 3. Error message containing literal "[diagnostics:" must not suppress real diagnostics.
    let raw_spoof = json!({
        "id": 52,
        "ok": false,
        "error": {
            "code": "input_injector_busy",
            "message": "fake [diagnostics: none]",
            "driverDiagnostics": { "real": true }
        }
    });
    let mut spoof_line = serde_json::to_vec(&raw_spoof).expect("serialize");
    spoof_line.push(b'\n');
    let parsed_spoof = parse_uds_response(&spoof_line).expect("parse spoof");
    let msg = parsed_spoof.error.expect("error").message;
    assert!(
        msg.contains(r#""real":true"#),
        "real diagnostics must not be suppressed by literal substring in message: {msg}"
    );
}

#[test]
fn alpha20_operator_only_and_ax_timeout_respect_fail_closed_mutation_invariant() {
    // `operator_only` (#74) is provably pre-dispatch NotSent on both observe and mutating RPCs.
    for (is_observe, err) in [
        (
            true,
            map_observe_uds_error(Some(UdsError {
                code: " Operator_Only ".to_owned(),
                message: "device is operator-only".to_owned(),
                dispatched: None,
            })),
        ),
        (
            false,
            map_uds_error(Some(UdsError {
                code: "operator_only".to_owned(),
                message: "device is operator-only".to_owned(),
                dispatched: None,
            })),
        ),
    ] {
        assert!(
            matches!(
                &err,
                PhoneError::PolicyDenied { code, reason }
                    if code == "operator_only" && reason == "device is operator-only"
            ),
            "expected PolicyDenied for operator_only (observe={is_observe}), got {err:?}"
        );
        let receipt = crate::adapter_helpers::sidecar_error_receipt(
            if is_observe { "observe" } else { "act" },
            &err,
            !is_observe,
        );
        assert_eq!(receipt.effect, crate::ActionEffect::NotSent);
        assert!(receipt.nothing_sent);
        assert_eq!(receipt.error_code.as_deref(), Some("operator_only"));
    }
    assert_eq!(
        crate::refusal::policy_denied_code("operator_only"),
        "operator_only"
    );
    assert!(crate::recovery_next_step("operator_only").is_some());

    // `ax_timeout` (#74) is NotSent ONLY on read-only observe RPCs; mutating RPCs MUST stay
    // fail-closed Transport (Effect::Unknown + taint).
    let ax_obs = map_observe_uds_error(Some(UdsError {
        code: " AX_Timeout ".to_owned(),
        message: "AX query exceeded deadline".to_owned(),
        dispatched: None,
    }));
    assert!(
        matches!(
            &ax_obs,
            PhoneError::PolicyDenied { code, reason }
                if code == "ax_timeout" && reason == "AX query exceeded deadline"
        ),
        "expected PolicyDenied for ax_timeout on observe, got {ax_obs:?}"
    );
    let ax_obs_receipt = crate::adapter_helpers::sidecar_error_receipt("observe", &ax_obs, false);
    assert_eq!(ax_obs_receipt.effect, crate::ActionEffect::NotSent);
    assert!(ax_obs_receipt.nothing_sent);
    assert_eq!(ax_obs_receipt.error_code.as_deref(), Some("ax_timeout"));
    assert_eq!(
        crate::refusal::policy_denied_code("ax_timeout"),
        "ax_timeout"
    );
    assert!(crate::recovery_next_step("ax_timeout").is_some());

    let ax_act = map_uds_error(Some(UdsError {
        code: "ax_timeout".to_owned(),
        message: "AX query exceeded deadline".to_owned(),
        dispatched: None,
    }));
    assert!(
        matches!(ax_act, PhoneError::Transport(_)),
        "mutating map_uds_error MUST keep ax_timeout fail-closed as Transport, got {ax_act:?}"
    );
    let ax_act_receipt = crate::adapter_helpers::sidecar_error_receipt("act", &ax_act, true);
    assert_eq!(ax_act_receipt.effect, crate::ActionEffect::Unknown);
    assert!(!ax_act_receipt.nothing_sent);

    // `paste_permission_prompt_detected` MUST stay fail-closed Transport on mutating UDS errors.
    let paste_act = map_uds_error(Some(UdsError {
        code: "paste_permission_prompt_detected".to_owned(),
        message: "iOS paste prompt interrupted typing".to_owned(),
        dispatched: None,
    }));
    assert!(
        matches!(paste_act, PhoneError::Transport(_)),
        "mutating map_uds_error MUST keep paste_permission_prompt_detected fail-closed as Transport, got {paste_act:?}"
    );
    let paste_act_receipt = crate::adapter_helpers::sidecar_error_receipt("act", &paste_act, true);
    assert_eq!(paste_act_receipt.effect, crate::ActionEffect::Unknown);
    assert!(!paste_act_receipt.nothing_sent);

    // `flagSecureAllowedByHost` on outer envelope merges fail-closed into receipt.detail.
    let raw_flag_secure = json!({
        "id": 74,
        "ok": true,
        "flagSecureAllowedByHost": true,
        "result": {
            "verdict": "confirmed",
            "effect": "done",
            "snapshotId": "snap-74",
            "errorCode": null,
            "nothingSent": false,
            "detail": { "flagSecureAllowedByHost": false }
        }
    });
    let mut fs_line = serde_json::to_vec(&raw_flag_secure).expect("serialize");
    fs_line.push(b'\n');
    let parsed_fs = parse_uds_response(&fs_line).expect("parse flagSecureAllowedByHost response");
    let fs_receipt: CommandReceipt =
        serde_json::from_value(parsed_fs.result.expect("result")).expect("decode");
    assert_eq!(
        fs_receipt.detail["flagSecureAllowedByHost"],
        json!(true),
        "outer flagSecureAllowedByHost:true must win fail-closed over inner false"
    );
}

#[test]
fn policy_and_tier2_uds_error_codes_preserve_exact_code_as_unsent_policy_denied() {
    for (raw_code, expected_code) in [
        (
            "secure_field_requires_fill_secret",
            "secure_field_requires_fill_secret",
        ),
        ("secure_element_blocked", "secure_element_blocked"),
        ("target_covered", "target_covered"),
        ("target_disabled", "target_disabled"),
        ("control_disabled", "control_disabled"),
        ("active_call_in_progress", "active_call_in_progress"),
        ("incoming_call_active", "incoming_call_active"),
    ] {
        let act_err = map_uds_error(Some(UdsError {
            code: raw_code.to_owned(),
            message: format!("specific reason for {raw_code}"),
            dispatched: None,
        }));
        assert!(
            matches!(
                &act_err,
                PhoneError::PolicyDenied { code, reason }
                    if code == expected_code && reason.contains(raw_code)
            ),
            "expected PolicyDenied for {raw_code} on act, got {act_err:?}"
        );
        let act_receipt = crate::adapter_helpers::sidecar_error_receipt("act", &act_err, true);
        assert_eq!(act_receipt.effect, crate::ActionEffect::NotSent);
        assert!(act_receipt.nothing_sent);
        assert_eq!(act_receipt.error_code.as_deref(), Some(expected_code));
        assert_eq!(crate::refusal::policy_denied_code(raw_code), expected_code);
        assert!(crate::recovery_next_step(raw_code).is_some(), "{raw_code}");

        let obs_err = map_observe_uds_error(Some(UdsError {
            code: raw_code.to_owned(),
            message: format!("specific reason for {raw_code}"),
            dispatched: None,
        }));
        assert!(
            matches!(
                &obs_err,
                PhoneError::PolicyDenied { code, .. } if code == expected_code
            ),
            "expected PolicyDenied for {raw_code} on observe, got {obs_err:?}"
        );
    }
}
