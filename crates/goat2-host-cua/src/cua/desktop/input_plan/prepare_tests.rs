use super::*;

fn bound() -> BoundWindow {
    let mut b = BoundWindow::new(
        json!({"id": "target", "kind": "app", "environmentId": "env", "runId": "r", "turnId": "t", "generation": 0}),
        42,
        7,
        "org.example.Editor".into(),
    );
    b.control_id = "control".into();
    b
}

fn plan(method: &str, args: Value, version: &str) -> Result<PreparedInput, Box<ScreenRunError>> {
    let mut b = bound();
    prepare_desktop_input(
        method,
        args.as_object().unwrap(),
        &mut b,
        &|_, _| None,
        None,
        DriverVersions {
            version,
            minimum_version: Some("0.38.0-goat.16"),
        },
    )
}

// v1 DesktopTargetHost.inputOptions.test.ts:125-162
#[test]
fn held_keys_forward_duration_only_at_or_above_the_minimum_driver_version() {
    for version in ["0.38.0-goat.15", "0.38.0-goat.9", "not-a-version"] {
        let error = plan("press_key", json!({"key": "a", "holdMs": 123}), version).unwrap_err();
        assert_eq!(error.code, "unsupported", "{version}");
        assert!(!error.effect_started, "{version}");
    }
    for version in [
        "0.38.0-goat.16",
        "0.38.0-goat.17",
        "0.38.0-goat.20",
        "0.38.0-goat.100",
    ] {
        let forwarded = plan("press_key", json!({"key": "a", "holdMs": 123}), version)
            .unwrap()
            .forwarded;
        assert_eq!(forwarded["key"], "a", "{version}");
        assert_eq!(forwarded["duration_ms"], 123, "{version}");
        assert!(!forwarded.contains_key("holdMs"), "{version}");
    }
}

// v1 DesktopTargetHost.inputOptions.test.ts:301-336
#[test]
fn only_press_key_forwards_an_explicit_foreground_delivery() {
    let forwarded =
        |method: &str, args: Value| plan(method, args, "0.38.0-goat.16").unwrap().forwarded;
    assert_eq!(
        forwarded(
            "press_key",
            json!({"key": "a", "delivery_mode": "foreground"})
        )["delivery_mode"],
        "foreground"
    );
    let held = forwarded(
        "press_key",
        json!({"key": "a", "holdMs": 50, "delivery_mode": "foreground"}),
    );
    assert_eq!(held["duration_ms"], 50);
    assert_eq!(held["delivery_mode"], "foreground");
    for (method, args) in [
        ("press_key", json!({"key": "a"})),
        ("press_key", json!({"key": "a", "delivery_mode": "bogus"})),
        (
            "press_key",
            json!({"key": "a", "send": true, "delivery_mode": "foreground"}),
        ),
        (
            "click",
            json!({"x": 1, "y": 1, "delivery_mode": "foreground"}),
        ),
    ] {
        assert_eq!(
            forwarded(method, args.clone())["delivery_mode"],
            "background",
            "{method} {args}"
        );
    }
}

// The pinned driver supports no held keys (v1 KEY_HOLD_DRIVER_VERSION undefined).
#[test]
fn the_pinned_driver_refuses_held_keys() {
    let mut b = bound();
    let error = prepare_desktop_input(
        "press_key",
        json!({"key": "a", "holdMs": 10}).as_object().unwrap(),
        &mut b,
        &|_, _| None,
        None,
        DriverVersions::default(),
    )
    .unwrap_err();
    assert_eq!(error.code, "unsupported");
}

#[test]
fn named_actions_resolve_exact_alias_and_displayed_names() {
    let row = |actions: &[&str]| DesktopRow {
        raw_actions: Some(actions.iter().map(|a| (*a).to_owned()).collect()),
        ..DesktopRow::default()
    };
    let r = row(&[
        "AXPress",
        "Name:Move Next\nTarget:one",
        "Name:Move Next\nTarget:two",
    ]);
    assert_eq!(
        validate_named_action(Some(&json!("press")), Some(&r))
            .unwrap()
            .as_deref(),
        Some("press")
    );
    assert_eq!(
        validate_named_action(Some(&json!("AXPress")), Some(&r))
            .unwrap()
            .as_deref(),
        Some("press")
    );
    let ambiguous = validate_named_action(Some(&json!("move next")), Some(&r)).unwrap_err();
    assert!(ambiguous.next_step.is_empty() || !ambiguous.code.is_empty());
    assert_eq!(ambiguous.code, "invalid_argument");
    let missing = validate_named_action(Some(&json!("open")), Some(&r)).unwrap_err();
    assert_eq!(missing.code, "invalid_argument");
    assert_eq!(validate_named_action(None, Some(&r)).unwrap(), None);
}

#[test]
fn owner_privacy_agent_arguments_cannot_opt_into_live_control() {
    let args = json!({"owner_input":true, "ownerInput":true, "_input_origin":"human"});
    for method in ["type_text", "press_key", "click", "set_value"] {
        let forwarded =
            build_forwarded_input(method, args.as_object().unwrap(), &bound(), None, None);
        assert!(!forwarded.contains_key("owner_input"), "{method}");
        assert!(!forwarded.contains_key("ownerInput"), "{method}");
        assert!(!forwarded.contains_key("_input_origin"), "{method}");
    }
}
