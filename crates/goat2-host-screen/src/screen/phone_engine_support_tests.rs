use super::*;

#[test]
fn bind_transport_error_is_not_sent_while_shared_map_adapter_error_remains_unknown() {
    let err = AdapterError::Transport("broken pipe".into());

    let bind = map_bind_adapter_error(&err);
    assert_eq!(bind.code(), "phone_unavailable");
    assert_eq!(bind.effect(), Effect::NotSent);

    // Post-bind input calls (including digitizer touch BEGIN which passes Effect::NotSent as
    // default_effect) MUST still classify transport errors as Effect::Unknown.
    let post_bind = map_adapter_error(&err, Effect::NotSent);
    assert_eq!(post_bind.code(), "unknown_outcome");
    assert_eq!(post_bind.effect(), Effect::Unknown);
}

#[test]
fn bind_sidecar_abi_failure_is_a_specific_unsent_refusal_and_inputs_stay_uncertain() {
    let failure = goat2_phone::SidecarFailure::new(
        goat2_phone::SidecarFailureKind::HostAbi,
        "glibc_2_39_required",
    );
    let err = failure.into_phone_error();

    let bind = map_bind_adapter_error(&err);
    assert_eq!(bind.code(), "phone_unavailable");
    assert_eq!(bind.effect(), Effect::NotSent);
    assert!(bind.nothing_sent());
    assert_eq!(
        bind.raw_code().map(SafeRefusalCode::as_str),
        Some("sidecar_abi_unsupported")
    );
    assert_eq!(
        bind.detail().map(SafeRefusalCode::as_str),
        Some("glibc_2_39_required")
    );
    assert!(bind.message().contains("system libraries"));
    assert!(
        !bind.next_step().unwrap_or_default().contains("bserve"),
        "must not send the agent back into the same failing bind"
    );

    let discovered = map_discovery_error(&err.to_string());
    assert_eq!(
        discovered.detail().map(SafeRefusalCode::as_str),
        Some("glibc_2_39_required")
    );
    assert_eq!(discovered.effect(), Effect::NotSent);

    for effect in [Effect::NotSent, Effect::Started, Effect::Unknown] {
        let input = map_adapter_error(&err, effect);
        assert_eq!(input.code(), "unknown_outcome");
        assert_eq!(input.effect(), Effect::Unknown);
        assert!(input.may_have_landed());
    }
}

#[test]
fn bind_provision_and_launch_failures_name_their_step() {
    use goat2_phone::{ProvisionError, SidecarFailureKind::Launch};
    let download: AdapterError =
        ProvisionError::DownloadFailed("curl: (6) Could not resolve host".into()).into();
    let bind = map_bind_adapter_error(&download);
    assert_eq!(bind.effect(), Effect::NotSent);
    assert_eq!(
        bind.raw_code().map(SafeRefusalCode::as_str),
        Some("sidecar_provision_failed")
    );
    assert_eq!(
        bind.detail().map(SafeRefusalCode::as_str),
        Some("download_failed")
    );
    assert!(!bind.message().contains("curl"));

    let launch = goat2_phone::SidecarFailure::new(Launch, "exit_status_101").into_phone_error();
    let bind = map_bind_adapter_error(&launch);
    assert_eq!(
        bind.raw_code().map(SafeRefusalCode::as_str),
        Some("sidecar_launch_failed")
    );
    assert_eq!(
        bind.detail().map(SafeRefusalCode::as_str),
        Some("exit_status_101")
    );
}

fn denied(code: &str) -> AdapterError {
    AdapterError::PolicyDenied {
        code: code.into(),
        reason: "private reason".into(),
    }
}

fn receipt(code: &str, detail: Value) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some(code.into()),
        nothing_sent: true,
        detail,
    }
}

#[test]
fn known_policy_refusals_have_fixed_human_or_recovery_steps() {
    for (code, step) in [
        ("hard_denied_app", "person"),
        ("foreground_app_unknown", "phone.observe()"),
        ("control_disabled", "phone.claimControl()"),
        ("secure_screen_detected", "person"),
        ("foreground_changed", "phone.observe()"),
    ] {
        let detail = json!({"code":code, "reason":"private reason"});
        for err in [
            map_adapter_error(&denied(code), Effect::NotSent),
            map_receipt(receipt(code, detail.clone()), true).unwrap_err(),
            map_receipt(receipt("policy_denied", detail), true).unwrap_err(),
        ] {
            assert_eq!(err.code(), code);
            assert_eq!(err.raw_code().map(SafeRefusalCode::as_str), Some(code));
            assert!(err.nothing_sent());
            assert!(err.next_step().unwrap().contains(step));
            assert!(!format!("{err:?}").contains("private"));
        }
    }
}

/// #6347 / #6367: the daemon's freshness refusal and a slow foreground app keep their own codes
/// and fixed recovery steps instead of the generic `phone_refused`.
#[test]
fn stale_observation_and_app_unresponsive_keep_their_codes_and_steps() {
    for (code, step) in [
        ("stale_observation", "phone.observe()"),
        ("app_unresponsive", "phone.press('home')"),
    ] {
        let err = map_receipt(receipt(code, json!({"reason":"private reason"})), true).unwrap_err();
        assert_eq!(err.code(), code);
        assert!(err.nothing_sent());
        assert!(err.next_step().unwrap().contains(step), "{err:?}");
        assert!(!format!("{err:?}").contains("private"));
        // A fallback coordinate tap reports the same refusal as a policy error.
        let err = map_adapter_error(&denied(code), Effect::NotSent);
        assert_eq!(err.code(), code, "{err:?}");
        assert!(err.next_step().unwrap().contains(step), "{err:?}");
    }
}

#[test]
fn unrecognized_policy_details_do_not_select_recovery_or_leak() {
    for err in [
        map_adapter_error(&denied("private_token"), Effect::NotSent),
        map_receipt(
            receipt("policy_denied", json!({"code":"private_token"})),
            true,
        )
        .unwrap_err(),
        map_receipt(
            receipt("policy_denied", json!({"code":"stale_reference"})),
            true,
        )
        .unwrap_err(),
    ] {
        assert_eq!(err.code(), "policy_denied");
        assert!(err.next_step().unwrap().contains("person"));
        assert!(!format!("{err:?}").contains("private"));
    }
}

#[test]
fn uncertain_input_never_uses_unsent_recovery() {
    let mut uncertain = receipt("hard_denied_app", Value::Null);
    uncertain.effect = ActionEffect::Unknown;
    uncertain.nothing_sent = false;
    for err in [
        map_adapter_error(&denied("hard_denied_app"), Effect::Unknown),
        map_receipt(uncertain, true).unwrap_err(),
    ] {
        assert_eq!(err.effect(), Effect::Unknown);
        assert!(!err.nothing_sent());
        assert!(!err.message().contains("nothing was sent"));
        let step = err.next_step().unwrap();
        assert!(step.contains("new cell") && step.contains("Do not repeat"));
    }
}

#[tokio::test]
async fn blocked_open_app_stops_batch_with_structured_next_step() {
    use crate::screen::phone_port::{AllowAllPhonePolicy, AppLimits};
    let driver = Arc::new(goat2_phone::MockPhoneDriver::default());
    driver.set_locked(false);
    let adapter = Arc::new(Goat2PhoneAdapter::default());
    // The sensitive-app denylist is opt-in (blockSensitiveApps); this test opts in.
    adapter.guard_toggles().set_block_sensitive_apps(true);
    let device_id = driver.descriptor().device_id;
    adapter
        .register_device_driver(driver.descriptor(), driver)
        .await;
    let lease = adapter
        .claim_control(&device_id, "policy-test")
        .await
        .unwrap();
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let ctx = PhoneCallCtx {
        thread: ThreadId::new("policy-test"),
        run_id: goat2_contracts::RunId::new("policy-test"),
        turn_id: "turn".into(),
        cell_id: "cell".into(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id,
            control_epoch: Some(lease.control_epoch),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(10),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };
    let reply = engine
        .call(
            ctx,
            PhoneMethod::PhoneBatch,
            json!({"steps":[
                {"method":"open_app","args":{"bundleId":"com.vivarepublica.cash"}},
                {"method":"observe"}
            ]}),
        )
        .await
        .unwrap();
    assert_eq!(reply.effect, Effect::NotSent);
    assert_eq!(reply.value["haltedAtStep"], 0);
    assert_eq!(reply.value["refusal"]["code"], "hard_denied_app");
    let next = &reply.value["refusal"]["nextStep"];
    assert!(next.as_str().unwrap().contains("person"));
    assert_eq!(*next, reply.value["steps"][0]["nextStep"]);
    assert_eq!(reply.value["steps"].as_array().unwrap().len(), 1);
    assert!(!reply.value.to_string().contains("vivarepublica"));
}

#[test]
fn android_observe_refusals_surface_actionable_guidance_without_leaking_reason() {
    for (code, expected_step_tokens) in [
        ("window_offscreen_transition", &["phone.observe()"][..]),
        (
            "uiautomation_connect_failed",
            &["phone.observe()", "unlocked", "ADB"][..],
        ),
    ] {
        let (static_code, static_msg, static_next) = static_refusal_info(code);
        assert_eq!(static_code, code);
        assert!(static_msg.contains("nothing was sent"));
        for token in expected_step_tokens {
            assert!(
                static_next.contains(token),
                "expected {code} next_step to contain {token:?}, got {static_next:?}"
            );
        }

        let detail = json!({"code": code, "reason": "private internal detail"});
        for err in [
            map_adapter_error(&denied(code), Effect::NotSent),
            map_receipt(receipt(code, detail.clone()), false).unwrap_err(),
            map_receipt(receipt("policy_denied", detail), false).unwrap_err(),
        ] {
            assert_eq!(err.code(), code);
            assert_eq!(err.raw_code().map(SafeRefusalCode::as_str), Some(code));
            assert_eq!(err.effect(), Effect::NotSent);
            assert!(err.nothing_sent());
            for token in expected_step_tokens {
                assert!(err.next_step().unwrap().contains(token));
            }
            assert!(!format!("{err:?}").contains("private"));
        }
    }
}

#[test]
fn embedded_window_offscreen_transition_in_policy_denied_receipt_maps_without_flattening() {
    let real_sidecar_detail = json!({
        "error": "policy denied (window_offscreen_transition): active_window_bounds_exceed_viewport_tolerance",
        "method": "phone.observe"
    });
    let err = map_receipt(receipt("policy_denied", real_sidecar_detail), false).unwrap_err();
    assert_eq!(err.code(), "window_offscreen_transition");
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(err.nothing_sent());

    // Untrusted/spoofed text that does not match the structured prefix must stay policy_denied.
    let spoofed = json!({
        "error": "blocked button label '(window_offscreen_transition)'",
        "method": "phone.observe"
    });
    let err = map_receipt(receipt("policy_denied", spoofed), false).unwrap_err();
    assert_eq!(err.code(), "policy_denied");
}

#[test]
fn transport_error_refusal_classifies_static_cause_without_echoing_secrets() {
    const SECRET: &str = "my-super-secret-password";
    for (detail, expected_cause) in [
        (
            json!({
                "error": format!("UDS sidecar request timed out while echoing {SECRET}"),
            }),
            "timeout",
        ),
        (
            json!({
                "method": "phone.observe",
                "reason": format!("android dex not bundled ({SECRET})"),
            }),
            "dex_not_bundled",
        ),
        (
            json!({
                "method": "spoofed.observe",
                "error": format!("connect UDS sidecar: connection refused {SECRET}"),
            }),
            "connection_refused",
        ),
        (
            json!({
                "reason": format!("write UDS request: broken pipe {SECRET}"),
            }),
            "broken_pipe",
        ),
        (
            json!({
                "reason": format!("UDS sidecar closed connection before responding {SECRET}"),
            }),
            "eof",
        ),
        (
            json!({
                "reason": format!("UDS sidecar response exceeded 8 MiB line limit {SECRET}"),
            }),
            "line_limit_exceeded",
        ),
        (
            json!({
                "reason": format!("malformed UDS JSON response: {SECRET}"),
            }),
            "malformed_json",
        ),
        (
            json!({
                "error": format!("adb shell failed: {SECRET}"),
            }),
            "adb_fail",
        ),
        (
            json!({
                "error": format!("opaque fault {SECRET}"),
                "reason": format!("unlisted backend string {SECRET}"),
            }),
            "unknown_transport",
        ),
    ] {
        let rec = receipt("transport_error", detail);
        let cause = classify_diagnostic_cause(&rec);
        assert_eq!(cause, expected_cause);
        assert!(!cause.contains("secret"));
        assert!(!cause.contains("password"));

        let err = map_receipt(rec, false).unwrap_err();
        assert_eq!(err.code(), "phone_refused");
        assert_eq!(
            err.raw_code().map(SafeRefusalCode::as_str),
            Some("transport_error")
        );
        assert_eq!(err.effect(), Effect::NotSent);
        assert!(err.nothing_sent());
        let debug = format!("{err:?}");
        assert!(!debug.contains(SECRET));
    }
}

#[test]
fn developer_mode_disabled_observe_refusal_replaces_opaque_transport_error() {
    let raw_reason = "transport_error: Developer mode is not enabled on device \
                      (kAMDMobileImageMounterDiskImageRestricted, CoreDeviceError 12040, \
                      UDID 00008140-001A2B3C4D5E6F7A)";
    let rec = receipt("transport_error", json!({ "reason": raw_reason }));
    assert_eq!(classify_diagnostic_cause(&rec), "developer_mode_disabled");
    let err = map_receipt(rec, false).unwrap_err();
    assert_eq!(err.code(), "developer_mode_disabled");
    assert_eq!(
        err.raw_code().map(SafeRefusalCode::as_str),
        Some("developer_mode_disabled")
    );
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(err.nothing_sent());
    let next = err.next_step().unwrap_or("");
    assert!(
        next.contains("Settings") && next.contains("Developer Mode"),
        "expected Developer Mode remediation in next_step, got {next:?}"
    );
    assert!(
        !format!("{err:?}").contains("00008140-001A2B3C4D5E6F7A"),
        "raw UDID must not leak into refusal: {err:?}"
    );

    // Mutating receipts with Effect::Unknown must remain unknown_outcome.
    let mutating = CommandReceipt {
        verdict: CommandVerdict::Unverifiable,
        effect: ActionEffect::Unknown,
        snapshot_id: None,
        error_code: Some("transport_error".into()),
        nothing_sent: false,
        detail: json!({ "reason": raw_reason }),
    };
    let mut_err = map_receipt(mutating, true).unwrap_err();
    assert_eq!(mut_err.code(), "unknown_outcome");
    assert_eq!(mut_err.effect(), Effect::Unknown);
}

#[test]
fn find_device_match_handles_android_prefix_and_adb_discovery_errors() {
    let devices = vec![
        DeviceDescriptor {
            device_id: "emulator-5554".into(),
            host_id: "local".into(),
            platform: goat2_phone::Platform::AndroidEmulator,
            name: "goat-dev".into(),
            os_version: "15".into(),
            transport: "adb".into(),
            locked: Some(false),
            orientation: goat2_phone::Orientation::Portrait,
            scale_factor: 2.0,
            scale_factor_estimated: false,
        },
        DeviceDescriptor {
            device_id: "00008140-001A2B3C4D5E6F7A".into(),
            host_id: "local".into(),
            platform: goat2_phone::Platform::PhysicalIos,
            name: "iPad Pro".into(),
            os_version: "18.6.2".into(),
            transport: "usb".into(),
            locked: Some(false),
            orientation: goat2_phone::Orientation::Portrait,
            scale_factor: 2.0,
            scale_factor_estimated: false,
        },
    ];
    assert_eq!(
        find_device_match(&devices, "android:emulator-5554").map(|d| d.device_id.as_str()),
        Some("emulator-5554")
    );
    assert_eq!(
        find_device_match(&devices, "adb:emulator-5554").map(|d| d.device_id.as_str()),
        Some("emulator-5554")
    );
    assert_eq!(
        find_device_match(&devices, "android:00008140-001A2B3C4D5E6F7A"),
        None,
        "android: prefix must never bind an iOS device"
    );
    let adb_err = map_discovery_error(
        "transport error: ADB list_devices task failed: Connection refused (127.0.0.1:5037)",
    );
    assert_eq!(adb_err.effect(), Effect::NotSent);
    assert_eq!(
        adb_err.raw_code().map(SafeRefusalCode::as_str),
        Some("adb_unavailable")
    );
    assert!(
        adb_err
            .next_step()
            .unwrap_or("")
            .contains("adb start-server")
    );
}

#[test]
fn alpha18_to_20_refusal_codes_never_collapse_to_generic_phone_refused_or_policy_denied() {
    let cases: &[(&str, &str)] = &[
        ("input_injector_busy", "input_injector_busy"),
        ("input_injector_unavailable", "input_injector_unavailable"),
        ("hid_unavailable", "hid_unavailable"),
        ("developer_mode_required", "developer_mode_disabled"),
        ("tunnel_unavailable", "tunnel_unavailable"),
        ("accessibility_unavailable", "accessibility_unavailable"),
        ("screen_capture_unavailable", "screen_capture_unavailable"),
        ("dex_not_bundled", "dex_not_bundled"),
        ("screenshot_consent", "screenshot_consent"),
        ("surface_metadata_invalid", "surface_metadata_invalid"),
        ("coord_space_uncalibrated", "coord_space_uncalibrated"),
        ("scroll_not_found", "scroll_not_found"),
        ("scroll_max_swipes_reached", "scroll_max_swipes_reached"),
        ("scroll_at_edge", "scroll_at_edge"),
        (
            "scroll_keyboard_occludes_surface",
            "scroll_keyboard_occludes_surface",
        ),
        ("operator_only", "operator_only"),
        ("ax_timeout", "ax_timeout"),
        ("device_locked", "device_locked"),
        ("device_lock_state_unknown", "device_locked"),
        ("secure_screen_active", "secure_screen_detected"),
        ("foreground_unknown", "foreground_app_unknown"),
        ("active_call_in_progress", "incoming_call_active"),
        ("target_obscured_by_ime", "target_obscured_by_ime"),
        ("driver_not_sent", "driver_not_sent"),
        ("input_gesture_cancelled", "input_gesture_cancelled"),
        ("target_not_visible", "target_not_visible"),
        ("occluded_by_higher_window", "occluded_by_higher_window"),
        ("stale_node", "stale_node"),
        ("target_node_not_found", "target_node_not_found"),
        (
            "ambiguous_after_ax_reconnect",
            "ambiguous_after_ax_reconnect",
        ),
    ];

    for &(raw_code, expected_code) in cases {
        let detail = json!({ "code": raw_code, "reason": "private internal detail" });
        for err in [
            map_adapter_error(&denied(raw_code), Effect::NotSent),
            map_receipt(receipt(raw_code, detail.clone()), false).unwrap_err(),
            map_receipt(receipt("policy_denied", detail), false).unwrap_err(),
        ] {
            assert_eq!(
                err.code(),
                expected_code,
                "code mismatch for {raw_code}: got {err:?}"
            );
            assert_ne!(err.code(), "phone_refused", "{raw_code} collapsed");
            assert_ne!(err.code(), "policy_denied", "{raw_code} collapsed");
            assert_eq!(err.effect(), Effect::NotSent);
            assert!(err.nothing_sent());
            assert!(
                err.next_step().is_some(),
                "missing next_step for {raw_code}"
            );
            assert!(
                !format!("{err:?}").contains("private"),
                "leaked private detail for {raw_code}"
            );
        }
    }

    // AdapterError::Busy for input_injector_busy must preserve input_injector_busy (not device_busy).
    let busy_err = map_adapter_error(
        &AdapterError::Busy {
            code: "input_injector_busy".into(),
            reason: "HID queue full".into(),
        },
        Effect::NotSent,
    );
    assert_eq!(busy_err.code(), "input_injector_busy");
    assert_eq!(busy_err.effect(), Effect::NotSent);
    assert!(busy_err.nothing_sent());

    // paste_permission_prompt_detected is preserved on explicit NotSent receipts.
    let paste_not_sent =
        map_receipt(receipt("paste_permission_prompt_detected", json!({})), true).unwrap_err();
    assert_eq!(paste_not_sent.code(), "paste_permission_prompt_detected");
    assert_eq!(paste_not_sent.effect(), Effect::NotSent);
    assert!(paste_not_sent.nothing_sent());
}

#[test]
fn driver_not_sent_receipt_extracts_allowlisted_driver_diagnostics_and_rejects_untrusted() {
    let cases: &[(Value, &str)] = &[
        (
            json!({ "driverDiagnostics": { "detail": "input_injector_busy" } }),
            "input_injector_busy",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "input_injector_unavailable" } }),
            "input_injector_unavailable",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "input_gesture_cancelled" } }),
            "input_gesture_cancelled",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "stale_node" } }),
            "stale_node",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "target_node_not_found" } }),
            "target_node_not_found",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "target_not_visible" } }),
            "target_not_visible",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "occluded_by_higher_window" } }),
            "occluded_by_higher_window",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "ambiguous_after_ax_reconnect" } }),
            "ambiguous_after_ax_reconnect",
        ),
        (
            json!({ "driver_diagnostics": { "detail": "action_refused", "reason": "previous_gesture_still_in_flight" } }),
            "input_injector_busy",
        ),
        (
            json!({ "driver_diagnostics": { "detail": "action_refused", "reason": "gesture_cancelled_before_start" } }),
            "input_gesture_cancelled",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "action_refused", "reason": "node_key_not_found" } }),
            "target_node_not_found",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "action_refused", "reason": "recycled_view_identity_mismatch" } }),
            "stale_node",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "action_refused" } }),
            "driver_not_sent",
        ),
        (
            json!({ "driverDiagnostics": { "detail": "untrusted_secret_token", "reason": "leaked_password" } }),
            "driver_not_sent",
        ),
    ];

    for (detail, expected_code) in cases {
        let err = map_receipt(receipt("driver_not_sent", detail.clone()), true).unwrap_err();
        assert_eq!(
            err.code(),
            *expected_code,
            "unexpected code for detail {detail}: {err:?}"
        );
        assert_eq!(err.effect(), Effect::NotSent);
        assert!(err.nothing_sent());
        assert!(!format!("{err:?}").contains("leaked_password"));
        assert!(!format!("{err:?}").contains("untrusted_secret_token"));
    }
}

#[test]
fn cache_evicting_refusal_covers_secure_screen_active_and_device_lock_state_unknown() {
    assert!(surface::is_cache_evicting_refusal(Some(
        "secure_screen_active"
    )));
    assert!(surface::is_cache_evicting_refusal(Some(
        "device_lock_state_unknown"
    )));
}

#[test]
fn effect_unknown_with_spoofed_driver_diagnostics_or_unknown_action_effect_stays_unknown_outcome() {
    for (error_code, detail) in [
        (
            "unknown_action_effect",
            json!({ "driverDiagnostics": { "detail": "input_injector_busy" } }),
        ),
        (
            "driver_not_sent",
            json!({ "driverDiagnostics": { "detail": "input_injector_busy" } }),
        ),
        ("paste_permission_prompt_detected", json!({})),
    ] {
        let rec = CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: ActionEffect::Unknown,
            snapshot_id: None,
            error_code: Some(error_code.into()),
            nothing_sent: false,
            detail,
        };
        let err = map_receipt(rec, true).unwrap_err();
        assert_eq!(
            err.code(),
            "unknown_outcome",
            "Effect::Unknown with {error_code} MUST stay unknown_outcome, got {err:?}"
        );
        assert_eq!(err.effect(), Effect::Unknown);
        assert!(err.may_have_landed());
        assert!(!err.nothing_sent());
    }
}

#[test]
fn confirmed_observe_receipt_preserves_structured_diagnostic_fields() {
    let rec = CommandReceipt {
        verdict: CommandVerdict::Confirmed,
        effect: ActionEffect::Done,
        snapshot_id: Some(SnapshotId::new("snap-diag-1").unwrap()),
        error_code: None,
        nothing_sent: false,
        detail: json!({
            "snapshotId": "snap-diag-1",
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "driverDiagnostics": { "backend": "coredevice", "tunnelRttMs": 8 },
            "curtainTrigger": "none",
            "clearCondition": "none",
            "lockStateSignals": { "hidLock": false, "springboard": "unlocked" },
            "curtainSignals": { "flagSecureAllowedByHost": true }
        }),
    };
    let reply = map_receipt(rec, false).expect("confirmed observe receipt");
    assert_eq!(reply.effect, Effect::NotSent);
    assert_eq!(reply.value["driverDiagnostics"]["backend"], "coredevice");
    assert_eq!(reply.value["curtainTrigger"], "none");
    assert_eq!(reply.value["clearCondition"], "none");
    assert_eq!(reply.value["lockStateSignals"]["springboard"], "unlocked");
    assert_eq!(
        reply.value["curtainSignals"]["flagSecureAllowedByHost"],
        true
    );
}

#[test]
fn policy_denied_subcodes_and_tier2_refusals_never_collapse_to_opaque_policy_denied() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "secure_field_requires_fill_secret",
            "secure_field_requires_fill_secret",
            "fillSecret",
        ),
        (
            "secure_element_blocked",
            "secure_element_blocked",
            "fillSecret",
        ),
        ("blocked_bundle", "hard_denied_app", "person"),
        ("control_disabled", "control_disabled", "claimControl"),
        ("screen_not_readable", "screen_not_readable", "observe"),
        ("target_covered", "target_covered", "observe"),
        ("target_disabled", "target_disabled", "observe"),
        ("incoming_call_active", "incoming_call_active", "call"),
    ];

    for &(raw_code, expected_code, expected_step_token) in cases {
        let detail = json!({ "code": raw_code, "reason": "private runtime reason" });
        let embedded_adapter = AdapterError::PolicyDenied {
            code: "policy_denied".into(),
            reason: format!("policy denied ({raw_code}): private runtime reason"),
        };
        let embedded_receipt = receipt(
            "policy_denied",
            json!({ "error": format!("policy denied ({raw_code}): private runtime reason") }),
        );
        for err in [
            map_adapter_error(&denied(raw_code), Effect::NotSent),
            map_adapter_error(&embedded_adapter, Effect::NotSent),
            map_receipt(receipt(raw_code, detail.clone()), true).unwrap_err(),
            map_receipt(receipt("policy_denied", detail), true).unwrap_err(),
            map_receipt(embedded_receipt, true).unwrap_err(),
        ] {
            assert_eq!(
                err.code(),
                expected_code,
                "code mismatch for {raw_code}: {err:?}"
            );
            assert_ne!(err.code(), "policy_denied", "{raw_code} collapsed");
            assert_ne!(err.code(), "phone_refused", "{raw_code} collapsed");
            assert_eq!(err.effect(), Effect::NotSent);
            assert!(err.nothing_sent());
            let step = err.next_step().unwrap_or("");
            assert!(
                step.contains(expected_step_token),
                "expected {raw_code} next_step to mention {expected_step_token:?}, got {step:?}"
            );
            if matches!(raw_code, "target_covered" | "target_disabled") {
                assert!(
                    !step.contains("Stop and ask the person"),
                    "recoverable Tier-2 refusal {raw_code} must not tell the agent to stop and ask the person: {step:?}"
                );
            }
            assert!(
                !format!("{err:?}").contains("private"),
                "leaked private runtime text for {raw_code}: {err:?}"
            );
        }
    }
}

#[test]
fn issue_6686_and_6588_policy_denied_embedded_subcodes_preserve_actionable_codes() {
    for (subcode, expected_code) in [
        ("protected_surface", "protected_surface"),
        ("approval_prompt_blocked", "approval_prompt_blocked"),
        ("target_covered", "target_covered"),
        ("window_offscreen_transition", "window_offscreen_transition"),
        ("secure_element_blocked", "secure_element_blocked"),
    ] {
        let rec = CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: ActionEffect::NotSent,
            snapshot_id: None,
            error_code: Some("policy_denied".into()),
            nothing_sent: true,
            detail: json!({
                "error": format!("policy denied ({subcode}): detail"),
            }),
        };
        let err = map_receipt(rec, true).unwrap_err();
        assert_eq!(
            err.code(),
            expected_code,
            "policy_denied with embedded {subcode} must map to {expected_code}, got {err:?}"
        );
        assert!(
            err.next_step().is_some(),
            "mapped error for {subcode} must include actionable next_step"
        );
        assert!(err.nothing_sent());
    }
}

#[test]
fn issue_6793_pause_refusal_names_each_pause_source() {
    for (src, needle, detail_tok) in [
        (goat2_phone::PauseSource::Operator, "operator", "operator"),
        (
            goat2_phone::PauseSource::HumanTakeover,
            "human takeover",
            "human_takeover",
        ),
        (
            goat2_phone::PauseSource::EmergencyStop,
            "emergency stop",
            "emergency_stop",
        ),
        (
            goat2_phone::PauseSource::SidecarTransition,
            "interrupted",
            "sidecar_transition",
        ),
        (
            goat2_phone::PauseSource::Unknown,
            "does not know by whom",
            "unknown",
        ),
    ] {
        let err = pause_refusal("control_paused", Some(src));
        assert_eq!(err.code(), "control_paused");
        assert!(
            err.message().to_ascii_lowercase().contains(needle),
            "message {:?} must name {needle}",
            err.message()
        );
        assert_eq!(err.detail().map(|d| d.as_str()), Some(detail_tok));
    }
}

/// The first refusal nobody can explain records no pause, so it names nobody (#7070).
#[test]
fn a_pause_refusal_without_a_known_pause_blames_nobody() {
    let err = pause_refusal("control_paused", None);
    assert_eq!(err.code(), "control_paused");
    let text = format!("{} {}", err.message(), err.next_step().unwrap_or_default());
    for word in ["person", "operator", "takeover", "emergency"] {
        assert!(!text.contains(word), "{text}");
    }
}

#[test]
fn wait_auth_required_reaches_the_cell_as_its_own_code() {
    let err = map_receipt(
        CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: ActionEffect::NotSent,
            snapshot_id: None,
            error_code: Some("wait_auth_required".into()),
            nothing_sent: true,
            detail: json!({ "method": "phone.openUrl", "code": "wait_auth_required" }),
        },
        true,
    )
    .unwrap_err();
    assert_eq!(err.code(), "wait_auth_required");
    assert!(err.nothing_sent());
    assert!(
        err.next_step()
            .is_some_and(|step| step.contains("Ask the person")),
        "{err:?}"
    );
}

#[test]
fn no_refusal_sends_the_agent_to_the_clipboard() {
    for raw in [
        "clipboard_scope_denied",
        "clipboard_unsupported",
        "unsupported_key_chord",
        "paste_permission_prompt_detected",
    ] {
        let err = refusal(raw);
        assert_eq!(err.code(), raw, "{raw} has its own catalog entry");
        let text = format!("{} {}", err.message(), err.next_step().unwrap_or_default());
        for advice in ["phone.clipboard", "capability scope"] {
            assert!(!text.contains(advice), "{raw} recommends {advice}: {text}");
        }
    }
}

/// A companion phone is bound, or refused, without the sidecar and without a wait for adb.
#[tokio::test]
async fn a_companion_phone_is_bound_only_while_it_is_connected() {
    use crate::screen::phone_port::{AllowAllPhonePolicy, AppLimits};
    use goat2_phone::CompanionDriverRegistrar as _;
    use std::time::Duration;

    let id = "bridge-0123456789abcdef";
    let driver = Arc::new(goat2_phone::MockPhoneDriver::new(id));
    let adapter = Arc::new(Goat2PhoneAdapter::default());
    let engine =
        Goat2PhoneEngine::with_access_policy(adapter.clone(), Arc::new(AllowAllPhonePolicy));
    let bind = || {
        let ctx = PhoneCallCtx {
            thread: ThreadId::new("bind-test"),
            run_id: goat2_contracts::RunId::new("bind-test"),
            turn_id: "turn".into(),
            cell_id: "cell".into(),
            call_id: 1,
            binding: None,
            target_ref: None,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(10),
            secret_requests: None,
            cursor_batch_hook: None,
            upload_roots: Default::default(),
        };
        engine.call(
            ctx,
            PhoneMethod::PhoneBind,
            serde_json::json!({ "deviceId": id }),
        )
    };
    assert_eq!(bind().await.unwrap_err().code(), "device_not_found");
    adapter
        .register_companion(driver.descriptor(), driver.clone())
        .await;
    bind().await.unwrap();
    adapter.unregister_companion(id).await;
    assert_eq!(bind().await.unwrap_err().code(), "device_not_found");
}

/// The user name of a login belongs in an ordinary field, where a companion phone takes no vault value.
#[tokio::test]
async fn fill_login_is_refused_on_a_companion_phone() {
    use crate::screen::phone_port::{AllowAllPhonePolicy, AppLimits};
    use goat2_phone::CompanionDriverRegistrar as _;
    use std::time::Duration;

    let id = "bridge-0123456789abcdef";
    let driver = Arc::new(goat2_phone::MockPhoneDriver::new(id));
    driver.set_locked(false);
    let adapter = Arc::new(Goat2PhoneAdapter::default());
    adapter
        .register_companion(driver.descriptor(), driver.clone())
        .await;
    let lease = adapter.claim_control(id, "login-test").await.unwrap();
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let ctx = PhoneCallCtx {
        thread: ThreadId::new("login-test"),
        run_id: goat2_contracts::RunId::new("login-test"),
        turn_id: "turn".into(),
        cell_id: "cell".into(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: id.to_owned(),
            control_epoch: Some(lease.control_epoch),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };
    let args = serde_json::json!({ "secretRef": "secret-ref-for-a-login" });
    let refused = engine
        .call(ctx, PhoneMethod::PhoneFillLogin, args)
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "secret_fill_unsupported");
    assert!(driver.filled_secret_sha256s().is_empty());
}
