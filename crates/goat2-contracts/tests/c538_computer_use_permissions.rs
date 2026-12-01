//! C5-38: computer-use permissions status (P3-U serves it, G6 shows it).
use goat2_contracts::*;
use serde_json::json;

fn ok() -> serde_json::Value {
    serde_json::from_str(include_str!(
        "fixtures/computer_use_permissions/missing_screen_recording.json"
    ))
    .unwrap()
}

/// "unknown" is a grant value of its own, never read as granted; unknown values from a newer host read back.
#[test]
fn unknown_grants_and_newer_values_round_trip() {
    let mut v = ok();
    v["accessibility"] = "unknown".into();
    let p: ComputerUsePermissions = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(
        p.accessibility,
        ComputerUseGrant::from(ComputerUseGrantKnown::Undetermined)
    );
    assert_ne!(
        p.accessibility,
        ComputerUseGrant::from(ComputerUseGrantKnown::Granted)
    );
    assert_eq!(serde_json::to_value(&p).unwrap(), v);
    let newer: ComputerUsePermissions = serde_json::from_str(include_str!(
        "fixtures/computer_use_permissions/unknown_values.json"
    ))
    .unwrap();
    assert!(serde_json::to_string(&newer).unwrap().contains("freebsd"));
}

/// The host cannot write what a reader refuses, and a refusal never echoes input.
#[test]
fn checked_on_write_and_never_echoed() {
    let mut p: ComputerUsePermissions = serde_json::from_value(ok()).unwrap();
    p.next_step = Some(String::new());
    assert!(serde_json::to_string(&p).is_err());
    let mut v = ok();
    v["panes"]["accessibility"]["url"] = "SECRET PANE".into();
    let err = serde_json::from_value::<ComputerUsePermissions>(v)
        .unwrap_err()
        .to_string();
    assert!(!err.contains("SECRET"), "{err}");
}

/// host_status without the capability writes no key (today's bytes) and reads back as false.
#[test]
fn host_status_omits_the_capability_when_false() {
    let frame: HostFrame =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    assert!(
        !serde_json::to_string(&frame)
            .unwrap()
            .contains("computerUsePermissions")
    );
    let with: HostFrame = serde_json::from_str(include_str!(
        "fixtures/host_frame/host_status_computer_use_permissions.json"
    ))
    .unwrap();
    let HostFrame::HostStatus {
        computer_use_permissions,
        ..
    } = with
    else {
        panic!()
    };
    assert!(computer_use_permissions);
    let _ = json!(null);
}

#[test]
fn next_step_is_required_and_nullable() {
    let mut value = ok();
    value["nextStep"] = json!(null);
    assert!(serde_json::from_value::<ComputerUsePermissions>(value.clone()).is_ok());
    let schema = jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<
        ComputerUsePermissions,
    >())
    .unwrap();
    assert!(schema.is_valid(&value));
    let value: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/invalid/computer_use_permissions/missing_next_step.json"
    ))
    .unwrap();
    assert!(!schema.is_valid(&value));
    assert!(serde_json::from_value::<ComputerUsePermissions>(value).is_err());
}

#[test]
fn helper_status_and_toggle_fields_are_additive_and_validated() {
    let schema = jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<
        ComputerUsePermissions,
    >())
    .unwrap();
    // Existing wire payload without new fields stays valid.
    assert!(schema.is_valid(&ok()));

    for source in [
        "shared_goat1_nightly",
        "shared_goat1",
        "installed",
        "bundled",
    ] {
        let mut v = ok();
        v["enabled"] = json!(true);
        v["helperSource"] = json!(source);
        v["helperPath"] = json!(
            "/Users/me/.goat/desktop-nightly/userdata/computer-use-helper/GOAT Computer Use.app"
        );
        v["showInFinderPath"] = v["helperPath"].clone();
        v["needsRestart"] = json!(false);
        v["diagnosticReason"] = json!("adopted GOAT 1 helper");
        assert!(schema.is_valid(&v), "{source}");
        let parsed: ComputerUsePermissions = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), v);
    }

    // Null on optional helper fields is rejected without echoing secrets.
    for field in [
        "enabled",
        "helperSource",
        "helperPath",
        "showInFinderPath",
        "needsRestart",
        "diagnosticReason",
    ] {
        let mut v = ok();
        v[field] = json!(null);
        assert!(
            serde_json::from_value::<ComputerUsePermissions>(v).is_err(),
            "{field}"
        );
    }

    // Control characters in paths / diagnostics are rejected without echoing input.
    let mut bad_path = ok();
    bad_path["helperPath"] = json!("/tmp/SECRET\nLINE");
    let err = serde_json::from_value::<ComputerUsePermissions>(bad_path)
        .unwrap_err()
        .to_string();
    assert!(!err.contains("SECRET"), "{err}");

    // HostSettings.computerUseEnabled defaults to true on older settings files.
    let old_file: HostSettingsFile =
        serde_json::from_value(json!({"version": 1, "settings": {}})).unwrap();
    assert!(old_file.settings.computer_use_enabled);
    assert!(HostSettings::default().computer_use_enabled);

    // update_settings accepts computerUseEnabled bool and rejects null.
    let update: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "r1",
        "clientRequestId": "c1",
        "computerUseEnabled": false
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(&update).unwrap()["computerUseEnabled"],
        json!(false)
    );
    assert!(
        serde_json::from_value::<ClientFrame>(json!({
            "type": "update_settings",
            "reqId": "r1",
            "clientRequestId": "c1",
            "computerUseEnabled": null
        }))
        .is_err()
    );
}

#[test]
fn helper_unreachable_readiness_and_cursor_settings_round_trip() {
    let schema = jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<
        ComputerUsePermissions,
    >())
    .unwrap();
    let mut v = ok();
    v["state"] = json!("helper_unreachable");
    v["accessibility"] = json!("unknown");
    v["screenRecording"] = json!("unknown");
    v["nextStep"] = json!("Helper did not answer. Quit and reopen GOAT 2, then check again.");
    v["diagnosticReason"] = json!("helper exited before answering hello");
    assert!(schema.is_valid(&v));
    let parsed: ComputerUsePermissions = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(
        parsed.state,
        ComputerUseReadiness::from(ComputerUseReadinessKnown::HelperUnreachable)
    );
    assert_eq!(serde_json::to_value(&parsed).unwrap(), v);

    // Older settings files default cursor fields cleanly.
    let old_file: HostSettingsFile =
        serde_json::from_value(json!({"version": 1, "settings": {}})).unwrap();
    assert!(old_file.settings.show_agent_cursor);
    assert_eq!(
        old_file.settings.cursor_name_label,
        CursorNameLabel::Minimal
    );
    assert!(old_file.settings.cursor_window_border);

    // update_settings accepts cursor fields and rejects null.
    let update: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "r2",
        "clientRequestId": "c2",
        "showAgentCursor": false,
        "cursorNameLabel": "always",
        "cursorWindowBorder": false
    }))
    .unwrap();
    let serialized = serde_json::to_value(&update).unwrap();
    assert_eq!(serialized["showAgentCursor"], json!(false));
    assert_eq!(serialized["cursorNameLabel"], json!("always"));
    assert_eq!(serialized["cursorWindowBorder"], json!(false));

    for field in ["showAgentCursor", "cursorNameLabel", "cursorWindowBorder"] {
        assert!(
            serde_json::from_value::<ClientFrame>(json!({
                "type": "update_settings",
                "reqId": "r3",
                "clientRequestId": "c3",
                field: null
            }))
            .is_err(),
            "{field} must reject null"
        );
    }
}
