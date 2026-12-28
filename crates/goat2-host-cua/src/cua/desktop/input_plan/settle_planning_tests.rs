use super::*;
#[test]
fn wait_is_disabled_by_default_unless_verify_or_settle_requested() {
    for args in [
        json!({}),
        json!({"verify":false}),
        json!({"fast":true}),
        json!({"waitForSettle":false}),
        json!({"waitForSettle":{},"fast":true}),
        json!({"waitForSettle":true}),
    ] {
        assert_eq!(
            without_window_watch("click", &Map::new(), args.as_object().unwrap())["post_action_wait"],
            "none"
        );
    }
    for args in [
        json!({"verify":true,"fast":true}),
        json!({"settle":true,"fast":true}),
        json!({"waitForSettle":true,"verify":true}),
    ] {
        assert!(
            !without_window_watch("click", &Map::new(), args.as_object().unwrap())
                .contains_key("post_action_wait")
        );
    }
    assert_eq!(
        without_window_watch(
            "click",
            &Map::new(),
            json!({"fast":true,"post_action_wait":"default"})
                .as_object()
                .unwrap()
        )["post_action_wait"],
        "default"
    );
    assert!(
        !without_window_watch("move_cursor", &Map::new(), &Map::new())
            .contains_key("post_action_wait")
    );
}
#[test]
fn hover_scope_and_foreground_grant() {
    let bound = BoundWindow::new(json!({}), 42, 7, "app".into());
    let args =
        json!({"scope":"desktop","fast":true,"settle":true,"foreground":true,"waitForSettle":true});
    let mut f = build_forwarded_input(
        "move_cursor",
        args.as_object().unwrap(),
        &bound,
        Some("tok-1"),
        None,
    );
    assert_eq!(f["target"]["kind"], "window");
    assert_eq!(f["target"]["window_id"], 7);
    for key in [
        "scope",
        "fast",
        "settle",
        "foreground",
        "waitForSettle",
        "delivery_mode",
        "post_action_wait",
        "element_token",
    ] {
        assert!(!f.contains_key(key), "unexpected move_cursor key: {key}");
    }
    apply_foreground_delivery(
        "move_cursor",
        &mut f,
        args.as_object().unwrap(),
        true,
        false,
        true,
    );
    assert!(!f.contains_key("delivery_mode"));
    let mut f = build_forwarded_input("click", args.as_object().unwrap(), &bound, None, None);
    assert!(requests_foreground_delivery(args.as_object().unwrap()));
    apply_foreground_delivery(
        "click",
        &mut f,
        args.as_object().unwrap(),
        false,
        false,
        true,
    );
    assert_eq!(f["delivery_mode"], "background");
    apply_foreground_delivery(
        "click",
        &mut f,
        args.as_object().unwrap(),
        true,
        false,
        true,
    );
    assert_eq!(f["delivery_mode"], "foreground");
}

#[test]
fn input_plan_promotes_modifier_click_under_active_foreground_lease() {
    let bound = BoundWindow::new(json!({}), 42, 7, "com.apple.finder".into());
    let mod_click = json!({"x": 10, "y": 20, "modifiers": ["cmd"]});
    let mod_obj = mod_click.as_object().unwrap();
    assert!(is_modifier_click("click", mod_obj));
    assert!(is_modifier_click("right_click", mod_obj));
    assert!(!is_modifier_click("press_key", mod_obj));

    // Without active foreground lease -> stays background.
    let mut f = build_forwarded_input("click", mod_obj, &bound, None, None);
    apply_foreground_delivery("click", &mut f, mod_obj, true, false, true);
    assert_eq!(f["delivery_mode"], "background");

    // With active lease but without foreground grant -> stays background.
    apply_foreground_delivery("click", &mut f, mod_obj, false, true, true);
    assert_eq!(f["delivery_mode"], "background");

    // With active lease + foreground grant -> promoted to foreground for click & right_click.
    apply_foreground_delivery("click", &mut f, mod_obj, true, true, true);
    assert_eq!(f["delivery_mode"], "foreground");

    let mut rc = build_forwarded_input("right_click", mod_obj, &bound, None, None);
    apply_foreground_delivery("right_click", &mut rc, mod_obj, true, true, true);
    assert_eq!(rc["delivery_mode"], "foreground");

    // Plain click (no modifiers or empty modifiers) stays background even under active lease.
    let plain = json!({"x": 10, "y": 20});
    let mut pf = build_forwarded_input("click", plain.as_object().unwrap(), &bound, None, None);
    apply_foreground_delivery(
        "click",
        &mut pf,
        plain.as_object().unwrap(),
        true,
        true,
        true,
    );
    assert_eq!(pf["delivery_mode"], "background");

    let empty_mods = json!({"x": 10, "y": 20, "modifiers": []});
    let mut ef =
        build_forwarded_input("click", empty_mods.as_object().unwrap(), &bound, None, None);
    apply_foreground_delivery(
        "click",
        &mut ef,
        empty_mods.as_object().unwrap(),
        true,
        true,
        true,
    );
    assert_eq!(ef["delivery_mode"], "background");

    // `send: true` is never promoted to foreground.
    let send_click = json!({"x": 10, "y": 20, "modifiers": ["cmd"], "send": true});
    let mut sf =
        build_forwarded_input("click", send_click.as_object().unwrap(), &bound, None, None);
    apply_foreground_delivery(
        "click",
        &mut sf,
        send_click.as_object().unwrap(),
        true,
        true,
        true,
    );
    assert_eq!(sf["delivery_mode"], "background");
}

#[test]
fn bring_to_front_omits_target_and_set_value_preserves_foreground_delivery_mode() {
    let bound = BoundWindow::new(json!({}), 42, 7, "com.apple.TextEdit".into());
    let front = build_forwarded_input("bring_to_front", &Map::new(), &bound, None, None);
    assert!(
        !front.contains_key("target"),
        "bring_to_front must omit target: {front:?}"
    );
    assert!(!front.contains_key("delivery_mode"));
    assert_eq!(front["pid"], 42);
    assert_eq!(front["window_id"], 7);

    // set_value without foreground keeps delivery_mode absent (respects driver schema)
    let plain_args = json!({"value": "hello"});
    let plain_sv = build_forwarded_input(
        "set_value",
        plain_args.as_object().unwrap(),
        &bound,
        Some("tok-1"),
        None,
    );
    assert!(!plain_sv.contains_key("target"));
    assert!(!plain_sv.contains_key("delivery_mode"));

    // With foreground: true it gets delivery_mode: "foreground" where the running driver's set_value lists the field.
    // One that does not (macOS so far) refuses the call for it (DF-207 / B4).
    let fg_args = json!({"value": "hello", "foreground": true});
    let fg_args = fg_args.as_object().unwrap();
    for (granted, listed, expected) in [
        (true, true, Some("foreground")),
        (true, false, None),
        (false, true, None),
    ] {
        let mut fg_sv = build_forwarded_input("set_value", fg_args, &bound, Some("tok-1"), None);
        assert!(!fg_sv.contains_key("delivery_mode"));
        apply_foreground_delivery("set_value", &mut fg_sv, fg_args, granted, false, listed);
        assert_eq!(fg_sv.get("delivery_mode").and_then(Value::as_str), expected);
    }
}

#[test]
fn set_value_and_right_click_always_forward_window_id_with_element_token() {
    let mut bound = BoundWindow::new(json!({}), 42, 7002, "com.apple.TextEdit".into());
    bound.target_id = "win-2".into();
    bound.control_id = "control".into();

    let sv_args = json!({"value": "hello win 2"});
    let sv = build_forwarded_input(
        "set_value",
        sv_args.as_object().unwrap(),
        &bound,
        Some("tok-win2-textarea"),
        None,
    );
    assert_eq!(sv["pid"], 42);
    assert_eq!(sv["element_token"], "tok-win2-textarea");
    assert_eq!(
        sv.get("window_id"),
        Some(&json!(7002)),
        "DF-201-R1: set_value must always forward bound.window_id alongside element_token: {sv:?}"
    );

    let rc_args = json!({});
    let rc = build_forwarded_input(
        "right_click",
        rc_args.as_object().unwrap(),
        &bound,
        Some("tok-win2-textarea"),
        None,
    );
    assert_eq!(rc["pid"], 42);
    assert_eq!(rc["element_token"], "tok-win2-textarea");
    assert_eq!(
        rc.get("window_id"),
        Some(&json!(7002)),
        "DF-201-R1: right_click must always forward bound.window_id alongside element_token: {rc:?}"
    );

    let prep_args = json!({"elementRef": {"id": 1}, "value": "hello win 2"});
    let prepared = prepare_desktop_input(
        "set_value",
        prep_args.as_object().unwrap(),
        &mut bound,
        &|_, _| Some("tok-win2-textarea".into()),
        None,
        DriverVersions::default(),
    )
    .expect("prepare_desktop_input for set_value");
    assert_eq!(prepared.forwarded["pid"], 42);
    assert_eq!(prepared.forwarded["element_token"], "tok-win2-textarea");
    assert_eq!(
        prepared.forwarded.get("window_id"),
        Some(&json!(7002)),
        "DF-201-R1: prepared set_value must always include window_id: {:?}",
        prepared.forwarded
    );
}

#[test]
fn supports_foreground_delivery_mode_matches_the_driver_schema() {
    for supported in [
        "click",
        "right_click",
        "drag",
        "scroll",
        "type_text",
        "press_key",
    ] {
        assert!(
            supports_foreground_delivery_mode(supported, false),
            "{supported} must support delivery_mode escalation"
        );
    }
    for unsupported in ["move_cursor", "bring_to_front", "launch_app", "invoke_menu"] {
        assert!(
            !supports_foreground_delivery_mode(unsupported, true),
            "{unsupported} must never carry delivery_mode"
        );
    }
    assert!(supports_foreground_delivery_mode("set_value", true));
    assert!(!supports_foreground_delivery_mode("set_value", false));
}
