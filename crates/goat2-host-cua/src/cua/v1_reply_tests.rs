use super::action_outcome::{RetryClass, WriteStatus};
use super::driver_outcome::{
    driver_outcome_safety, driver_refused, driver_screen_locked, mark_unverified,
};
use serde_json::{Value, json};

fn answer(fields: Value) -> Value {
    json!({"result": {"isError": true, "structuredContent": fields}})
}
fn safety(tool: &str, reply: &Value) -> super::action_outcome::ActionOutcomeSafety {
    driver_outcome_safety(Some(tool), reply, None)
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:33 a result's lock effect survives a simultaneous RPC rejection
#[test]
fn lock_effect_survives_rpc_rejection() {
    for effect in ["unknown", "committed", "unverifiable"] {
        let reply = json!({"error":{"code":-32602},"result":{"isError":true,"structuredContent":{"code":"screen_locked","effect":effect}}});
        assert!(safety("click", &reply).possible_commit);
        assert!(!driver_refused(Some("click"), &reply, None));
    }
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:44 a stop reason retains a screen lock's possible input effect
#[test]
fn stop_retains_lock_effect() {
    for effect in ["unknown", "committed", "unverifiable"] {
        let out = safety(
            "click",
            &answer(
                json!({"code":"screen_locked","refusal":{"code":"stopped_by_person"},"effect":effect}),
            ),
        );
        assert!(out.possible_commit);
        assert_eq!(out.retry_class, RetryClass::Never);
        assert_eq!(out.code, "write_indeterminate");
    }
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:62 does not interpret a successful read's terminal-looking data as input
#[test]
fn successful_read_terminal_data() {
    let reply = json!({"status":"settled","result":{"isError":false,"structuredContent":{"code":"stopped_by_person","safety":{"possibleCommit":true}}}});
    let out = safety("list_apps", &reply);
    assert!(!out.possible_commit);
    assert_eq!(out.code, "read_completed");
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:74 a successful read with screen-lock-looking data remains a completed read
#[test]
fn successful_read_lock_data() {
    let reply = json!({"status":"settled","result":{"isError":false,"structuredContent":{"code":"screen_locked","effect":"unknown"}}});
    let out = safety("list_apps", &reply);
    assert!(!out.possible_commit);
    assert_eq!(out.write_status, WriteStatus::NotApplicable);
    assert_eq!(out.code, "read_completed");
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:185 GOAT's not-started gate overrides unknown driver metadata for reads and writes
#[test]
fn not_started_overrides_unknown() {
    for (tool, status) in [
        ("click", WriteStatus::NotStarted),
        ("get_window_state", WriteStatus::NotApplicable),
    ] {
        let out = safety(
            tool,
            &json!({"status":"not_started","result":{"structuredContent":{"effect":"unknown"}}}),
        );
        assert!(!out.possible_commit);
        assert_eq!(out.write_status, status);
    }
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:204 only JSON-RPC protocol rejections ran nothing; a request timeout or internal error may have acted
#[test]
fn rpc_rejections_and_uncertain_errors() {
    for code in [-32700, -32600, -32601, -32602] {
        let out = safety("click", &json!({"error":{"code":code,"message":"x"}}));
        assert!(!out.possible_commit);
        assert_eq!(out.retry_class, RetryClass::FixInput);
    }
    for code in [-32800, -32603, -32000] {
        let out = safety("click", &json!({"error":{"code":code,"message":"x"}}));
        assert!(out.possible_commit);
        assert_eq!(out.retry_class, RetryClass::Never);
    }
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:243 GOAT's own refusal relayed back is classified by its detail, never as may-have-acted
#[test]
fn goat_refusal_details() {
    for (detail, retry) in [
        ("target_busy", RetryClass::NewKey),
        ("token_first", RetryClass::FixInput),
        ("capture_hide_unconfirmed", RetryClass::SameKey),
        ("stopped", RetryClass::Never),
    ] {
        let out = safety(
            "click",
            &answer(json!({"refused":"targetRefused","detail":detail})),
        );
        assert!(!out.possible_commit);
        assert_eq!(out.retry_class, retry);
    }
    let out = safety(
        "click",
        &json!({"status":"not_started","result":{"isError":true,"structuredContent":{"refused":"targetRefused","detail":"app_busy"}}}),
    );
    assert!(!out.possible_commit);
    assert_eq!(out.retry_class, RetryClass::NewKey);
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:266 an explicit effect outranks a refused status, and a code that can follow mouse-down is no refusal
#[test]
fn explicit_effect_outranks_refusal() {
    assert!(
        safety(
            "click",
            &answer(json!({"effect":"unverifiable","status":"refused"}))
        )
        .possible_commit
    );
    assert!(safety("click", &answer(json!({"code":"foreground_unavailable"}))).possible_commit);
    assert!(
        !safety(
            "click",
            &answer(json!({"status":"refused","refusal":{"code":"stale_element_token"}}))
        )
        .possible_commit
    );
    for effect in ["suspected_noop", "no_drop", "not_applied"] {
        let out = safety("click", &answer(json!({"effect":effect})));
        assert!(out.possible_commit);
        assert_eq!(out.retry_class, RetryClass::Never);
    }
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:279 the driver's word that nothing went out and GOAT's tree-diff verification classify as said
#[test]
fn dispatch_and_verification_evidence() {
    assert!(!safety("click", &answer(json!({"code":"stale_geometry"}))).possible_commit);
    for fields in [
        json!({"code":"delivery_failed","dispatched":false}),
        json!({"code":"delivery_failed","delivered":false}),
        json!({"code":"delivery_failed","activated":false,"request_accepted":false}),
    ] {
        let out = safety("click", &answer(fields));
        assert!(!out.possible_commit);
        assert_eq!(out.write_status, WriteStatus::NotStarted);
    }
    assert!(
        !safety(
            "click",
            &json!({"result":{"isError":false,"structuredContent":{"dispatched":false}}})
        )
        .possible_commit
    );
    assert!(
        safety(
            "click",
            &answer(json!({"code":"delivery_failed","activated":false}))
        )
        .possible_commit
    );
    assert_eq!(safety("click", &json!({"result":{"isError":false,"structuredContent":{"effect":"confirmed","verified_by":"goat_ax_diff","ax_changed":true}}})).write_status, WriteStatus::Committed);
    assert_eq!(safety("click", &json!({"result":{"isError":false,"structuredContent":{"effect":"unverifiable","ax_changed":false}}})).write_status, WriteStatus::MayHaveApplied);
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:448 only a typed screen-locked refusal pauses the session
#[test]
fn only_typed_screen_lock() {
    assert!(driver_screen_locked(&answer(
        json!({"code":"screen_locked","effect":"refused"})
    )));
    assert!(driver_screen_locked(&answer(
        json!({"refusal":{"code":"screen_locked"}})
    )));
    assert!(!driver_screen_locked(&answer(
        json!({"code":"screen_locked","effect":"applied"})
    )));
    assert!(!driver_screen_locked(&answer(json!({"code":"other"}))));
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:409 system and list failures are reads; open, click and close may have acted
#[test]
fn menu_extras_operation_controls_read_only() {
    let reply = answer(json!({"code":"tool_call_failed"}));
    for operation in ["system", "list"] {
        let out = driver_outcome_safety(
            Some("menu_bar_extras"),
            &reply,
            Some(&json!({"operation":operation})),
        );
        assert!(!out.possible_commit);
        assert_eq!(out.write_status, WriteStatus::NotApplicable);
    }
    for args in [
        json!({"operation":"open"}),
        json!({"operation":"click"}),
        json!({"operation":"close"}),
        json!({}),
    ] {
        assert!(
            driver_outcome_safety(Some("menu_bar_extras"), &reply, Some(&args)).possible_commit
        );
    }
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:431 a write's earlier possibleCommit survives a code that reads as a refusal; a read's does not
#[test]
fn prior_commit_refusal() {
    let marked = answer(json!({"code":"unknown_tool","safety":{"possibleCommit":true}}));
    let fresh = answer(json!({"code":"unknown_tool"}));
    assert!(!driver_refused(Some("select_text"), &marked, None));
    assert!(driver_refused(Some("select_text"), &fresh, None));
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:459 retains terminal safety when an RPC error and result carry different details
#[test]
fn terminal_safety_across_envelopes() {
    let reply = json!({"status":"unknown_outcome","error":{"code":-32000,"data":{"code":"other"}},"result":{"isError":true,"structuredContent":{"code":"stopped_by_person","safety":{"retryClass":"never","possibleCommit":true}}}});
    let out = safety("list_apps", &reply);
    assert_eq!(out.retry_class, RetryClass::Never);
    assert!(out.possible_commit);
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:475 desktop lease refusals require observing again
#[test]
fn desktop_lease_refusal_requires_reobserve() {
    for code in ["desktop_busy", "desktop_lease_unavailable"] {
        let out = safety(
            "click",
            &answer(
                json!({"effect":"refused","status":"refused","code":code,"refusal":{"code":code,"message":"busy"}}),
            ),
        );
        assert!(!out.possible_commit);
        assert_eq!(out.retry_class, RetryClass::NewKey);
        assert_eq!(out.code, "write_refused_reobserve");
    }
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:494 classifies expanded pre-dispatch refusal codes and downgrades unconfirmed focus
#[test]
fn expanded_refusals_and_unconfirmed_focus() {
    for (code, retry) in [
        ("titlebar_would_raise_window", RetryClass::FixInput),
        ("secure_input_active", RetryClass::Never),
        ("secure_field", RetryClass::Never),
        ("sheet_or_modal_on_target_window", RetryClass::FixInput),
        ("user_actively_typing", RetryClass::NewKey),
        ("recent_hid_keydown_would_misdirect", RetryClass::NewKey),
        ("identity_not_unique", RetryClass::NewKey),
        ("lock_timeout", RetryClass::SameKey),
    ] {
        let reply = answer(json!({"code":code}));
        let out = safety("click", &reply);
        assert!(!out.possible_commit);
        assert_eq!(out.retry_class, retry, "{code}");
        assert!(driver_refused(Some("click"), &reply, None));
    }
    let out = safety("click", &answer(json!({"code":"unknown_driver_fault"})));
    assert!(out.possible_commit);
    assert_eq!(out.retry_class, RetryClass::Never);
    assert_eq!(out.code, "write_indeterminate");
    let out = safety(
        "click",
        &json!({"result":{"isError":false,"structuredContent":{"effect":"confirmed","focus_confirmed":false}}}),
    );
    assert!(out.possible_commit);
    assert_eq!(out.write_status, WriteStatus::MayHaveApplied);
    assert_eq!(out.code, "write_indeterminate");
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:352 a window that only shows the word is no stall
#[test]
fn capture_stall_word_in_window_is_not_a_stall() {
    let shown = "- [4] AXStaticText \"capture_backend_stalled\"";
    let line = json!({"result":{"content":[{"type":"text","text":shown}],"structuredContent":{"tree_markdown":shown}}}).to_string();
    assert!(!super::driver_outcome::capture_stalled(&line));
    let line = json!({"result":{"isError":true,"content":[{"type":"text","text":"AX error near capture_backend_stalled"}]}}).to_string();
    assert!(!super::driver_outcome::capture_stalled(&line));
}

// v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts:367 the driver's stall message or code is a stall
#[test]
fn capture_stall_driver_message_or_code() {
    let stall = "capture_backend_stalled: 2 earlier native captures never completed, so native capture is off for this driver process; restart the driver";
    for line in [
        json!({"result":{"isError":true,"content":[{"type":"text","text":stall}]}}),
        json!({"result":{"isError":true,"content":[],"structuredContent":{"code":"px_capture_unavailable","reason":stall}}}),
        json!({"error":{"code":-32000,"message":stall}}),
    ] {
        assert!(super::driver_outcome::capture_stalled(&line.to_string()));
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:162 terminal reply classifiers agree across the generated envelope matrix
#[test]
fn terminal_envelope_matrix() {
    use super::desktop::driver_replies::driver_error;
    use super::driver_outcome::driver_reply_evidence;
    let mut count = 0;
    for placement in ["result", "error", "data"] {
        for code in ["screen_locked", "stopped_by_person"] {
            for nested in [false, true] {
                for effect in [
                    None,
                    Some("refused"),
                    Some("unknown"),
                    Some("committed"),
                    Some("unverifiable"),
                ] {
                    for status in ["settled", "not_started", "unknown_outcome"] {
                        for is_error in [false, true] {
                            for rpc in [false, true] {
                                for tool in ["click", "list_windows"] {
                                    for marked in [false, true] {
                                        let mut fields = json!({});
                                        if nested {
                                            fields["refusal"] = json!({"code":code});
                                        } else {
                                            fields["code"] = json!(code);
                                        }
                                        if let Some(effect) = effect {
                                            fields["effect"] = json!(effect);
                                        }
                                        if marked {
                                            fields["safety"] = json!({"possibleCommit":true});
                                        }
                                        let mut reply = json!({"status":status,"result":{"isError":is_error,"structuredContent":if placement == "result" { fields.clone() } else { json!({}) }}});
                                        if placement == "error" {
                                            let mut error = fields.clone();
                                            if rpc {
                                                error["data"] = json!({"code":-32602});
                                            }
                                            reply["error"] = error;
                                        } else if placement == "data" {
                                            reply["error"] = json!({"code":if rpc {-32602} else {-32000},"data":fields});
                                        } else if rpc {
                                            reply["error"] = json!({"code":-32602});
                                        }
                                        let evidence =
                                            driver_reply_evidence(Some(tool), &reply, None);
                                        let classified = driver_error(&reply, Some(tool), None);
                                        let out = safety(tool, &reply);
                                        let label = format!(
                                            "{placement} {code} {nested} {effect:?} {status} {is_error} {rpc} {tool} {marked}"
                                        );
                                        assert_eq!(
                                            classified.as_ref().is_some_and(|e| e.effect_started),
                                            out.possible_commit,
                                            "{label}"
                                        );
                                        if let Some(terminal) = evidence.terminal {
                                            assert_eq!(
                                                classified.as_ref().map(|e| e.code),
                                                Some(terminal.code()),
                                                "{label}"
                                            );
                                            assert_eq!(
                                                out.retry_class,
                                                RetryClass::Never,
                                                "{label}"
                                            );
                                            if tool == "click"
                                                && (effect.is_some_and(|e| e != "refused")
                                                    || status == "unknown_outcome")
                                            {
                                                assert!(out.possible_commit, "{label}");
                                            }
                                            if tool == "click"
                                                && effect.is_none_or(|e| e == "refused")
                                                && evidence.refused_before_dispatch
                                            {
                                                assert!(!out.possible_commit, "{label}");
                                            }
                                        }
                                        if tool == "list_windows"
                                            && (!marked || evidence.successful_read)
                                        {
                                            assert!(!out.possible_commit, "{label}");
                                        }
                                        count += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(count, 2880);
    for result_log in ["none", "empty", "read", "write"] {
        for error_log in ["none", "empty", "read", "write"] {
            for status in ["settled", "not_started", "unknown_outcome"] {
                for marked in [false, true] {
                    let log = |kind| match kind {
                        "empty" => json!([]),
                        "read" => {
                            json!([{"tool":"list_windows","driver_calls":[{"tool":"list_windows"}]}])
                        }
                        "write" => json!([{"tool":"click","driver_calls":[{"tool":"click"}]}]),
                        _ => unreachable!(),
                    };
                    let mut reply = json!({"status":status,"result":{"isError":true,"structuredContent":{"code":"screen_locked","effect":"unknown"}}});
                    if result_log != "none" {
                        reply["result"]["structuredContent"]["calls"] = log(result_log);
                    }
                    if marked {
                        reply["result"]["structuredContent"]["safety"] =
                            json!({"possibleCommit":true});
                    }
                    if error_log != "none" {
                        reply["error"] = json!({"code":-32602,"data":{"calls":log(error_log)}});
                    }
                    let evidence = driver_reply_evidence(Some("run_script"), &reply, None);
                    let out = safety("run_script", &reply);
                    let expected_read = status != "unknown_outcome"
                        && (result_log == "read" || error_log == "read")
                        && result_log != "write"
                        && error_log != "write";
                    let label = format!("{result_log} {error_log} {status} {marked}");
                    assert_eq!(evidence.read, expected_read, "{label}");
                    assert_eq!(
                        driver_error(&reply, Some("run_script"), None).map(|e| e.effect_started),
                        Some(out.possible_commit),
                        "{label}"
                    );
                    if !expected_read || marked {
                        assert!(out.possible_commit, "{label}");
                    }
                }
            }
        }
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:274 a stop reason retains a screen lock's possible input effect
#[test]
fn driver_error_stop_retains_lock_effect() {
    let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{"code":"screen_locked","refusal":{"code":"stopped_by_person"},"effect":"unknown"}}});
    let error = super::desktop::driver_replies::driver_error(&reply, None, None).unwrap();
    assert_eq!(error.code, "stopped_by_person");
    assert!(error.effect_started);
    let out = error.safety.unwrap();
    assert!(out.possible_commit);
    assert_eq!(out.retry_class, RetryClass::Never);
    assert_eq!(out.code, "write_indeterminate");
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:343 screen_locked with an effect that started may have acted
#[test]
fn locked_effect_started() {
    for (is_error, content) in [
        (true, json!({"code":"screen_locked","effect":"unknown"})),
        (
            true,
            json!({"refusal":{"code":"screen_locked"},"effect":"committed"}),
        ),
        (
            false,
            json!({"code":"screen_locked","effect":"unverifiable"}),
        ),
        (
            false,
            json!({"refusal":{"code":"screen_locked"},"effect":"unknown"}),
        ),
    ] {
        let reply =
            json!({"status":"settled","result":{"isError":is_error,"structuredContent":content}});
        let error = super::desktop::driver_replies::driver_error(&reply, None, None).unwrap();
        assert_eq!(error.code, "screen_locked");
        assert!(error.effect_started);
        let out = error.safety.unwrap();
        assert_eq!(out.code, "write_indeterminate");
        assert!(out.possible_commit);
        assert_eq!(out.retry_class, RetryClass::Never);
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:362 screen_locked with no effect stays unsent
#[test]
fn locked_without_effect_stays_unsent() {
    for effect in [None, Some("refused")] {
        for is_error in [true, false] {
            if effect.is_none() && !is_error {
                continue;
            }
            let mut fields = json!({"code":"screen_locked"});
            if let Some(effect) = effect {
                fields["effect"] = json!(effect);
            }
            let reply = json!({"status":"settled","result":{"isError":is_error,"structuredContent":fields}});
            let error = super::desktop::driver_replies::driver_error(&reply, None, None).unwrap();
            assert_eq!(error.code, "screen_locked");
            assert!(!error.effect_started);
        }
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:377 screen_locked preserves possible commit despite absent or refused effect
#[test]
fn locked_preserves_possible_commit() {
    for effect in [None, Some("refused")] {
        for unknown in [true, false] {
            let mut fields = json!({"code":"screen_locked"});
            if let Some(effect) = effect {
                fields["effect"] = json!(effect);
            }
            if !unknown {
                fields["safety"] = json!({"possibleCommit":true});
            }
            let reply = json!({"status":if unknown {"unknown_outcome"} else {"settled"},"result":{"isError":true,"structuredContent":fields}});
            let error = super::desktop::driver_replies::driver_error(&reply, None, None).unwrap();
            assert_eq!(error.code, "screen_locked");
            assert!(error.effect_started);
        }
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:777 a driver permission refusal with no effect stays permission_denied and unsent
#[test]
fn permission_refusal_words() {
    use super::desktop::driver_replies::driver_error;
    use super::screen_error::fail;
    let granted = "Accessibility access is not granted.";
    let args = json!({"bundle_id":"com.apple.calculator"});
    for (fields, text, next) in [
        (json!({"code":"permission_denied"}), Some(granted), granted),
        (
            json!({"refusal":{"code":"permission_denied","message":granted}}),
            None,
            granted,
        ),
        (
            json!({"code":"permission_denied"}),
            None,
            "The driver refused permission; read the receipt and request the required admission.",
        ),
    ] {
        let mut reply = answer(fields);
        reply["status"] = json!("settled");
        if let Some(text) = text {
            reply["result"]["content"] = json!([{"type":"text","text":text}]);
        }
        let mut expected = fail("permission_denied", next);
        expected.evidence = vec!["driver:code=permission_denied".into()];
        assert_eq!(
            driver_error(&reply, Some("launch_app"), Some(&args)),
            Some(expected)
        );
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:805 a driver permission refusal keeps the refusal fields it was given
#[test]
fn permission_refusal_keeps_fields() {
    let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{"code":"permission_denied","refused":"appNotAllowed","detail":"app_not_approved","app":"com.apple.calculator"},"content":[{"type":"text","text":"com.apple.calculator is not approved for computer use in this thread."}]}});
    let mut expected = super::screen_error::fail(
        "permission_denied",
        "com.apple.calculator is not approved for computer use in this thread.",
    );
    expected.evidence = vec!["driver:code=permission_denied".into()];
    expected.refused = Some("appNotAllowed");
    expected.detail = Some("app_not_approved".into());
    expected.app = Some("com.apple.calculator".into());
    assert_eq!(
        super::desktop::driver_replies::driver_error(
            &reply,
            Some("launch_app"),
            Some(&json!({"bundle_id":"com.apple.calculator"}))
        ),
        Some(expected)
    );
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:826 a manifest denial typed outside_manifest stays unsupported
#[test]
fn typed_manifest_denial() {
    let outside = "launch_app bundle_id 'com.apple.calculator' is outside the capability manifest";
    let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{"code":"permission_denied","refused":"targetRefused","detail":"outside_manifest"},"content":[{"type":"text","text":outside},{"type":"text","text":"GOAT: this is outside what GOAT lets agents do with computer use on this host, not a missing macOS permission."}]}});
    let mut expected = super::screen_error::fail("unsupported", outside);
    expected.evidence = vec!["driver:code=permission_denied".into()];
    expected.refused = Some("targetRefused");
    expected.detail = Some("outside_manifest".into());
    assert_eq!(
        super::desktop::driver_replies::driver_error(
            &reply,
            Some("launch_app"),
            Some(&json!({"bundle_id":"com.apple.calculator"}))
        ),
        Some(expected)
    );
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:845 a failed driver call with any other code stays downstream_failure and keeps the driver's words
#[test]
fn other_driver_failures_keep_words() {
    use super::screen_error::fail;
    let outside = "launch_app bundle_id 'com.apple.calculator' is outside the capability manifest";
    let cases = [
        (
            json!({"error":"NSWORKSPACE_LAUNCH_FAILED"}),
            "Launch failed: The application “Calculator” could not be launched.",
            vec![],
            false,
        ),
        (
            json!({"code":"app_launch_blocked"}),
            "Launch blocked by policy.",
            vec!["driver:code=app_launch_blocked"],
            false,
        ),
        (
            json!({"code":"permission_denied","effect":"unknown"}),
            outside,
            vec!["driver:effect=unknown", "driver:code=permission_denied"],
            false,
        ),
        (
            json!({"code":"permission_denied","safety":{"possibleCommit":true}}),
            outside,
            vec!["driver:code=permission_denied"],
            false,
        ),
        (
            json!({"code":"permission_denied","refused":"targetRefused","detail":"outside_manifest","safety":{"possibleCommit":true}}),
            outside,
            vec!["driver:code=permission_denied"],
            true,
        ),
    ];
    for (fields, text, evidence, typed) in cases {
        let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":fields,"content":[{"type":"text","text":text}]}});
        let mut expected = fail("downstream_failure", text);
        expected.evidence = evidence.into_iter().map(str::to_owned).collect();
        if typed {
            expected.refused = Some("targetRefused");
            expected.detail = Some("outside_manifest".into());
        }
        assert_eq!(
            super::desktop::driver_replies::driver_error(
                &reply,
                Some("launch_app"),
                Some(&json!({"bundle_id":"com.apple.calculator"}))
            ),
            Some(expected)
        );
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:903 an unverifiable driver failure stays unknown_outcome and may have acted
#[test]
fn unverifiable_driver_failure() {
    let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{"code":"permission_denied","effect":"unverifiable"},"content":[{"type":"text","text":"launch_app bundle_id 'com.apple.calculator' is outside the capability manifest"}]}});
    let error = super::desktop::driver_replies::driver_error(
        &reply,
        Some("launch_app"),
        Some(&json!({"bundle_id":"com.apple.calculator"})),
    )
    .unwrap();
    assert_eq!(error.code, "unknown_outcome");
    assert!(error.effect_started);
    assert_eq!(error.next_step, "Observe the desktop and try again.");
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:913 a failed driver call with no code or words keeps the generic next step
#[test]
fn failure_without_words_uses_generic_step() {
    for reply in [
        json!({"status":"settled","result":{"isError":true,"structuredContent":{}}}),
        json!({"status":"settled","error":{"code":-32603}}),
    ] {
        assert_eq!(
            super::desktop::driver_replies::driver_error(
                &reply,
                Some("launch_app"),
                Some(&json!({"bundle_id":"com.apple.calculator"}))
            ),
            Some(super::screen_error::fail(
                "downstream_failure",
                "Observe the desktop and try again."
            ))
        );
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.payload.test.ts:55 a JSON-RPC permission denial keeps permission_denied with the driver's words and one driver code
#[test]
fn rpc_permission_denial_words() {
    let words = "Accessibility access is not granted.";
    let reply = json!({"status":"settled","error":{"code":-32000,"message":words,"data":{"status":"refused","refusal":{"code":"permission_denied","message":words}}}});
    let mut expected = super::screen_error::fail("permission_denied", words);
    expected.evidence = vec!["driver:code=permission_denied".into()];
    let error = super::desktop::driver_replies::driver_error(
        &reply,
        Some("launch_app"),
        Some(&json!({"bundle_id":"com.apple.calculator"})),
    );
    assert_eq!(error, Some(expected));
    assert_eq!(
        error
            .unwrap()
            .evidence
            .iter()
            .filter(|s| s.starts_with("driver:code="))
            .count(),
        1
    );
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.payload.test.ts:66 the driver's own manifest denial, typed by the proxy, stays unsupported
#[test]
fn payload_typed_manifest_denial() {
    let words = "launch_app bundle_id 'com.apple.calculator' is outside the capability manifest";
    let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{"status":"refused","refusal":{"code":"permission_denied","message":words},"refused":"targetRefused","detail":"outside_manifest"},"content":[{"type":"text","text":words},{"type":"text","text":"GOAT: this is outside what GOAT lets agents do with computer use on this host, not a missing macOS permission."}]}});
    let mut expected = super::screen_error::fail("unsupported", words);
    expected.evidence = vec!["driver:code=permission_denied".into()];
    expected.refused = Some("targetRefused");
    expected.detail = Some("outside_manifest".into());
    assert_eq!(
        super::desktop::driver_replies::driver_error(
            &reply,
            Some("launch_app"),
            Some(&json!({"bundle_id":"com.apple.calculator"}))
        ),
        Some(expected)
    );
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.payload.test.ts:72 a manifest denial carried in a JSON-RPC error stays unsupported
#[test]
fn rpc_typed_manifest_denial() {
    let words = "launch_app bundle_id 'com.apple.calculator' is outside the capability manifest";
    let reply = json!({"status":"settled","error":{"code":-32000,"message":words,"data":{"status":"refused","refusal":{"code":"permission_denied","message":words},"refused":"targetRefused","detail":"outside_manifest"}}});
    let mut expected = super::screen_error::fail("unsupported", words);
    expected.evidence = vec!["driver:code=permission_denied".into()];
    expected.refused = Some("targetRefused");
    expected.detail = Some("outside_manifest".into());
    let error = super::desktop::driver_replies::driver_error(
        &reply,
        Some("launch_app"),
        Some(&json!({"bundle_id":"com.apple.calculator"})),
    );
    assert_eq!(error, Some(expected));
    assert_eq!(
        error
            .unwrap()
            .evidence
            .iter()
            .filter(|s| s.starts_with("driver:code="))
            .count(),
        1
    );
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.payload.test.ts:78 a driver manifest denial with a refused effect stays unsupported
#[test]
fn manifest_denial_with_refused_effect() {
    let words = "launch_app bundle_id 'com.apple.calculator' is outside the capability manifest";
    let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{"effect":"refused","code":"permission_denied","refused":"targetRefused","detail":"outside_manifest"},"content":[{"type":"text","text":words}]}});
    let mut expected = super::screen_error::fail("unsupported", words);
    expected.evidence = vec![
        "driver:effect=refused".into(),
        "driver:code=permission_denied".into(),
    ];
    expected.refused = Some("targetRefused");
    expected.detail = Some("outside_manifest".into());
    assert_eq!(
        super::desktop::driver_replies::driver_error(
            &reply,
            Some("launch_app"),
            Some(&json!({"bundle_id":"com.apple.calculator"}))
        ),
        Some(expected)
    );
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.payload.test.ts:93 an untyped permission_denied that names the capability manifest is a manifest denial
#[test]
fn untyped_manifest_denial() {
    let words = "launch_app bundle_id 'com.apple.calculator' is outside the capability manifest";
    let denial = json!({"status":"refused","refusal":{"code":"permission_denied","message":words}});
    let mut expected = super::screen_error::fail("unsupported", words);
    expected.evidence = vec!["driver:code=permission_denied".into()];
    for reply in [
        json!({"status":"settled","result":{"isError":true,"structuredContent":denial,"content":[{"type":"text","text":words}]}}),
        json!({"status":"settled","error":{"code":-32000,"message":words,"data":denial}}),
    ] {
        assert_eq!(
            super::desktop::driver_replies::driver_error(
                &reply,
                Some("launch_app"),
                Some(&json!({"bundle_id":"com.apple.calculator"}))
            ),
            Some(expected.clone())
        );
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.payload.test.ts:101 the driver's bounded-resource manifest denial is unsupported with its words
#[test]
fn bounded_resource_denial() {
    let words = "com.apple.calculator is outside this session's bounded resources.";
    for structured in [
        json!({"status":"refused","refusal":{"code":"bounded_resource_outside_manifest","message":words}}),
        json!({"refusal":{"code":"bounded_resource_outside_manifest","message":words}}),
    ] {
        let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":structured,"content":[{"type":"text","text":words}]}});
        let mut expected = super::screen_error::fail("unsupported", words);
        expected.evidence = vec!["driver:code=bounded_resource_outside_manifest".into()];
        assert_eq!(
            super::desktop::driver_replies::driver_error(
                &reply,
                Some("launch_app"),
                Some(&json!({"bundle_id":"com.apple.calculator"}))
            ),
            Some(expected)
        );
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.payload.test.ts:112 a tool result's structured content wins over error data, even when empty
#[test]
fn empty_result_payload_wins_over_error() {
    let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{}},"error":{"code":-32000,"data":{"code":"permission_denied"}}});
    assert_eq!(
        super::desktop::driver_replies::driver_error(
            &reply,
            Some("launch_app"),
            Some(&json!({"bundle_id":"com.apple.calculator"}))
        ),
        Some(super::screen_error::fail(
            "downstream_failure",
            "Observe the desktop and try again."
        ))
    );
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.payload.test.ts:131 maps expanded pre-dispatch refusal codes accurately instead of permission_denied
#[test]
fn expanded_pre_dispatch_driver_errors() {
    for (code, expected, refused) in [
        ("secure_input_active", "private", "privateMode"),
        ("secure_field", "private", "privateMode"),
        (
            "titlebar_would_raise_window",
            "unsupported",
            "backgroundUnavailable",
        ),
        (
            "sheet_or_modal_on_target_window",
            "unsupported",
            "backgroundUnavailable",
        ),
        (
            "foreign_overlay_above_granted",
            "unsupported",
            "backgroundUnavailable",
        ),
        (
            "hit_test_foreign_pid",
            "unsupported",
            "backgroundUnavailable",
        ),
        (
            "focused_window_mismatch",
            "unsupported",
            "backgroundUnavailable",
        ),
        (
            "focused_element_foreign_pid",
            "unsupported",
            "backgroundUnavailable",
        ),
        (
            "focused_element_not_at_point",
            "unsupported",
            "backgroundUnavailable",
        ),
        (
            "mouse_containment_unverifiable",
            "unsupported",
            "backgroundUnavailable",
        ),
        (
            "keyboard_containment_unverifiable",
            "unsupported",
            "backgroundUnavailable",
        ),
        (
            "off_space_containment_unverifiable",
            "unsupported",
            "backgroundUnavailable",
        ),
        ("user_actively_typing", "user_interacting", "targetRefused"),
        (
            "recent_hid_keydown_would_misdirect",
            "user_interacting",
            "targetRefused",
        ),
        ("identity_not_unique", "stale_reference", "staleElement"),
        ("identity_unproven", "stale_reference", "staleElement"),
        ("ambiguous_target", "stale_reference", "staleElement"),
        ("lock_timeout", "unavailable", "helperUnavailable"),
    ] {
        for fields in [
            json!({"effect":"refused","code":code}),
            json!({"code":code}),
        ] {
            let reply =
                json!({"status":"settled","result":{"isError":true,"structuredContent":fields}});
            let error = super::desktop::driver_replies::driver_error(
                &reply,
                Some("click"),
                Some(&json!({"x":1,"y":2})),
            )
            .unwrap();
            assert_eq!(error.code, expected, "{code}");
            assert!(!error.effect_started, "{code}");
            assert_eq!(error.refused, Some(refused), "{code}");
            assert_ne!(error.code, "permission_denied");
        }
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.payload.test.ts:233 surfaces focus_confirmed false as a warning and never promotes the reply to confirmed
#[test]
fn unconfirmed_focus_warning() {
    use super::desktop::driver_replies::{
        DispatchCategory, WarningSource, driver_result, driver_warnings,
    };
    let reply = json!({"status":"settled","result":{"isError":false,"structuredContent":{"effect":"confirmed","focus_confirmed":false}}});
    let result = driver_result("click", &reply);
    assert_eq!(result.category, DispatchCategory::Unverifiable);
    assert!(result.warnings.contains(
        &"target focus was not confirmed after input; verify focus before typing".to_owned()
    ));
    assert!(
        result
            .evidence
            .contains(&"driver:focus_confirmed=false".to_owned())
    );
    assert!(
        !result
            .evidence
            .contains(&"driver:effect=confirmed".to_owned())
    );
    assert!(result.safety.possible_commit);
    assert_eq!(result.safety.write_status, WriteStatus::MayHaveApplied);
    assert_eq!(result.safety.code, "write_indeterminate");
    assert!(driver_warnings(&reply, WarningSource::Read).is_empty());
}

// v1 apps/server/src/cua/ComputerUseTerminal.matrix.test.ts:979 terminal replacement and failure preserve input under every stop and lock order
#[test]
fn terminal_replacement_and_failure_matrix() {
    use super::terminal::{
        TerminalReason, replace_with_terminal, terminal_failure, terminal_reply_state,
    };
    for possible in [false, true] {
        for reasons in [
            vec!["stopped_by_person"],
            vec!["screen_locked"],
            vec!["screen_locked", "stopped_by_person"],
            vec!["stopped_by_person", "screen_locked"],
        ] {
            let input = terminal_reply_state(&json!({"isError":true,"structuredContent":{"code":"unavailable","safety":{"possibleCommit":possible}}}),Some("settled")).state;
            let mut sources = vec![json!({"possibleCommit":input.possible_commit})];
            sources.extend(reasons.iter().map(|reason| json!(reason)));
            let state = replace_with_terminal(&sources);
            let expected = if reasons.contains(&"stopped_by_person") {
                TerminalReason::StoppedByPerson
            } else {
                TerminalReason::ScreenLocked
            };
            assert_eq!(state.reason, Some(expected));
            assert_eq!(state.possible_commit, possible);
            let error = terminal_failure(state, "list_apps", Some(&json!({})), false).unwrap();
            let result = replace_with_terminal(&[
                json!({"code":error.code,"effectStarted":error.effect_started,"safety":{"possibleCommit":error.safety.unwrap().possible_commit}}),
            ]);
            assert_eq!(result.reason, Some(expected));
            assert_eq!(result.possible_commit, possible);
        }
    }
}

fn action_from(fields: &Value, is_error: bool, text: &str) -> super::action_outcome::ActionResult {
    super::action_outcome::action_result_from_driver(&super::action_outcome::DriverToolResult {
        tool: None,
        is_error,
        text,
        structured: fields,
    })
}

// v1 packages/shared/src/computerUseActions.test.ts:140 reads the driver's effect into D5 results and never confirms what the driver did not
#[test]
fn driver_effects_map_to_action_results() {
    use super::action_outcome::{ActionResult, Dispatch, SentOutcome};
    for (fields, is_error, outcome, dispatch) in [
        (
            json!({"effect":"confirmed","verified":true}),
            false,
            SentOutcome::Confirmed,
            Dispatch::Verified,
        ),
        (
            json!({"effect":"partial","code":"type_text_incomplete"}),
            false,
            SentOutcome::Partial,
            Dispatch::DispatchedUnknown,
        ),
        (
            json!({"effect":"no_drop"}),
            false,
            SentOutcome::Unverifiable,
            Dispatch::DispatchedUnknown,
        ),
        (
            json!({"effect":"suspected_noop"}),
            false,
            SentOutcome::Unverifiable,
            Dispatch::DispatchedUnknown,
        ),
        (
            json!({"effect":"not_applied","code":"write_not_applied"}),
            true,
            SentOutcome::SuspectedNoop,
            Dispatch::Verified,
        ),
        (
            json!({"path":"cgevent","verified":false,"effect":"unverifiable"}),
            false,
            SentOutcome::Unverifiable,
            Dispatch::DispatchedUnknown,
        ),
        (
            Value::Null,
            true,
            SentOutcome::Unverifiable,
            Dispatch::DispatchedUnknown,
        ),
    ] {
        let result = action_from(
            &fields,
            is_error,
            if fields.is_null() {
                "socket closed"
            } else {
                ""
            },
        );
        assert!(
            matches!(result,ActionResult::Sent {outcome:actual, dispatch:actual_dispatch,..} if actual == outcome && actual_dispatch == dispatch)
        );
    }
}

// v1 packages/shared/src/computerUseActions.test.ts:174 maps the driver's refusals to typed reasons and never to a person stopping the session
#[test]
fn action_driver_refusal_reasons() {
    use super::action_outcome::ActionResult;
    for (code, reason) in [
        ("stale_element_token", "staleElement"),
        ("window_owner_pid_mismatch", "ownerMismatch"),
        ("background_unavailable", "backgroundUnavailable"),
        ("permission_denied", "permissionsNotGranted"),
        ("private_future_refusal", "targetRefused"),
    ] {
        assert!(
            matches!(action_from(&json!({"code":code,"effect":"refused"}),true,""),ActionResult::Refused{reason:actual,..} if actual == reason)
        );
    }
}

// v1 packages/shared/src/computerUseActions.test.ts:217 keeps possibleCommit true after the driver's effect
#[test]
fn action_uncertain_effects_may_commit() {
    use super::action_outcome::classify_computer_use_action_outcome;
    for effect in ["no_drop", "suspected_noop", "not_applied"] {
        let result = action_from(
            &json!({"effect":effect}),
            effect == "not_applied",
            "Input was attempted.",
        );
        let out = classify_computer_use_action_outcome(&result, None);
        assert!(out.possible_commit);
        assert_eq!(out.retry_class, RetryClass::Never);
        assert_eq!(out.write_status, WriteStatus::MayHaveApplied);
    }
}

// v1 packages/shared/src/computerUseActions.test.ts:235 does not call an error a refusal unless the driver says nothing was sent
#[test]
fn action_error_requires_refusal_evidence() {
    use super::action_outcome::{
        ActionResult, Dispatch, SentOutcome, classify_computer_use_action_outcome,
    };
    let unknown = action_from(
        &json!({"code":"unknown_tool"}),
        true,
        "Unknown tool: select_text",
    );
    assert!(matches!(
        unknown,
        ActionResult::Refused {
            reason: "targetRefused",
            ..
        }
    ));
    assert!(!classify_computer_use_action_outcome(&unknown, None).possible_commit);
    assert!(matches!(
        action_from(&json!({"code":"delivery_failed"}), true, ""),
        ActionResult::Sent {
            outcome: SentOutcome::Unverifiable,
            dispatch: Dispatch::DispatchedUnknown,
            ..
        }
    ));
    assert!(matches!(
        action_from(&json!({"code":"something_new"}), true, ""),
        ActionResult::Sent {
            outcome: SentOutcome::Unverifiable,
            ..
        }
    ));
    assert!(matches!(
        action_from(
            &json!({"status":"refused","refusal":{"code":"stale_element_token","message":"stale"}}),
            true,
            ""
        ),
        ActionResult::Refused {
            reason: "staleElement",
            ..
        }
    ));
}

// v1 packages/shared/src/computerUseActions.test.ts:268 reads bounded_resource_outside_manifest as a refusal before dispatch with the default reason
#[test]
fn action_bounded_resource_refusal() {
    use super::action_outcome::{ActionResult, classify_computer_use_action_outcome};
    let said = "launch_app: com.apple.calculator is outside this session's bounded resources";
    for fields in [
        json!({"code":"bounded_resource_outside_manifest"}),
        json!({"refusal":{"code":"bounded_resource_outside_manifest"}}),
    ] {
        let result = action_from(&fields, true, said);
        assert_eq!(
            result,
            ActionResult::Refused {
                reason: "targetRefused",
                message: said.into()
            }
        );
        assert!(!classify_computer_use_action_outcome(&result, None).possible_commit);
    }
}

// v1 packages/shared/src/computerUseActions.test.ts:322 keeps a foreground click that failed after mouse-down unverifiable, not refused
#[test]
fn foreground_failure_needs_explicit_refusal() {
    use super::action_outcome::{ActionResult, Dispatch, SentOutcome};
    assert!(matches!(
        action_from(&json!({"code":"foreground_unavailable"}), true, ""),
        ActionResult::Sent {
            outcome: SentOutcome::Unverifiable,
            dispatch: Dispatch::DispatchedUnknown,
            ..
        }
    ));
    assert!(matches!(
        action_from(
            &json!({"code":"foreground_unavailable","effect":"refused"}),
            true,
            ""
        ),
        ActionResult::Refused {
            reason: "backgroundUnavailable",
            ..
        }
    ));
}

// v1 packages/shared/src/computerUseActions.test.ts:354 classifies expanded pre-dispatch refusal codes without marking them dispatched
#[test]
fn action_expanded_pre_dispatch_codes() {
    use super::action_outcome::{
        ActionResult, Dispatch, SentOutcome, classify_computer_use_action_outcome,
    };
    for (code, reason) in [
        ("titlebar_would_raise_window", "backgroundUnavailable"),
        ("secure_input_active", "privateMode"),
        ("secure_field", "privateMode"),
        ("sheet_or_modal_on_target_window", "backgroundUnavailable"),
        ("foreign_overlay_above_granted", "backgroundUnavailable"),
        ("hit_test_foreign_pid", "backgroundUnavailable"),
        ("focused_window_mismatch", "backgroundUnavailable"),
        ("focused_element_foreign_pid", "backgroundUnavailable"),
        ("focused_element_not_at_point", "backgroundUnavailable"),
        ("mouse_containment_unverifiable", "backgroundUnavailable"),
        ("keyboard_containment_unverifiable", "backgroundUnavailable"),
        (
            "off_space_containment_unverifiable",
            "backgroundUnavailable",
        ),
        ("user_actively_typing", "userIntervened"),
        ("recent_hid_keydown_would_misdirect", "userIntervened"),
        ("identity_not_unique", "staleElement"),
        ("identity_unproven", "staleElement"),
        ("ambiguous_target", "staleElement"),
        ("lock_timeout", "helperUnavailable"),
    ] {
        let result = action_from(&json!({"code":code}), true, &format!("Refused: {code}"));
        assert!(
            matches!(result,ActionResult::Refused{reason:actual,..} if actual == reason),
            "{code}"
        );
        assert!(
            !classify_computer_use_action_outcome(&result, None).possible_commit,
            "{code}"
        );
    }
    let unknown = action_from(
        &json!({"code":"unclassified_post_dispatch_error"}),
        true,
        "Unexpected error",
    );
    assert!(matches!(
        unknown,
        ActionResult::Sent {
            outcome: SentOutcome::Unverifiable,
            dispatch: Dispatch::DispatchedUnknown,
            ..
        }
    ));
    assert!(classify_computer_use_action_outcome(&unknown, None).possible_commit);
}

// v1 packages/shared/src/computerUseActions.test.ts:395 downgrades confirmed replies with focus_confirmed false to unverifiable
#[test]
fn action_unconfirmed_focus() {
    use super::action_outcome::{
        ActionResult, Dispatch, SentOutcome, classify_computer_use_action_outcome,
    };
    let result = action_from(
        &json!({"effect":"confirmed","focus_confirmed":false}),
        false,
        "Clicked.",
    );
    assert!(matches!(
        result,
        ActionResult::Sent {
            outcome: SentOutcome::Unverifiable,
            dispatch: Dispatch::DispatchedUnknown,
            ..
        }
    ));
    let out = classify_computer_use_action_outcome(&result, None);
    assert!(out.possible_commit);
    assert_eq!(out.write_status, WriteStatus::MayHaveApplied);
    assert_eq!(out.code, "write_indeterminate");
}

// v1 apps/server/src/preview/actionOutcomeSafety.test.ts:23 keeps possibleCommit false across all read outcomes and allows auto-retry only on transient read failures
#[test]
fn outcome_completed_read_not_auto_retried() {
    use super::action_outcome::{
        ActionOutcomeInput, ActionOutcomeSafety, EffectKind, OutcomeStatus,
        classify_action_outcome, is_safe_to_auto_retry,
    };
    let out = classify_action_outcome(ActionOutcomeInput::new(
        EffectKind::Read,
        OutcomeStatus::Completed,
    ));
    assert_eq!(
        out,
        ActionOutcomeSafety {
            possible_commit: false,
            retry_class: RetryClass::Never,
            write_status: WriteStatus::NotApplicable,
            code: "read_completed"
        }
    );
    assert!(!is_safe_to_auto_retry(&out));
}

// v1 apps/server/src/preview/actionOutcomeSafety.test.ts:61 marks confirmed writes as committed with retryClass never
#[test]
fn outcome_confirmed_write() {
    use super::action_outcome::{
        ActionOutcomeSafety, ActionResult, Dispatch, SentOutcome,
        classify_computer_use_action_outcome, is_safe_to_auto_retry,
    };
    let result = ActionResult::Sent {
        outcome: SentOutcome::Confirmed,
        dispatch: Dispatch::Verified,
        detail: None,
    };
    let out = classify_computer_use_action_outcome(&result, None);
    assert_eq!(
        out,
        ActionOutcomeSafety {
            possible_commit: true,
            retry_class: RetryClass::Never,
            write_status: WriteStatus::Committed,
            code: "write_committed"
        }
    );
    assert!(!is_safe_to_auto_retry(&out));
}

// v1 apps/server/src/preview/actionOutcomeSafety.test.ts:87 keeps sent suspected_noop uncertain even with local value readback
#[test]
fn outcome_suspected_noop_is_uncertain() {
    use super::action_outcome::{
        ActionOutcomeSafety, ActionResult, Dispatch, SentOutcome,
        classify_computer_use_action_outcome, is_safe_to_auto_retry,
    };
    let result = ActionResult::Sent {
        outcome: SentOutcome::SuspectedNoop,
        dispatch: Dispatch::Verified,
        detail: None,
    };
    let out = classify_computer_use_action_outcome(&result, None);
    assert_eq!(
        out,
        ActionOutcomeSafety {
            possible_commit: true,
            retry_class: RetryClass::Never,
            write_status: WriteStatus::MayHaveApplied,
            code: "write_indeterminate"
        }
    );
    assert!(!is_safe_to_auto_retry(&out));
}

// v1 apps/server/src/preview/actionOutcomeSafety.test.ts:133 a write that went out is never unapplied, even with an unapplied diagnostic
#[test]
fn outcome_unapplied_dispatch() {
    use super::action_outcome::{
        ActionOutcomeInput, EffectKind, OutcomeStatus, classify_action_outcome,
    };
    for _ in [false, true] {
        let out = classify_action_outcome(
            ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Unapplied).dispatched(true),
        );
        assert!(out.possible_commit);
        assert_eq!(out.retry_class, RetryClass::Never);
        assert_eq!(out.write_status, WriteStatus::MayHaveApplied);
        assert_eq!(out.code, "write_indeterminate");
    }
    for dispatched in [Some(false), None] {
        let mut input = ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Unapplied);
        input.dispatched = dispatched;
        let out = classify_action_outcome(input);
        assert!(!out.possible_commit);
        assert_eq!(out.write_status, WriteStatus::RejectedBeforeCommit);
        assert_eq!(out.code, "write_unapplied");
    }
}

// v1 apps/server/src/preview/actionOutcomeSafety.test.ts:159 routes pre-dispatch refusals to transient, reobserve, fix_input, or terminal retry classes
#[test]
fn outcome_refusal_retry_classes() {
    use super::action_outcome::{
        ActionOutcomeSafety, ActionResult, classify_computer_use_action_outcome,
        is_safe_to_auto_retry,
    };
    for (reason, message, retry, status, code, auto) in [
        (
            "busy",
            "Another call is running.",
            RetryClass::SameKey,
            WriteStatus::NotStarted,
            "write_refused_transient",
            true,
        ),
        (
            "staleElement",
            "Element token expired.",
            RetryClass::NewKey,
            WriteStatus::NotStarted,
            "write_refused_reobserve",
            false,
        ),
        (
            "backgroundUnavailable",
            "Requires foreground delivery.",
            RetryClass::FixInput,
            WriteStatus::RejectedBeforeCommit,
            "write_refused_fix_input",
            false,
        ),
        (
            "screenLocked",
            "Host screen is locked.",
            RetryClass::Never,
            WriteStatus::NotStarted,
            "write_refused_terminal",
            false,
        ),
    ] {
        let out = classify_computer_use_action_outcome(
            &ActionResult::Refused {
                reason,
                message: message.into(),
            },
            None,
        );
        assert_eq!(
            out,
            ActionOutcomeSafety {
                possible_commit: false,
                retry_class: retry,
                write_status: status,
                code
            }
        );
        if reason == "busy" || reason == "staleElement" {
            assert_eq!(is_safe_to_auto_retry(&out), auto);
        }
    }
}

// v1 apps/server/src/preview/actionOutcomeSafety.test.ts:211 fails closed when a write times out or partially applies after dispatch
#[test]
fn outcome_partial_and_deadline() {
    use super::action_outcome::{
        ActionOutcomeSafety, ActionResult, Dispatch, SentOutcome,
        classify_computer_use_action_outcome,
    };
    for (outcome, detail, code) in [
        (SentOutcome::Partial, None, "write_partial"),
        (
            SentOutcome::Unverifiable,
            Some("Action exceeded its 15000ms deadline.".to_owned()),
            "write_timed_out",
        ),
    ] {
        let result = ActionResult::Sent {
            outcome,
            dispatch: Dispatch::DispatchedUnknown,
            detail,
        };
        assert_eq!(
            classify_computer_use_action_outcome(&result, None),
            ActionOutcomeSafety {
                possible_commit: true,
                retry_class: RetryClass::Never,
                write_status: WriteStatus::MayHaveApplied,
                code
            }
        );
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:24 a script write log cannot be hidden by an empty RPC log
#[test]
fn script_write_log_survives_empty_rpc_log() {
    let reply = json!({"status":"unknown_outcome","result":{"isError":true,"structuredContent":{"code":"screen_locked","effect":"unknown","calls":[{"tool":"click","driver_calls":[{"tool":"click"}]}]}},"error":{"code":-32602,"data":{"calls":[]}}});
    assert!(!super::driver_outcome::driver_reply_evidence(Some("run_script"), &reply, None).read);
    assert!(safety("run_script", &reply).possible_commit);
    let error =
        super::desktop::driver_replies::driver_error(&reply, Some("run_script"), None).unwrap();
    assert_eq!(error.code, "screen_locked");
    assert!(error.effect_started);
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:46 a script write log without a terminal code survives an empty RPC log
#[test]
fn script_write_log_survives_empty_rpc_log_without_terminal() {
    let reply = json!({"status":"settled","result":{"isError":true,"structuredContent":{"calls":[{"tool":"click","driver_calls":[{"tool":"click"}]}]}},"error":{"code":-32602,"data":{"calls":[]}}});
    assert!(safety("run_script", &reply).possible_commit);
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:58 successful read data cannot claim a terminal refusal or a prior write
#[test]
fn read_data_cannot_claim_terminal_or_prior_write() {
    let reply = json!({"status":"settled","result":{"isError":false,"structuredContent":{"code":"screen_locked","effect":"refused","safety":{"possibleCommit":true}}}});
    assert!(
        super::desktop::driver_replies::driver_error(&reply, Some("list_windows"), None).is_none()
    );
    let out = safety("list_windows", &reply);
    assert_eq!(out.code, "read_completed");
    assert!(!out.possible_commit);
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:78 unknown outcome keeps a terminal result despite RPC rejection
#[test]
fn unknown_outcome_keeps_terminal_result() {
    for fields in [
        json!({"code":"screen_locked"}),
        json!({"code":"screen_locked","effect":"refused"}),
    ] {
        let reply = json!({"status":"unknown_outcome","error":{"code":-32602},"result":{"isError":true,"structuredContent":fields}});
        let error =
            super::desktop::driver_replies::driver_error(&reply, Some("click"), None).unwrap();
        assert_eq!(error.code, "screen_locked");
        assert!(error.effect_started);
        assert!(safety("click", &reply).possible_commit);
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:98 a started effect outranks a refused status on a terminal write
#[test]
fn started_effect_outranks_refused_status() {
    let reply = json!({"status":"settled","result":{"isError":false,"structuredContent":{"code":"screen_locked","status":"refused","effect":"unknown"}}});
    let error = super::desktop::driver_replies::driver_error(&reply, Some("click"), None).unwrap();
    assert_eq!(error.code, "screen_locked");
    assert!(error.effect_started);
    assert!(safety("click", &reply).possible_commit);
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:111 a not-started RPC lock with effect may have acted
#[test]
fn not_started_rpc_lock_with_effect() {
    for effect in ["unknown", "committed", "unverifiable"] {
        for error in [
            json!({"code":"screen_locked","effect":effect}),
            json!({"code":"screen_locked","data":{"effect":effect}}),
            json!({"code":-32602,"data":{"refusal":{"code":"screen_locked"},"effect":effect}}),
        ] {
            let reply = json!({"status":"not_started","error":error});
            let error =
                super::desktop::driver_replies::driver_error(&reply, Some("click"), None).unwrap();
            assert_eq!(error.code, "screen_locked");
            assert!(error.effect_started);
            assert!(safety("click", &reply).possible_commit);
        }
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:129 a settled write with effect keeps the person's stop
#[test]
fn settled_write_keeps_persons_stop() {
    for effect in ["unknown", "committed", "unverifiable"] {
        let reply = json!({"status":"settled","result":{"isError":false,"structuredContent":{"code":"screen_locked","refusal":{"code":"stopped_by_person"},"effect":effect}}});
        let error =
            super::desktop::driver_replies::driver_error(&reply, Some("click"), None).unwrap();
        assert_eq!(error.code, "stopped_by_person");
        assert!(error.effect_started);
        assert!(safety("click", &reply).possible_commit);
    }
}

// v1 apps/server/src/screenCode/DesktopDriverRefusals.test.ts:152 a settled write with a lock code and no refusal may have acted
#[test]
fn settled_write_with_lock_and_no_refusal() {
    let reply = json!({"status":"settled","result":{"isError":false,"structuredContent":{"code":"screen_locked"}}});
    let error = super::desktop::driver_replies::driver_error(&reply, Some("click"), None).unwrap();
    assert_eq!(error.code, "screen_locked");
    assert!(error.effect_started);
    assert!(safety("click", &reply).possible_commit);
}

// ---- v1 apps/server/src/cua/ComputerUseDriverOutcome.test.ts @ 916b5ccc1b2, markUnverified (4a review P1)

fn mu_reply(structured: Option<Value>, is_error: bool) -> Value {
    let mut result = json!({
        "isError": is_error,
        "content": [{"type": "text", "text": "AX action failed: AXUIElementPerformAction(AXOpen) returned -25205"}],
    });
    if let Some(s) = structured {
        result["structuredContent"] = s;
    }
    json!({"jsonrpc": "2.0", "id": 7, "result": result})
}

fn last_text(out: &Value) -> String {
    out["result"]["content"]
        .as_array()
        .and_then(|c| c.last())
        .and_then(|c| c["text"].as_str())
        .unwrap_or_default()
        .to_owned()
}

// :88-113
#[test]
fn mu_forwarded_write_with_unknown_effect_or_cancellation_may_have_applied() {
    for code in [
        None,
        Some("tool_call_cancelled"),
        Some("tool_call_abandoned"),
        Some("tool_call_timeout"),
    ] {
        for envelope in ["result", "error"] {
            let data = match code {
                Some(c) => json!({"code": c}),
                None => json!({"effect": "unknown"}),
            };
            let line = if envelope == "result" {
                mu_reply(Some(data.clone()), true)
            } else {
                json!({"jsonrpc": "2.0", "id": 7, "error": {"code": -32000, "message": "Stopped", "data": data.clone()}})
            };
            let out = mark_unverified(Some("click"), line, None);
            let emitted = if envelope == "result" {
                &out["result"]["structuredContent"]
            } else {
                &out["error"]["data"]
            };
            for (k, v) in data.as_object().unwrap() {
                assert_eq!(&emitted[k], v, "{code:?} {envelope}");
            }
            assert_eq!(
                emitted["safety"]["possibleCommit"], true,
                "{code:?} {envelope}"
            );
            assert_eq!(emitted["safety"]["retryClass"], "never");
            assert_eq!(emitted["safety"]["writeStatus"], "may_have_applied");
        }
    }
}

// :119-124
#[test]
fn mu_click_whose_action_errored_after_sending_is_unverifiable() {
    let out = mark_unverified(
        Some("click"),
        mu_reply(Some(json!({"code": "tool_invocation_failed"})), true),
        None,
    );
    assert_eq!(out["result"]["structuredContent"]["effect"], "unverifiable");
    assert_eq!(
        out["result"]["structuredContent"]["code"],
        "tool_invocation_failed"
    );
    assert!(last_text(&out).contains("may have acted"));
}

// :126-137
#[test]
fn mu_error_before_any_input_stays_a_plain_refusal() {
    let out = mark_unverified(
        Some("click"),
        mu_reply(Some(json!({"code": "stale_element_token"})), true),
        None,
    );
    let s = &out["result"]["structuredContent"];
    assert_eq!(s["code"], "stale_element_token");
    assert!(s.get("effect").is_none());
    assert_eq!(
        s["safety"],
        json!({"possibleCommit": false, "retryClass": "new_key", "writeStatus": "not_started", "code": "write_refused_reobserve"})
    );
}

// :139-152
#[test]
fn mu_refusal_saying_nothing_went_out_is_not_marked() {
    for structured in [
        json!({"code": "px_capture_unavailable", "window_id": 9}),
        json!({"code": "bring_to_front_window_not_found", "activated": false, "request_accepted": false}),
        json!({"code": "paste_target_is_browser_chrome", "delivered": false}),
    ] {
        let out = mark_unverified(
            Some("click"),
            mu_reply(Some(structured.clone()), true),
            None,
        );
        let s = &out["result"]["structuredContent"];
        assert!(s.get("effect").is_none(), "{structured}");
        assert!(!last_text(&out).contains("may have acted"), "{structured}");
        assert_eq!(s["safety"]["possibleCommit"], false, "{structured}");
    }
}

// :154-160
#[test]
fn mu_explicit_driver_effect_is_kept() {
    let out = mark_unverified(
        Some("type_text"),
        mu_reply(
            Some(json!({"code": "tool_invocation_failed", "effect": "refused"})),
            true,
        ),
        None,
    );
    assert_eq!(out["result"]["structuredContent"]["effect"], "refused");
    assert_eq!(
        out["result"]["structuredContent"]["code"],
        "tool_invocation_failed"
    );
}

// :162-178
#[test]
fn mu_reads_and_successes_keep_their_effect_and_expose_safety() {
    let out = mark_unverified(
        Some("get_window_state"),
        mu_reply(Some(json!({"code": "tool_invocation_failed"})), true),
        None,
    );
    let safety = &out["result"]["structuredContent"]["safety"];
    assert_eq!(safety["possibleCommit"], false);
    assert_eq!(safety["writeStatus"], "not_applicable");
    let ok = mark_unverified(
        Some("click"),
        mu_reply(Some(json!({"effect": "confirmed"})), false),
        None,
    );
    let s = &ok["result"]["structuredContent"];
    assert_eq!(s["effect"], "confirmed");
    assert_eq!(
        s["safety"],
        json!({"possibleCommit": true, "retryClass": "never", "writeStatus": "committed", "code": "write_committed"})
    );
}

// :180-183
#[test]
fn mu_input_error_without_structured_content_is_unverifiable() {
    let out = mark_unverified(Some("press_key"), mu_reply(None, true), None);
    assert_eq!(out["result"]["structuredContent"]["effect"], "unverifiable");
}

// :206-227
#[test]
fn mu_rpc_error_data_is_kept_beside_the_safety() {
    let rpc = |code: i64, data: Value| json!({"jsonrpc": "2.0", "id": 7, "error": {"code": code, "message": "x", "data": data}});
    for data in [json!("boom"), json!(["a"]), Value::Null] {
        let failed = mark_unverified(Some("click"), rpc(-32603, data.clone()), None);
        assert_eq!(failed["error"]["data"]["driverData"], data);
        assert_eq!(failed["error"]["data"]["safety"]["possibleCommit"], true);
        assert_eq!(failed["error"]["data"]["safety"]["retryClass"], "never");
        assert!(
            failed["error"]["message"]
                .as_str()
                .unwrap()
                .contains("may have acted")
        );
    }
    let refused = mark_unverified(Some("click"), rpc(-32602, json!("bad")), None);
    assert_eq!(refused["error"]["data"]["driverData"], "bad");
    assert_eq!(refused["error"]["data"]["safety"]["possibleCommit"], false);
    assert_eq!(refused["error"]["message"], "x");
}

// The 4a review P1 end to end: a driver error after dispatch becomes unknown_outcome with
// effectStarted, never a plain downstream failure (v1 DesktopDriverReplies.ts:357-359).
#[test]
fn mu_marked_driver_error_reaches_the_engine_as_unknown_outcome() {
    let envelope = mark_unverified(
        Some("click"),
        json!({"status": "settled", "result": {"isError": true, "content": [], "structuredContent": {"code": "tool_invocation_failed"}}}),
        None,
    );
    let error = crate::cua::desktop::driver_replies::driver_error(&envelope, Some("click"), None)
        .expect("an error reply");
    assert_eq!(error.code, "unknown_outcome");
    assert!(error.effect_started);
}
