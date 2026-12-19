//! Phase 4a-1 (docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md): the host's Labs choice of
//! Pen implementation (HostSettings.penImpl, "go" or "rust", default go). A settings.json without it reads as go and
//! a go choice is not written, so an older build that rewrites the file reads it the same; update_settings carries it
//! only when present, and anything but "go" or "rust" is refused.
use goat2_contracts::{ClientFrame, HostSettings, HostSettingsFile};
use serde_json::{Value, json};

#[test]
fn pen_impl_defaults_to_go_is_not_written_when_go_and_round_trips_rust() {
    let old: HostSettingsFile =
        serde_json::from_value(json!({"version": 1, "settings": {"goatBotAlerts": "off"}}))
            .unwrap();
    let v = serde_json::to_value(&old).unwrap();
    assert_eq!(
        v["settings"].get("penImpl"),
        None,
        "the default go is not written"
    );
    assert_eq!(
        serde_json::to_value(HostSettings::default())
            .unwrap()
            .get("penImpl"),
        None
    );

    let rust = json!({"version": 1, "settings": {"penImpl": "rust"}});
    let parsed: HostSettingsFile = serde_json::from_value(rust).unwrap();
    assert_eq!(
        serde_json::to_value(&parsed).unwrap()["settings"]["penImpl"],
        json!("rust")
    );

    let go = json!({"version": 1, "settings": {"penImpl": "go"}});
    let parsed: HostSettingsFile = serde_json::from_value(go).unwrap();
    assert_eq!(
        serde_json::to_value(&parsed).unwrap()["settings"].get("penImpl"),
        None
    );
    for bad in [Value::Null, json!("Rust"), json!("auto"), json!(true)] {
        let file = json!({"version": 1, "settings": {"penImpl": bad}});
        assert!(
            serde_json::from_value::<HostSettingsFile>(file).is_err(),
            "settings accepted {bad}"
        );
    }
}

#[test]
fn update_settings_carries_pen_impl_absent_only() {
    for choice in ["go", "rust"] {
        let frame = json!({"type": "update_settings", "reqId": "r", "clientRequestId": "c", "penImpl": choice});
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
    let frame =
        json!({"type": "update_settings", "reqId": "r", "clientRequestId": "c", "penImpl": "rust"});
    for bad in [Value::Null, json!("RUST"), json!(""), json!(1)] {
        let mut f = frame.clone();
        f["penImpl"] = bad.clone();
        assert!(
            serde_json::from_value::<ClientFrame>(f).is_err(),
            "accepted {bad}"
        );
    }
}
