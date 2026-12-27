// What the pinned macOS driver really answers for bring_to_front (goat-cu-src c43afaa1,
// platform-macos/src/tools/bring_to_front.rs): older verified activations carry no `effect`,
// goat.7 sheet-aware activations carry `effect: "confirmed"`, and an activation it could not
// verify is an error with `request_accepted` and a `*_unverified` code.

#[cfg(unix)]
const FRONT_VERIFIED: &str = r#"
        if name == "bring_to_front":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"status":"activated","code":"bring_to_front_exact_window_verified","pid":42,"window_id":7,"activated":True,"space_settled":True,"request_accepted":True,"process_activated":True,"observed":{"frontmost_pid":42,"focused_window_id":7}})})
            handled = True
"#;

#[cfg(unix)]
const FRONT_BEHIND_A_SHEET: &str = r#"
        if name == "bring_to_front":
            send({"jsonrpc":"2.0","id":req_id,"result":err_result({"status":"partial","code":"bring_to_front_exact_window_unverified","pid":42,"window_id":7,"activated":False,"space_settled":True,"request_accepted":True,"process_activated":True,"observed":{"frontmost_pid":42,"focused_window_id":55}},"bring_to_front: exact window 7 for pid 42 was not verified")})
            handled = True
"#;

#[cfg(unix)]
const FRONT_VERIFIED_WITH_SHEET: &str = r#"
        if name == "bring_to_front":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"status":"activated","code":"bring_to_front_exact_window_verified_with_sheet","pid":42,"window_id":7,"activated":True,"effect":"confirmed","active_sheet":{"pid":50,"window_id":99,"parent_window_id":7},"observed":{"frontmost_pid":42,"focused_window_id":99}})})
            handled = True
"#;

#[cfg(unix)]
const FRONT_NOT_ACCEPTED: &str = r#"
        if name == "bring_to_front":
            send({"jsonrpc":"2.0","id":req_id,"result":err_result({"status":"failed","code":"bring_to_front_exact_window_unverified","pid":42,"window_id":7,"activated":False,"space_settled":True,"request_accepted":False,"process_activated":False,"observed":{"frontmost_pid":1,"focused_window_id":None}},"bring_to_front: exact window 7 for pid 42 was not verified")})
            handled = True
"#;

#[cfg(unix)]
async fn front_reply(extra: &str) -> (Result<AppReply, AppError>, Value) {
    let dir = tempfile::Builder::new()
        .prefix("cua-front-reply-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "front-reply-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let engine = CuaAppEngine::new(Some(launch), None, desk);
    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");
    let reply = engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::BringToFront,
            json!({"settle": false}),
        )
        .await;
    (reply, published_foreground(&engine))
}

#[cfg(unix)]
#[tokio::test]
async fn a_verified_activation_without_an_effect_field_is_confirmed_and_holds_the_front() {
    let (reply, foreground) = front_reply(FRONT_VERIFIED).await;
    let reply = reply.expect("bringToFront");
    assert_eq!(reply.value["category"], json!("confirmed"), "{}", reply.value);
    assert_eq!(foreground, json!({"pid": 42, "windowId": 7}));
}

#[cfg(unix)]
#[tokio::test]
async fn an_accepted_activation_behind_a_sheet_is_an_unverifiable_answer_without_a_lease() {
    let (reply, foreground) = front_reply(FRONT_BEHIND_A_SHEET).await;
    let reply = reply.expect("an accepted request is an answer and not an error");
    assert_eq!(
        reply.value["category"],
        json!("unverifiable"),
        "{}",
        reply.value
    );
    assert_eq!(reply.effect, Effect::Unknown);
    assert_eq!(foreground, Value::Null, "an unproven activation grants no lease");
    let warnings = reply.value["warnings"].to_string();
    assert!(
        warnings.contains("Window 55") && warnings.contains("sheet") && warnings.contains("observe()"),
        "the answer names the window that holds the focus: {}",
        reply.value
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_verified_parent_activation_with_a_sheet_keeps_the_sheet_metadata_without_a_parent_lease() {
    let (reply, foreground) = front_reply(FRONT_VERIFIED_WITH_SHEET).await;
    let reply = reply.expect("bringToFront");
    assert_eq!(reply.value["category"], json!("confirmed"), "{}", reply.value);
    assert_eq!(reply.value["result"]["active_sheet"]["window_id"], 99);
    assert_eq!(foreground, Value::Null, "the parent is not the key window");
}

#[cfg(unix)]
#[tokio::test]
async fn an_activation_the_system_did_not_accept_stays_a_refusal_with_nothing_sent() {
    let (reply, foreground) = front_reply(FRONT_NOT_ACCEPTED).await;
    let reply = reply.expect("a refusal the cell can go on from");
    assert_eq!(reply.value["category"], json!("refused"), "{}", reply.value);
    assert_eq!(reply.effect, Effect::NotSent);
    assert_eq!(foreground, Value::Null);
}

#[test]
fn only_the_drivers_own_proof_of_activation_replaces_a_missing_effect() {
    use crate::cua::driver_outcome::normalize_driver_effect;
    let effect = |mut value: Value| {
        normalize_driver_effect(&mut value);
        value.get("effect").cloned()
    };
    for code in [
        "bring_to_front_exact_window_verified",
        "bring_to_front_modal_dialog_verified",
        "bring_to_front_owned_popover_verified",
        "bring_to_front_process_verified",
    ] {
        assert_eq!(
            effect(json!({"status": "activated", "activated": true, "code": code})),
            Some(json!("confirmed")),
            "{code}"
        );
    }
    let verified = "bring_to_front_exact_window_verified";
    for value in [
        json!({"status": "partial", "activated": true, "code": verified}),
        json!({"status": "activated", "activated": false, "code": verified}),
        json!({"status": "activated", "activated": true}),
        json!({"status": "activated", "activated": true, "code": "bring_to_front_exact_window_unverified"}),
        json!({"status": "activated", "activated": true, "code": "click_verified"}),
    ] {
        assert_eq!(effect(value.clone()), None, "{value}");
    }
    assert_eq!(
        effect(json!({"status": "activated", "activated": true, "code": verified, "effect": "unverifiable"})),
        Some(json!("unverifiable")),
        "an effect the driver sends wins"
    );
}

#[test]
fn goat7_sheet_activation_requires_valid_sheet_metadata_after_confirmed_effect() {
    use crate::cua::driver_outcome::{active_sheet_targets_window, sanitize_bring_to_front_envelope};

    let mut missing = json!({
        "result": {"structuredContent": {
            "status": "activated", "activated": true,
            "code": "bring_to_front_exact_window_verified_with_sheet",
            "effect": "confirmed"
        }}
    });
    assert!(sanitize_bring_to_front_envelope(&mut missing, 42, 7));
    assert_eq!(missing["result"]["structuredContent"]["effect"], "unverifiable");

    let mut parent = json!({
        "result": {"structuredContent": {
            "status": "activated", "activated": true,
            "code": "bring_to_front_exact_window_verified_with_sheet",
            "effect": "confirmed",
            "pid": 42, "window_id": 7,
            "active_sheet": {"pid": 50, "window_id": 99, "parent_window_id": 7}
        }}
    });
    assert!(!sanitize_bring_to_front_envelope(&mut parent, 42, 7));
    assert_eq!(parent["result"]["structuredContent"]["effect"], "confirmed");
    assert_eq!(active_sheet_targets_window(
        Some(&parent["result"]["structuredContent"]),
        7
    ), Some(false));

    let mut sheet = json!({
        "result": {"structuredContent": {
            "status": "activated", "activated": true,
            "code": "bring_to_front_exact_window_verified_with_sheet",
            "effect": "confirmed",
            "pid": 42, "window_id": 7,
            "active_sheet": {"pid": 50, "window_id": 7, "parent_window_id": 99}
        }}
    });
    assert!(!sanitize_bring_to_front_envelope(&mut sheet, 42, 7));
    assert_eq!(active_sheet_targets_window(
        Some(&sheet["result"]["structuredContent"]),
        7
    ), Some(true));

    let mut unrelated = json!({
        "result": {"structuredContent": {
            "status": "activated", "activated": true,
            "code": "bring_to_front_exact_window_verified_with_sheet",
            "effect": "confirmed",
            "pid": 42, "window_id": 7,
            "active_sheet": {"pid": 50, "window_id": 99, "parent_window_id": 88}
        }}
    });
    assert!(sanitize_bring_to_front_envelope(&mut unrelated, 42, 7));
    assert_eq!(unrelated["result"]["structuredContent"]["effect"], "unverifiable");
}

#[test]
fn a_confirmed_activation_without_a_code_stands_and_a_contradicted_one_does_not() {
    use crate::cua::driver_outcome::sanitize_bring_to_front_envelope;
    let downgraded = |reply: Value| {
        let mut envelope = json!({"result": {"structuredContent": reply}});
        let changed = sanitize_bring_to_front_envelope(&mut envelope, 42, 7);
        let effect = &envelope["result"]["structuredContent"]["effect"];
        assert_eq!(effect, if changed { "unverifiable" } else { "confirmed" });
        changed
    };
    assert!(!downgraded(json!({"effect": "confirmed", "activated": true})));
    assert!(!downgraded(
        json!({"effect": "confirmed", "activated": true, "pid": 42, "window_id": 7})
    ));
    for contradicted in [
        json!({"effect": "confirmed"}),
        json!({"effect": "confirmed", "activated": false}),
        json!({"effect": "confirmed", "activated": true, "pid": 43}),
        json!({"effect": "confirmed", "activated": true, "window_id": 8}),
        json!({"effect": "confirmed", "activated": true, "active_sheet": {"window_id": 99}}),
        json!({"effect": "confirmed", "activated": true, "status": "failed"}),
        json!({"effect": "confirmed", "activated": true, "code": null}),
        json!({"effect": "confirmed", "activated": true, "code": 7}),
        json!({"effect": "confirmed", "activated": true, "code": "bring_to_front_exact_window_unverified"}),
    ] {
        assert!(downgraded(contradicted.clone()), "{contradicted}");
    }
}

#[test]
fn goat7_sheet_metadata_is_found_in_driver_envelopes_for_lease_invalidation() {
    assert!(CuaAppEngine::result_names_sheet(&json!({
        "result": {"structuredContent": {"active_sheet": {"window_id": 99}}}
    })));
    assert!(CuaAppEngine::result_names_sheet(&json!({
        "result": {"structuredContent": {"opened_surfaces": [{"kind": "sheet"}]}}
    })));
    assert!(CuaAppEngine::result_names_sheet(&json!({
        "active_sheet": {"window_id": 99}
    })));
    assert!(!CuaAppEngine::result_names_sheet(&json!({
        "result": {"structuredContent": {"active_sheet": null}}
    })));
}

#[test]
fn goat7_refusal_payloads_clear_foreground_leases() {
    assert!(CuaAppEngine::refusal_clears_foreground(&json!({
        "refusal": {"refusalCode": "window_not_key"}
    })));
    assert!(CuaAppEngine::refusal_clears_foreground(&json!({
        "refusal": {"code": "panel_key_not_bound"}
    })));
    assert!(!CuaAppEngine::refusal_clears_foreground(&json!({
        "refusal": {"refusalCode": "user_busy"}
    })));
}
