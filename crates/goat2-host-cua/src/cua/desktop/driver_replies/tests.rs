use super::*;
use serde_json::json;
#[test]
fn structured_codes_are_refused_in_flat_nested_and_error_envelopes() {
    for (code, expected, category) in [
        (
            "save_panel_restricted",
            "save_panel_restricted",
            "targetRefused",
        ),
        (
            "security_prompt_protected",
            "security_prompt",
            "appNotAllowed",
        ),
        ("POINTER_BUSY", "pointer_busy", "busy"),
    ] {
        for payload in [
            json!({"effect":"refused", "code":code, "retry_after_ms":123}),
            json!({"status":"refused", "refusal":{"code":code,"retry_after_ms":123}}),
            json!({"code":code,"retry_after_ms":123}),
        ] {
            let reply = json!({"result":{"isError":true,"structuredContent":payload}});
            let error = driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(error.code, expected, "{reply}");
            assert_eq!(error.refused, Some(category));
            assert_eq!(error.detail.as_deref(), Some(expected));
            assert!(!error.effect_started);
            if expected == "pointer_busy" {
                assert!(error.next_step.contains("123 ms"));
            }
        }
        for payload in [
            json!({"effect":"refused", "code":code}),
            json!({"status":"refused", "refusal":{"code":code}}),
        ] {
            let reply = json!({"result":{"structuredContent":payload}});
            let error = driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(error.code, expected);
            assert_eq!(error.refused, Some(category));
        }
        let reply = json!({"result":{"isError":true,"structuredContent":{"effect":"unverifiable","code":code}}});
        assert!(driver_outcome_safety(Some("click"), &reply, None).possible_commit);
        let error = driver_error(&reply, Some("click"), None).unwrap();
        assert_ne!(error.code, expected, "{reply}");
        let conflict = json!({"status":"not_started","result":{"isError":true,"structuredContent":{"status":"refused","effect":"unverifiable","code":code}}});
        assert!(driver_outcome_safety(Some("click"), &conflict, None).possible_commit);
        assert_eq!(
            driver_error(&conflict, Some("click"), None).unwrap().code,
            "unknown_outcome"
        );
    }
}

#[test]
fn unreadable_readback_never_maps_to_confirmed_and_clamps_recovery_action() {
    let reply = json!({
        "status": "settled",
        "result": {
            "isError": false,
            "structuredContent": {
                "effect": "confirmed",
                "readback_available": false,
                "recovery_action": "retry"
            }
        }
    });
    let res = driver_result("set_value", &reply);
    assert_eq!(res.category, DispatchCategory::Unverifiable);
    assert!(res.safety.possible_commit);
    assert_eq!(res.recovery_action, Some(RecoveryAction::UseDifferentTool));
    assert!(
        res.evidence
            .contains(&"driver:readback_available=false".to_owned())
    );

    let partial = json!({
        "status": "settled",
        "result": {
            "isError": false,
            "structuredContent": {
                "effect": "partial",
                "code": "type_budget_exhausted",
                "recovery_action": "retry"
            }
        }
    });
    let partial_res = driver_result("type_text", &partial);
    assert_eq!(partial_res.category, DispatchCategory::Partial);
    assert_eq!(
        partial_res.recovery_action,
        Some(RecoveryAction::UseDifferentTool)
    );
}

/// A value write (typed text, a set value) that the driver calls confirmed without saying it
/// read the value back is a claim with no proof: it reads as unverifiable, never confirmed,
/// and the receipt says the read-back was missing.
#[test]
fn a_value_write_confirmed_without_read_back_evidence_is_unverifiable() {
    for tool in ["type_text", "type_text_chars", "set_value"] {
        for payload in [
            json!({"effect": "confirmed"}),
            json!({"effect": "confirmed", "evidence": []}),
            json!({"effect": "confirmed", "verified": false}),
            json!({"effect": "confirmed", "verified": "true"}),
            json!({"effect": "confirmed", "evidence": "value_readback"}),
            json!({"effect": "confirmed", "evidence": [{"kind": "window_change", "detail": "a popup opened"}]}),
            json!({"effect": "confirmed", "evidence": [{"detail": "value_readback"}]}),
            json!({"effect": "confirmed", "verified": false, "evidence": [{"kind": "value_readback"}]}),
        ] {
            let reply = json!({"status": "settled", "result": {"isError": false, "structuredContent": payload}});
            let res = driver_result(tool, &reply);
            assert_eq!(
                res.category,
                DispatchCategory::Unverifiable,
                "{tool} {payload}"
            );
            assert!(
                res.evidence
                    .contains(&"driver:value_readback=missing".to_owned()),
                "{tool} {payload}: {:?}",
                res.evidence
            );
            assert!(!res.evidence.contains(&"driver:effect=confirmed".to_owned()));
            assert!(res.safety.possible_commit, "{tool} {payload}");
            assert_eq!(res.safety.code, "write_indeterminate", "{tool} {payload}");
            assert_eq!(res.recovery_action, Some(RecoveryAction::UseDifferentTool));
        }
    }
}

#[test]
fn a_value_write_confirmed_with_read_back_evidence_stays_confirmed() {
    for tool in ["type_text", "type_text_chars", "set_value"] {
        for payload in [
            // The pinned drivers' own shape: verified mirrors a trusted read-back.
            json!({"effect": "confirmed", "verified": true, "path": "ax"}),
            json!({"effect": "confirmed", "evidence": [{"kind": "value_readback", "detail": "value read back as 42"}]}),
            json!({"effect": "confirmed", "evidence": [{"kind": "window_change"}, {"kind": "accessibility_readback"}]}),
            json!({"effect": "confirmed", "evidence": [{"kind": "browser_readback"}]}),
        ] {
            let reply = json!({"status": "settled", "result": {"isError": false, "structuredContent": payload}});
            let res = driver_result(tool, &reply);
            assert_eq!(
                res.category,
                DispatchCategory::Confirmed,
                "{tool} {payload}"
            );
            assert_eq!(res.safety.code, "write_committed", "{tool} {payload}");
            assert_eq!(res.recovery_action, None);
        }
    }
    // Tools that do not write a value keep reading the driver's confirmed as before.
    for tool in ["click", "press_key", "scroll"] {
        let reply = json!({"status": "settled", "result": {"isError": false, "structuredContent": {"effect": "confirmed"}}});
        assert_eq!(
            driver_result(tool, &reply).category,
            DispatchCategory::Confirmed,
            "{tool}"
        );
    }
}

#[test]
fn new_refusal_codes_and_clamped_recovery_action() {
    let confirm = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "effect": "refused",
                "code": "confirmation_required",
                "recovery_action": "ask_user"
            }
        }
    });
    let err = driver_error(&confirm, Some("press_key"), None).unwrap();
    assert_eq!(err.code, "confirmation_required");
    assert!(!err.effect_started);
    assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser));

    let shot = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "effect": "refused",
                "code": "screenshot_required",
                "recovery_action": "use_different_tool"
            }
        }
    });
    let shot_err = driver_error(&shot, Some("zoom"), None).unwrap();
    assert_eq!(shot_err.code, "screenshot_required");
    assert!(!shot_err.effect_started);
    assert_eq!(
        shot_err.recovery_action,
        Some(RecoveryAction::UseDifferentTool)
    );

    let partial_err_reply = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "effect": "partial",
                "code": "type_budget_exhausted",
                "recovery_action": "retry"
            }
        }
    });
    let clamped = driver_error(&partial_err_reply, Some("type_text"), None).unwrap();
    assert_eq!(
        clamped.recovery_action,
        Some(RecoveryAction::UseDifferentTool)
    );
    assert_eq!(
        clamped.effective_recovery_action(),
        RecoveryAction::UseDifferentTool
    );
}

#[test]
fn unknown_driver_refusal_never_collapses_to_permission_denied() {
    for raw_code in [
        "future_unknown_code_xyz",
        "window_not_key",
        "menu_path_unavailable",
        "element_disabled",
        "ax_timeout",
    ] {
        let reply = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "refused",
                    "code": raw_code
                }
            }
        });
        let err = driver_error(&reply, Some("click"), None).unwrap();
        assert_eq!(err.code, "driver_refused", "{raw_code}");
        assert_ne!(err.code, "permission_denied", "{raw_code}");
        assert_ne!(err.code, "unknown_outcome", "{raw_code}");
        assert!(!err.effect_started, "{raw_code}");
        assert_eq!(err.detail.as_deref(), Some(raw_code));
    }

    // Effect-less pre-dispatch errors (`isError: true` without `effect`) must not drop to downstream_failure.
    for (raw_code, expected) in [
        ("invalid_arguments", "invalid_argument"),
        ("stale_element_token", "stale_reference"),
        ("not_editable", "not_editable"),
        ("action_unavailable", "unsupported"),
        ("input_busy", "unavailable"),
        ("uac_prompt", "security_prompt"),
        ("uipi_blocked", "elevated_window_restricted"),
        ("session_0", "computer_use_unavailable"),
        ("uia_helper_missing", "computer_use_driver_missing"),
        ("wayland_portal_denied", "portal_consent_required"),
        ("atspi_unavailable", "unsupported"),
        ("no_compositor", "unavailable"),
    ] {
        let reply = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "code": raw_code
                }
            }
        });
        let err = driver_error(&reply, Some("click"), None).unwrap();
        assert_eq!(err.code, expected, "{raw_code}");
        assert!(!err.effect_started, "{raw_code}");
    }
}

#[test]
fn not_editable_and_keys_sent_false_are_never_disguised_as_unverifiable() {
    // FocusDispatch::Indeterminate: isError: false, effect: "unverifiable", code: "not_editable", keys_sent: false
    let indeterminate = json!({
        "status": "settled",
        "result": {
            "isError": false,
            "structuredContent": {
                "code": "not_editable",
                "effect": "unverifiable",
                "keys_sent": false,
                "message": "the focus action was not confirmed; no value or keys were sent."
            }
        }
    });
    let res = driver_result("type_text", &indeterminate);
    assert_eq!(res.category, DispatchCategory::SuspectedNoop);
    assert!(
        res.warnings
            .iter()
            .any(|w| w.contains("no text or keys were sent")),
        "expected honest not-sent warning: {:?}",
        res.warnings
    );
    assert!(
        res.evidence
            .contains(&"driver:code=not_editable".to_owned())
    );
    assert!(res.evidence.contains(&"driver:keys_sent=false".to_owned()));
    assert_eq!(res.recovery_action, Some(RecoveryAction::UseDifferentTool));

    // FocusDispatch::SentAx: isError: false, effect: "partial", code: "not_editable", keys_sent: false
    let partial = json!({
        "status": "settled",
        "result": {
            "isError": false,
            "structuredContent": {
                "code": "not_editable",
                "effect": "partial",
                "keys_sent": false
            }
        }
    });
    let partial_res = driver_result("type_text", &partial);
    assert_eq!(partial_res.category, DispatchCategory::Partial);
    assert!(
        partial_res
            .warnings
            .iter()
            .any(|w| w.contains("no text or keys were sent"))
    );
    assert!(
        partial_res
            .evidence
            .contains(&"driver:keys_sent=false".to_owned())
    );

    // FocusDispatch::None: effect: "refused", code: "not_editable", keys_sent: false
    let refused = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "code": "not_editable",
                "effect": "refused",
                "keys_sent": false
            }
        }
    });
    let err = driver_error(&refused, Some("type_text"), None).unwrap();
    assert_eq!(err.code, "not_editable");
    assert!(!err.effect_started);
}

#[test]
fn possible_commit_is_error_partial_and_jsonrpc_error_set_effect_started() {
    // isError: true with explicit non-refusal effect ("partial") preserves effect_started + safety.
    let partial_err = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "code": "interrupted",
                "effect": "partial"
            },
            "content": [{"type": "text", "text": "input interrupted mid-click"}]
        }
    });
    let err = driver_error(&partial_err, Some("click"), None).unwrap();
    assert_eq!(err.code, "downstream_failure");
    assert!(
        err.effect_started,
        "isError: true + effect: partial must set effect_started = true"
    );
    assert_eq!(
        err.safety.as_ref().map(|s| s.possible_commit),
        Some(true),
        "isError: true + effect: partial must attach safety.possible_commit = true"
    );

    // JSON-RPC -32000 error envelope marked with data.safety.possibleCommit = true.
    let rpc_err = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "error": {
            "code": -32000,
            "message": "driver crashed after posting click",
            "data": {
                "safety": {
                    "possibleCommit": true
                }
            }
        }
    });
    let err2 = driver_error(&rpc_err, Some("click"), None).unwrap();
    assert_eq!(err2.code, "downstream_failure");
    assert!(
        err2.effect_started,
        "JSON-RPC -32000 error with possibleCommit must set effect_started = true"
    );
    assert_eq!(
        err2.safety.as_ref().map(|s| s.possible_commit),
        Some(true),
        "JSON-RPC -32000 error must attach safety.possible_commit = true"
    );
}

#[test]
fn human_yield_and_typing_codes_preserve_distinct_metadata_and_soft_yield_retry() {
    let yield_reply = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "effect": "refused",
                "code": "human_yield",
                "driverCode": "foreground_window_input_active",
                "human_yield": true,
                "frontmost": "com.kakao.KakaoTalkMac",
                "window_scope": "same_window",
                "idle_ms": 420,
                "retry_after_ms": 2580
            }
        }
    });
    let err = driver_error(&yield_reply, Some("click"), None).unwrap();
    assert_eq!(err.code, "human_yield");
    assert_ne!(err.code, "user_interacting");
    assert_eq!(err.refused, Some("targetRefused"));
    assert_eq!(
        err.detail.as_deref(),
        Some("foreground_window_input_active")
    );
    assert_eq!(err.recovery_action, Some(RecoveryAction::Retry));
    assert!(!err.effect_started);
    assert!(err.next_step.contains("2580 ms"), "{}", err.next_step);
    assert!(err.evidence.contains(&"driver:code=human_yield".to_owned()));
    assert!(
        err.evidence
            .contains(&"driver:driver_code=foreground_window_input_active".to_owned())
    );
    assert!(err.evidence.contains(&"driver:human_yield=true".to_owned()));
    assert!(
        err.evidence
            .contains(&"driver:frontmost=com.kakao.KakaoTalkMac".to_owned())
    );
    assert!(
        err.evidence
            .contains(&"driver:window_scope=same_window".to_owned())
    );
    assert!(err.evidence.contains(&"driver:idle_ms=420".to_owned()));
    assert!(
        err.evidence
            .contains(&"driver:retry_after_ms=2580".to_owned())
    );

    let meta = driver_refusal_metadata(&yield_reply).expect("structured yield metadata");
    assert_eq!(
        meta,
        DriverRefusalMetadata {
            driver_code: Some("foreground_window_input_active".into()),
            human_yield: true,
            frontmost: Some("com.kakao.KakaoTalkMac".into()),
            window_scope: Some("same_window".into()),
            idle_ms: Some(420),
            retry_after_ms: Some(2580),
        }
    );
    assert_eq!(
        meta.to_json(),
        json!({
            "driverCode": "foreground_window_input_active",
            "humanYield": true,
            "frontmost": "com.kakao.KakaoTalkMac",
            "windowScope": "same_window",
            "idleMs": 420,
            "retryAfterMs": 2580
        })
    );

    // Distinct legacy typing/foreground codes keep their exact raw code in `detail` + Retry.
    for code in [
        "user_actively_typing",
        "recent_hid_keydown_would_misdirect",
        "foreground_user_active",
    ] {
        let reply = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "refused",
                    "code": code,
                    "frontmost": "com.apple.TextEdit",
                    "window_scope": "same_window",
                    "idle_ms": 150,
                    "retry_after_ms": 1000
                }
            }
        });
        let err = driver_error(&reply, Some("type_text"), None).unwrap();
        assert_eq!(err.code, "user_interacting");
        assert_eq!(err.detail.as_deref(), Some(code));
        assert_eq!(err.recovery_action, Some(RecoveryAction::Retry));
        assert!(
            err.evidence
                .contains(&"driver:window_scope=same_window".to_owned())
        );
    }

    // Explicit `human_yield: true` with a distinct driver `code` must preserve
    // `error.code == "human_yield"` while keeping the distinct raw code in `detail`.
    let flagged_yield = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "effect": "refused",
                "code": "foreground_window_input_active",
                "human_yield": true,
                "frontmost": "com.apple.Safari",
                "window_scope": "same_window",
                "idle_ms": 180,
                "retry_after_ms": 1500
            }
        }
    });
    let err = driver_error(&flagged_yield, Some("click"), None)
        .expect("explicit human_yield flag yields typed error");
    assert_eq!(err.code, "human_yield");
    assert_eq!(
        err.detail.as_deref(),
        Some("foreground_window_input_active")
    );
    assert_eq!(err.recovery_action, Some(RecoveryAction::Retry));
    let meta = driver_refusal_metadata(&flagged_yield).expect("yield metadata");
    assert!(meta.human_yield);
    assert_eq!(
        meta.driver_code.as_deref(),
        Some("foreground_window_input_active")
    );
    assert_eq!(meta.frontmost.as_deref(), Some("com.apple.Safari"));
    assert_eq!(meta.idle_ms, Some(180));
    assert_eq!(meta.retry_after_ms, Some(1500));
}

#[test]
fn unclassified_refusal_and_error_codes_preserve_raw_code_and_never_collapse_to_permission_denied()
{
    for raw_code in [
        "close_button_blocked",
        "settings_window_modal",
        "ax_close_failed",
    ] {
        // Explicit pre-dispatch refusal (`status: "refused"` or `effect: "refused"`):
        for payload in [
            json!({ "status": "refused", "code": raw_code }),
            json!({ "effect": "refused", "code": raw_code }),
            json!({ "status": "refused", "refusal": { "code": raw_code } }),
        ] {
            let reply = json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": payload
                }
            });
            let err = driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(err.code, "driver_refused", "{raw_code}");
            assert_ne!(err.code, "permission_denied", "{raw_code}");
            assert_eq!(err.detail.as_deref(), Some(raw_code));
            assert!(!err.effect_started);
        }

        // Read-only tool (`get_accessibility_tree`) with no `effect` cannot have committed a write:
        let read_err = driver_error(
            &json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": { "code": raw_code }
                }
            }),
            Some("get_accessibility_tree"),
            None,
        )
        .unwrap();
        assert_eq!(read_err.code, "driver_refused", "{raw_code}");
        assert_ne!(read_err.code, "permission_denied", "{raw_code}");
        assert_eq!(read_err.detail.as_deref(), Some(raw_code));
        assert!(!read_err.effect_started);

        // Write tool (`click`) with omitted `effect` keeps `downstream_failure` fail-closed
        // safety while still preserving raw `detail` (never flattening to `permission_denied`).
        let write_err = driver_error(
            &json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": { "code": raw_code }
                }
            }),
            Some("click"),
            None,
        )
        .unwrap();
        assert_eq!(write_err.code, "downstream_failure", "{raw_code}");
        assert_ne!(write_err.code, "permission_denied", "{raw_code}");
        assert!(
            write_err
                .evidence
                .contains(&format!("driver:code={raw_code}")),
            "{:?}",
            write_err.evidence
        );
    }
}

/// The pinned Windows driver's refusals (platform-windows input_refusal.rs, input/uipi.rs,
/// input/swallow_probe.rs, input/delivery.rs, terminal.rs), in the shapes it sends.
#[test]
fn pinned_windows_driver_refusals_route_honestly() {
    use crate::cua::refusal_routing::{RefusalTier, classify_refusal_tier};
    let envelope = |structured: Value| {
        json!({
            "status": "settled",
            "result": {
                "isError": true,
                "content": [{"type": "text", "text": "Driver words."}],
                "structuredContent": structured
            }
        })
    };
    // InputRefused::tool_result.
    let input_refused = |code: &str, reason: &str| {
        envelope(json!({
            "status": "refused",
            "code": code,
            "effect": "refused",
            "effect_started": false,
            "nothing_sent": true,
            "refusal": {"code": code, "reason": reason, "message": "Driver words."}
        }))
    };
    // UIPI: the integrity preflight, a token it could not read, and the background route.
    for (raw, reply) in [
        (
            "target_elevated",
            input_refused("target_elevated", "integrity_higher"),
        ),
        (
            "target_elevated",
            input_refused("target_elevated", "target_token_access_denied"),
        ),
        (
            "input_preflight_failed",
            input_refused("input_preflight_failed", "target_token_unreadable"),
        ),
        (
            "background_uipi_blocked",
            envelope(json!({
                "code": "background_uipi_blocked",
                "effect": "refused",
                "escalation": {"recommended": "foreground", "reason": "r"}
            })),
        ),
    ] {
        let err = driver_error(&reply, Some("click"), None).unwrap();
        assert_eq!(err.code, "elevated_window_restricted", "{raw}");
        assert_eq!(err.refused, Some("appNotAllowed"), "{raw}");
        assert_eq!(err.detail.as_deref(), Some(raw));
        assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser), "{raw}");
        assert!(!err.effect_started, "{raw}");
        assert_eq!(
            classify_refusal_tier(Some(raw), err.code),
            RefusalTier::HardBlock,
            "{raw}"
        );
    }
    // A background stroke interrupted part way may have landed: never "nothing sent".
    let interrupted =
        envelope(json!({"code": "background_uipi_blocked", "effect": "unverifiable"}));
    let err = driver_error(&interrupted, Some("click"), None).unwrap();
    assert_eq!(err.code, "unknown_outcome");
    assert!(err.effect_started);

    // Swallowed input: refused before injecting, Tier 1, ask the person.
    let swallowed = envelope(json!({"code": "sendinput_swallowed", "effect": "refused"}));
    let err = driver_error(&swallowed, Some("type_text"), None).unwrap();
    assert_eq!(err.code, "input_swallowed");
    assert_eq!(err.refused, Some("appNotAllowed"));
    assert_eq!(err.detail.as_deref(), Some("sendinput_swallowed"));
    assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser));
    assert!(!err.effect_started);
    assert_eq!(
        classify_refusal_tier(Some("sendinput_swallowed"), err.code),
        RefusalTier::HardBlock
    );

    // Short SendInput after some keys went in: the write chain's unverifiable effect.
    let short =
        envelope(json!({"path": "key_events", "verified": false, "effect": "unverifiable"}));
    let err = driver_error(&short, Some("type_text"), None).unwrap();
    assert_eq!(err.code, "unknown_outcome");
    assert!(err.effect_started);
    // A foreground fallback whose outcome the driver could not tell.
    let uncertain = envelope(json!({"effect": "uncertain"}));
    let err = driver_error(&uncertain, Some("click"), None).unwrap();
    assert_ne!(err.recovery_action, Some(RecoveryAction::Retry), "{err:?}");

    // Capture affinity (WDA_EXCLUDEFROMCAPTURE or WDA_MONITOR) and a minimized window.
    for reason in ["exclude_from_capture", "window_minimized"] {
        let err = driver_error(
            &input_refused("capture_excluded", reason),
            Some("get_window_state"),
            None,
        )
        .unwrap();
        assert_eq!(err.code, "capture_excluded", "{reason}");
        assert_eq!(err.refused, Some("targetRefused"));
        assert_eq!(err.recovery_action, Some(RecoveryAction::UseDifferentTool));
        assert_eq!(
            classify_refusal_tier(Some("capture_excluded"), err.code),
            RefusalTier::PassThrough
        );
    }

    // Operational Windows refusals stay Tier 2 with a typed answer.
    for (raw, expected) in [
        ("window_occluded", "unsupported"),
        ("point_outside_desktop", "invalid_argument"),
    ] {
        let err = driver_error(&input_refused(raw, "covered"), Some("click"), None).unwrap();
        assert_eq!(err.code, expected, "{raw}");
        assert_eq!(
            classify_refusal_tier(Some(raw), err.code),
            RefusalTier::PassThrough,
            "{raw}"
        );
    }
    let console = envelope(json!({
        "code": "input_delivery_unavailable",
        "effect": "refused",
        "retryable": false,
        "alternative_route": "process_or_pty"
    }));
    let err = driver_error(&console, Some("type_text"), None).unwrap();
    assert_eq!(err.code, "unsupported");
    assert_eq!(err.recovery_action, Some(RecoveryAction::UseDifferentTool));
}
/// The pinned Linux driver's refusals (goat-cu platform-linux tools/impl_.rs
/// `input_error_result`, `linux_input_error`, `hyprland_input_result`; tools/set_value.rs;
/// tools/drag.rs; wayland/portal_screenshot.rs, wayland/portal_screencast.rs), in the shapes it
/// sends, read through the intake every live reply takes (normalize_driver_effect, then
/// mark_unverified, as CuaDriver::call_envelope does).
#[test]
fn pinned_linux_driver_refusals_route_honestly() {
    use crate::cua::driver_outcome::{mark_unverified, normalize_driver_effect};
    use crate::cua::refusal_routing::{RefusalTier, classify_refusal_tier};
    let intake = |tool: &str, text: &str, structured: Option<Value>| {
        let mut result = json!({
            "isError": true,
            "content": [{"type": "text", "text": text}],
        });
        if let Some(mut structured) = structured {
            normalize_driver_effect(&mut structured);
            result["structuredContent"] = structured;
        }
        mark_unverified(
            Some(tool),
            json!({"status": "settled", "result": result}),
            Some(&json!({})),
        )
    };
    let tier = |reply: &Value, err: &ScreenRunError| {
        classify_refusal_tier(driver_refusal_code(reply), err.code)
    };

    // effect "none" where the driver refused before any input: nothing sent, never a possibly
    // committed downstream failure.
    for (tool, structured, code) in [
        (
            "type_text",
            json!({"code": "foreground_unavailable", "effect": "none",
                       "detail": "foreground_unavailable: control character U+0008 cannot be typed; nothing was typed"}),
            "unavailable",
        ),
        (
            "click",
            json!({"code": "element_bounds_unavailable", "effect": "none", "element_index": 4}),
            "driver_refused",
        ),
        (
            "click",
            json!({"code": "stale_element_token", "effect": "none"}),
            "stale_reference",
        ),
    ] {
        let reply = intake(tool, "Driver words.", Some(structured));
        let err = driver_error(&reply, Some(tool), None).unwrap();
        assert_eq!(err.code, code, "{reply}");
        assert!(!err.effect_started, "{reply}");
        assert!(
            !driver_outcome_safety(Some(tool), &reply, None).possible_commit,
            "{reply}"
        );
    }
    // effect "none" after input may have left: unverifiable, never "nothing sent".
    for (tool, structured) in [
        // spawn_blocking_bounded: the worker may already have sent keys.
        (
            "type_text",
            json!({"code": "foreground_timeout", "effect": "none"}),
        ),
        // The combo was clicked open (and maybe Escape sent) before the option was missing.
        (
            "set_value",
            json!({"code": "option_not_found", "effect": "none"}),
        ),
        (
            "click",
            json!({"code": "background_pointer_failed", "effect": "none", "path": "mpx_pointer"}),
        ),
        (
            "hotkey",
            json!({"code": "close_window_failed", "effect": "none"}),
        ),
    ] {
        let reply = intake(tool, "Driver words.", Some(structured));
        let err = driver_error(&reply, Some(tool), None).unwrap();
        assert_eq!(err.code, "unknown_outcome", "{reply}");
        assert!(err.effect_started, "{reply}");
    }

    // Hyprland refusals the driver wraps in background/foreground_unavailable.
    let wrapped = |code: &str, reason: &str, extra: Value| {
        let mut structured = json!({
            "ok": false, "code": code, "reason": reason, "detail": "compositor words",
            "effect": "refused", "route": "synthetic_events", "verified": false,
        });
        if let (Some(map), Value::Object(extra)) = (structured.as_object_mut(), extra) {
            map.extend(extra);
        }
        intake(
            "click",
            &format!("{code} ({reason}): compositor words"),
            Some(structured),
        )
    };
    // A locked session (explain_session_unavailable): Tier 1, ask the person.
    for reply in [
        wrapped(
            "background_unavailable",
            "session_unavailable",
            json!({"unavailable": "session_locked", "session_locked": true}),
        ),
        wrapped(
            "foreground_unavailable",
            "foreground_session_unavailable",
            json!({"unavailable": "session_locked"}),
        ),
    ] {
        let err = driver_error(&reply, Some("click"), None).unwrap();
        assert_eq!(err.code, "screen_locked", "{reply}");
        assert_eq!(err.refused, Some("screenLocked"));
        assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser));
        assert!(!err.effect_started);
        assert_eq!(tier(&reply, &err), RefusalTier::HardBlock, "{reply}");
    }
    // The compositor waits for the person's approval (the driver's own tier: security), even
    // when the driver suggests another route.
    for reason in ["permission_required", "pending_operator_approval"] {
        let reply = wrapped(
            "background_unavailable",
            reason,
            json!({"challenge": "c", "recovery_action": "use_different_tool"}),
        );
        let err = driver_error(&reply, Some("click"), None).unwrap();
        assert_eq!(err.code, "permission_required", "{reason}");
        assert_eq!(err.refused, Some("permissionsPending"));
        assert_eq!(err.detail.as_deref(), Some(reason));
        assert_eq!(
            err.recovery_action,
            Some(RecoveryAction::AskUser),
            "{reason}"
        );
        assert_eq!(tier(&reply, &err), RefusalTier::HardBlock, "{reason}");
    }
    // Operational Hyprland refusals: Tier 2 with their own answer.
    for (reason, extra, code, refused, recovery) in [
        (
            "lane_busy",
            json!({}),
            "unavailable",
            "busy",
            RecoveryAction::Retry,
        ),
        (
            "primary_target_busy",
            json!({}),
            "unavailable",
            "busy",
            RecoveryAction::Retry,
        ),
        (
            "plugin_shutdown",
            json!({}),
            "unavailable",
            "helperUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        (
            "desktop_changed",
            json!({}),
            "stale_reference",
            "staleElement",
            RecoveryAction::UseDifferentTool,
        ),
        (
            "stale_target",
            json!({}),
            "stale_reference",
            "staleElement",
            RecoveryAction::UseDifferentTool,
        ),
        (
            "client_xwayland",
            json!({"hint": "h"}),
            "unsupported",
            "backgroundUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        (
            "session_unavailable",
            json!({"unavailable": "compositor_dpms_off", "display_asleep": true}),
            "unsupported",
            "backgroundUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
    ] {
        let reply = wrapped("background_unavailable", reason, extra);
        let err = driver_error(&reply, Some("click"), None).unwrap();
        assert_eq!(err.code, code, "{reason}");
        assert_eq!(err.refused, Some(refused), "{reason}");
        assert_eq!(err.recovery_action, Some(recovery), "{reason}");
        assert!(!err.effect_started, "{reason}");
        assert_eq!(tier(&reply, &err), RefusalTier::PassThrough, "{reason}");
    }
    // Keys the compositor acknowledged before an interruption stay partial.
    let partial = intake(
        "type_text",
        "background_unavailable (text_interrupted): lane lost",
        Some(json!({
            "ok": false, "code": "background_unavailable", "reason": "text_interrupted",
            "effect": "partial", "delivery": {"mode": "background", "delivered_count": 3}
        })),
    );
    let err = driver_error(&partial, Some("type_text"), None).unwrap();
    assert!(err.effect_started, "{partial}");
    assert_ne!(err.recovery_action, Some(RecoveryAction::Retry));
    // A locked session wrapped around keys that already landed is not "nothing sent" either.
    let locked_partial = intake(
        "type_text",
        "background_unavailable (session_unavailable)",
        Some(json!({
            "ok": false, "code": "background_unavailable", "reason": "session_unavailable",
            "unavailable": "session_locked", "effect": "partial",
            "delivery": {"mode": "background", "delivered_count": 1}
        })),
    );
    let err = driver_error(&locked_partial, Some("type_text"), None).unwrap();
    assert!(err.effect_started, "{locked_partial}");

    // /dev/uinput: as the cause of a background refusal, and as its own code.
    let cause = intake(
        "press_key",
        "Background delivery is not available",
        Some(json!({
            "code": "background_unavailable", "cause": "uinput_unavailable",
            "detail": "Linux uinput device unavailable: Permission denied", "effect": "refused",
            "escalation": {"recommended": "foreground", "reason": "r"}
        })),
    );
    let err = driver_error(&cause, Some("press_key"), None).unwrap();
    assert_eq!(err.code, "unsupported");
    assert_eq!(err.detail.as_deref(), Some("uinput_unavailable"));
    assert_eq!(driver_refusal_code(&cause), Some("uinput_unavailable"));
    assert_eq!(tier(&cause, &err), RefusalTier::PassThrough);
    let own = intake(
        "click",
        "Linux uinput device unavailable: disabled on KDE Plasma X11",
        Some(json!({"code": "uinput_unavailable"})),
    );
    let err = driver_error(&own, Some("click"), None).unwrap();
    assert_eq!(err.code, "unsupported", "{own}");
    assert!(!err.effect_started);
    assert_eq!(err.recovery_action, Some(RecoveryAction::UseDifferentTool));

    // Linux-only refusals before any input.
    for (tool, code, expected) in [
        ("press_key", "popup_keyboard_grab", "unsupported"),
        ("hotkey", "wm_chord_unavailable", "unsupported"),
        ("drag", "modified_pointer_unavailable", "unsupported"),
        ("click", "target_occluded", "unsupported"),
        ("click", "stale_observation", "stale_reference"),
    ] {
        let reply = intake(
            tool,
            "Driver words.",
            Some(json!({"code": code, "effect": "refused", "verified": false})),
        );
        let err = driver_error(&reply, Some(tool), None).unwrap();
        assert_eq!(err.code, expected, "{code}");
        assert_eq!(err.detail.as_deref(), Some(code), "{code}");
        assert!(!err.effect_started, "{code}");
        assert_eq!(tier(&reply, &err), RefusalTier::PassThrough, "{code}");
    }

    // Desktop portal denials carry words only: Tier 1 consent, ask the person.
    for text in [
        "get_window_state: xdg-desktop-portal Screenshot denied: Cancelled. Grant screenshot permission for this process in the desktop's privacy settings and retry.",
        "xdg-desktop-portal Screenshot not granted: the portal ended the request without a screenshot and gave no reason.",
        "portal ScreenCast start was refused (consent denied or dialog dismissed): Cancelled",
        "portal ScreenCast consent was not granted within 60s",
    ] {
        let reply = intake("get_window_state", text, None);
        let err = driver_error(&reply, Some("get_window_state"), None).unwrap();
        assert_eq!(err.code, "portal_consent_required", "{text}");
        assert_eq!(err.refused, Some("permissionsNotGranted"));
        assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser));
        assert_eq!(tier(&reply, &err), RefusalTier::HardBlock, "{text}");
    }
    // Other portal failures (not running, unresponsive) are not a consent question.
    let unreachable = intake(
        "get_window_state",
        "portal ScreenCast proxy unreachable: ServiceUnknown. Install xdg-desktop-portal-gnome.",
        None,
    );
    let err = driver_error(&unreachable, Some("get_window_state"), None).unwrap();
    assert_ne!(err.code, "portal_consent_required");
}

#[test]
fn only_effect_none_proven_before_input_reads_as_refused() {
    use crate::cua::driver_outcome::normalize_driver_effect;
    let normalized = |mut value: Value| {
        normalize_driver_effect(&mut value);
        value
    };
    let refused = normalized(json!({"code": "foreground_unavailable", "effect": "none"}));
    assert_eq!(refused["effect"], "refused");
    assert_eq!(refused["driver_effect"], "none");
    let nested = normalized(json!({"refusal": {"code": "stale_element_token"}, "effect": "none"}));
    assert_eq!(nested["effect"], "refused");
    for code in [json!("foreground_timeout"), json!("x"), Value::Null] {
        let value = normalized(json!({"code": code, "effect": "none"}));
        assert_eq!(value["effect"], "unverifiable", "{code}");
    }
    // Another window in front proves no activation.
    let elsewhere = json!({"landed_on_target": true, "target_hwnd": "0x2", "now_fg_hwnd": "0x3"});
    assert_eq!(normalized(elsewhere.clone()), elsewhere);
    // Contract effects are untouched.
    for effect in ["refused", "partial", "confirmed", "unverifiable"] {
        let value = normalized(json!({"code": "foreground_unavailable", "effect": effect}));
        assert_eq!(value["effect"], effect);
        assert!(value.get("driver_effect").is_none());
    }
}

#[test]
fn save_panel_restricted_keeps_the_drivers_sub_reason_as_its_detail() {
    // Live field retro 20261211.1: the driver names the panel rule that fired; the host kept only
    // the code and the agent abandoned a panel it could have used with another name.
    for payload in [
        json!({"status":"refused","effect":"refused","refusal":{"code":"save_panel_restricted","reason":"dotfile_or_traversal","message":"Driver words."}}),
        json!({"effect":"refused","code":"save_panel_restricted","detail":"dotfile_or_traversal"}),
    ] {
        let reply = json!({"result":{"isError":true,"structuredContent":payload}});
        let error = driver_error(&reply, Some("type_text"), None).unwrap();
        assert_eq!(error.code, "save_panel_restricted", "{reply}");
        assert_eq!(error.refused, Some("targetRefused"));
        assert_eq!(
            error.detail.as_deref(),
            Some("dotfile_or_traversal"),
            "{reply}"
        );
        assert!(error.next_step.contains("'..'"), "{}", error.next_step);
        assert!(!error.effect_started);
    }
    // Without a usable sub-reason the detail stays the code.
    for payload in [
        json!({"effect":"refused","code":"save_panel_restricted"}),
        json!({"effect":"refused","refusal":{"code":"save_panel_restricted","reason":"Hidden file ~/.zshrc"}}),
    ] {
        let reply = json!({"result":{"isError":true,"structuredContent":payload}});
        let error = driver_error(&reply, Some("type_text"), None).unwrap();
        assert_eq!(
            error.detail.as_deref(),
            Some("save_panel_restricted"),
            "{reply}"
        );
    }
}

#[test]
fn driver_boundary_refusals_map_cleanly_to_host_codes_and_tiers() {
    use crate::cua::refusal_routing::{RecoveryAction, RefusalTier, classify_refusal_tier};

    let cases = [
        (
            "window_stack_occluded",
            "unsupported",
            Some("backgroundUnavailable"),
            RefusalTier::PassThrough,
        ),
        (
            "stage_manager_thumbnail",
            "unsupported",
            Some("backgroundUnavailable"),
            RefusalTier::PassThrough,
        ),
        (
            "security_prompt_active",
            "security_prompt",
            Some("appNotAllowed"),
            RefusalTier::HardBlock,
        ),
        (
            "password_field_protected",
            "private",
            Some("privateMode"),
            RefusalTier::HardBlock,
        ),
    ];
    for (driver_code, expected_host_code, expected_refused, expected_tier) in cases {
        let reply = json!({
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "refused",
                    "code": driver_code,
                    "message": "Driver refused before dispatch."
                }
            }
        });
        let err = driver_error(&reply, Some("click"), None).expect(driver_code);
        assert_eq!(err.code, expected_host_code, "{driver_code}");
        assert_eq!(err.refused, expected_refused, "{driver_code}");
        assert!(!err.effect_started, "{driver_code}");
        assert_eq!(
            classify_refusal_tier(Some(driver_code), err.code),
            expected_tier,
            "{driver_code}"
        );
        if expected_tier == RefusalTier::HardBlock {
            assert_eq!(
                err.recovery_action.unwrap_or_else(|| {
                    crate::cua::refusal_routing::recovery_action_for_refusal_code(Some(driver_code))
                }),
                RecoveryAction::AskUser,
                "{driver_code}"
            );
        }
    }
}

#[test]
fn computer_denylist_refused_418_envelope_is_tier1_hard_block() {
    use crate::cua::engine::test_can_pass_through_refusal;
    use crate::cua::refusal_routing::{RefusalTier, classify_refusal_tier};

    // Exact #418 envelope: isError: true, no `effect` field, effect_started: false, dispatched: false.
    let reply = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "content": [{"type": "text", "text": "Refused by computer denylist rule 1password"}],
            "structuredContent": {
                "code": "computer_denylist_refused",
                "operation": "click",
                "matched_rule": "1password",
                "effect_started": false,
                "dispatched": false
            }
        }
    });
    let safety = driver_outcome_safety(Some("click"), &reply, Some(&json!({})));
    assert!(
        !safety.possible_commit,
        "denylist refusal must not mark possible_commit"
    );
    let err = driver_error(&reply, Some("click"), Some(&json!({}))).expect("typed error");
    assert_eq!(err.code, "app_excluded");
    assert_eq!(err.refused, Some("appNotAllowed"));
    assert_eq!(err.detail.as_deref(), Some("computer_denylist_refused"));
    assert_eq!(err.recovery_action, Some(RecoveryAction::AskUser));
    assert!(!err.effect_started);
    assert_eq!(
        classify_refusal_tier(driver_refusal_code(&reply), err.code),
        RefusalTier::HardBlock
    );
    assert!(
        !test_can_pass_through_refusal("click", &reply, &json!({}), &err),
        "Tier 1 denylist refusal must never pass through"
    );

    // hard_denied_app routes identically.
    let hard_denied = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "code": "hard_denied_app",
                "effect": "refused"
            }
        }
    });
    let hd_err = driver_error(&hard_denied, Some("click"), None).expect("hard_denied_app");
    assert_eq!(hd_err.code, "app_excluded");
    assert_eq!(hd_err.refused, Some("appNotAllowed"));
    assert_eq!(hd_err.detail.as_deref(), Some("hard_denied_app"));
    assert_eq!(hd_err.recovery_action, Some(RecoveryAction::AskUser));
    assert!(!hd_err.effect_started);
    assert!(!test_can_pass_through_refusal(
        "click",
        &hard_denied,
        &json!({}),
        &hd_err
    ));
}

#[test]
fn hyprland_plugin_abi_mismatch_normalizes_detail_and_remediates() {
    use crate::cua::engine::test_can_pass_through_refusal;
    use crate::cua::refusal_routing::{RefusalTier, SafeRefusalCode, classify_refusal_tier};

    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "direct_hyphen_no_effect",
            "click",
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "content": [{"type": "text", "text": "Hyprland plugin ABI mismatch"}],
                    "structuredContent": {
                        "code": "linux-hyprland-plugin-abi"
                    }
                }
            }),
        ),
        (
            "direct_underscore_refused",
            "click",
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "code": "linux_hyprland_plugin_abi",
                        "effect": "refused"
                    }
                }
            }),
        ),
        (
            "wrapped_background_unavailable",
            "click",
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "code": "background_unavailable",
                        "reason": "linux-hyprland-plugin-abi",
                        "effect": "refused"
                    }
                }
            }),
        ),
        (
            "prose_only_read_tool",
            "get_window_state",
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "content": [{"type": "text", "text": "failed to load Hyprland plugin: undefined symbol CWindow::getPID (linux-hyprland-plugin-abi)"}]
                }
            }),
        ),
    ];

    for (label, tool, reply) in cases {
        let err = driver_error(&reply, Some(tool), None).expect(label);
        assert_eq!(err.code, "unsupported", "{label}");
        assert_eq!(err.refused, Some("backgroundUnavailable"), "{label}");
        assert_eq!(
            err.detail.as_deref(),
            Some("linux_hyprland_plugin_abi"),
            "{label}"
        );
        assert!(
            SafeRefusalCode::parse(err.detail.as_deref().unwrap()).is_some(),
            "{label}: detail must be a valid SafeRefusalCode"
        );
        assert_eq!(
            err.recovery_action,
            Some(RecoveryAction::UseDifferentTool),
            "{label}"
        );
        assert!(!err.effect_started, "{label}");
        assert!(
            err.next_step.contains("0.57")
                && err.next_step.contains("window->backend().pid()")
                && err.next_step.contains("bringToFront"),
            "{label}: expected rebuild + AT-SPI/bringToFront remediation, got: {}",
            err.next_step
        );
        assert_eq!(
            classify_refusal_tier(
                driver_refusal_code(&reply).or(err.detail.as_deref()),
                err.code
            ),
            RefusalTier::PassThrough,
            "{label}"
        );
        if tool == "click" {
            assert!(
                test_can_pass_through_refusal(tool, &reply, &json!({}), &err),
                "{label}: live input refusal must actually pass through as Tier 2 RefusedResult"
            );
        }
    }

    // Prose containing CWindow::getPID on a write tool WITHOUT pre-dispatch proof stays fail-closed.
    let risky_write = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "content": [{"type": "text", "text": "undefined symbol CWindow::getPID"}]
        }
    });
    assert!(driver_outcome_safety(Some("click"), &risky_write, None).possible_commit);
    let risky_err = driver_error(&risky_write, Some("click"), None).unwrap();
    assert_eq!(risky_err.code, "downstream_failure");

    // Typed Tier 1 permission_denied whose prose quotes CWindow::getPID MUST NEVER be hijacked into
    // Tier 2 linux_hyprland_plugin_abi.
    let hijacked_perm = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "content": [{"type": "text", "text": "Window 'CWindow::getPID notes' permission denied"}],
            "structuredContent": {
                "code": "permission_denied"
            }
        }
    });
    let perm_err = driver_error(&hijacked_perm, Some("click"), None).expect("permission_denied");
    assert_eq!(perm_err.code, "permission_denied");
    assert_ne!(
        perm_err.detail.as_deref(),
        Some("linux_hyprland_plugin_abi")
    );
    assert!(
        !test_can_pass_through_refusal("click", &hijacked_perm, &json!({}), &perm_err),
        "Tier 1 permission_denied must stay hard-blocked even if prose mentions CWindow::getPID"
    );
}

#[test]
fn input_cancelled_and_inter_field_fresh_view_blocked_route_correctly() {
    use crate::cua::engine::test_can_pass_through_refusal;
    use crate::cua::refusal_routing::{RefusalTier, classify_refusal_tier};

    // #417 input_cancelled: Tier 1 HardBlock alongside aborted_by_user.
    for structured in [
        json!({"code": "input_cancelled", "effect": "refused"}),
        json!({"code": "input_cancelled"}),
    ] {
        let reply = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": structured
            }
        });
        assert!(!driver_outcome_safety(Some("type_text"), &reply, None).possible_commit);
        let err = driver_error(&reply, Some("type_text"), None).unwrap();
        assert_eq!(err.code, "stopped_by_person");
        assert_eq!(err.refused, Some("userStoppedSession"));
        assert_eq!(err.recovery_action, Some(RecoveryAction::Stop));
        assert!(!err.effect_started);
        assert_eq!(
            classify_refusal_tier(driver_refusal_code(&reply), err.code),
            RefusalTier::HardBlock
        );
        assert!(!test_can_pass_through_refusal(
            "type_text",
            &reply,
            &json!({}),
            &err
        ));
    }

    // #418 inter_field_fresh_view_blocked: Tier 2 stale_reference, !possible_commit.
    for structured in [
        json!({"code": "inter_field_fresh_view_blocked", "effect": "refused"}),
        json!({"code": "inter_field_fresh_view_blocked"}),
    ] {
        let reply = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": structured
            }
        });
        assert!(!driver_outcome_safety(Some("type_text"), &reply, None).possible_commit);
        let err = driver_error(&reply, Some("type_text"), None).unwrap();
        assert_eq!(err.code, "stale_reference");
        assert_eq!(err.refused, Some("staleElement"));
        assert_eq!(
            err.detail.as_deref(),
            Some("inter_field_fresh_view_blocked")
        );
        assert!(!err.effect_started);
        assert_eq!(
            classify_refusal_tier(driver_refusal_code(&reply), err.code),
            RefusalTier::PassThrough
        );
        assert!(test_can_pass_through_refusal(
            "type_text",
            &reply,
            &json!({}),
            &err
        ));
    }
}

#[test]
fn input_safety_code_and_refusal_detail_preserve_input_cancelled_and_denylist() {
    use crate::cua::driver::input_safety_code;
    use crate::cua::driver_outcome::refusal_detail;

    // input_cancelled has priority 4 (same as aborted_by_user), beating screen_locked & privacy.
    assert_eq!(
        input_safety_code([Some("computer_denylist_refused"), Some("input_cancelled")]),
        Some("input_cancelled")
    );
    assert_eq!(
        input_safety_code([Some("screen_locked"), Some("input_cancelled")]),
        Some("input_cancelled")
    );
    assert_eq!(
        input_safety_code([Some("computer_denylist_refused")]),
        Some("computer_denylist_refused")
    );
    assert_eq!(
        input_safety_code([Some("hard_denied_app")]),
        Some("hard_denied_app")
    );
    // Permission denied (priority 2) still beats denylist privacy (priority 1).
    assert_eq!(
        input_safety_code([
            Some("computer_denylist_refused"),
            Some("accessibility_denied")
        ]),
        Some("accessibility_denied")
    );

    for code in [
        "input_cancelled",
        "computer_denylist_refused",
        "hard_denied_app",
        "inter_field_fresh_view_blocked",
        "linux-hyprland-plugin-abi",
        "linux_hyprland_plugin_abi",
    ] {
        assert_eq!(
            refusal_detail(Some(&Value::String(code.to_owned()))),
            Some(code),
            "{code} must be preserved by refusal_detail"
        );
    }
}
