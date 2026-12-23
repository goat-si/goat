//! Phase 4a-1 (docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md): the host's Labs choice of
//! Pen implementation (HostSettings.penImpl, "go" or "rust"). Since Phase 4b (docs/design/devlog/
//! 2026-12-23-rust-pen-default-go-fallback.md) the default is rust: a settings.json without it reads as rust, rust is not
//! written (an explicit "rust" from the opt-in time still reads), and the go opt-out always is; update_settings carries
//! it only when present, and anything but "go" or "rust" is refused.
use goat2_contracts::{ClientFrame, HostSettings, HostSettingsFile, PenImplChoice};
use serde_json::{Value, json};

#[test]
fn pen_impl_defaults_to_rust_which_is_not_written_and_keeps_the_go_opt_out() {
    let old: HostSettingsFile =
        serde_json::from_value(json!({"version": 1, "settings": {"goatBotAlerts": "off"}}))
            .unwrap();
    assert_eq!(
        old.settings.pen_impl,
        PenImplChoice::Rust,
        "every existing user who never chose"
    );
    let v = serde_json::to_value(&old).unwrap();
    assert_eq!(
        v["settings"].get("penImpl"),
        None,
        "the default rust is not written"
    );
    assert_eq!(
        serde_json::to_value(HostSettings::default())
            .unwrap()
            .get("penImpl"),
        None
    );

    let rust = json!({"version": 1, "settings": {"penImpl": "rust"}});
    let parsed: HostSettingsFile = serde_json::from_value(rust).unwrap();
    assert_eq!(parsed.settings.pen_impl, PenImplChoice::Rust);
    assert_eq!(
        serde_json::to_value(&parsed).unwrap()["settings"].get("penImpl"),
        None
    );

    let go = json!({"version": 1, "settings": {"penImpl": "go"}});
    let parsed: HostSettingsFile = serde_json::from_value(go).unwrap();
    assert_eq!(parsed.settings.pen_impl, PenImplChoice::Go);
    assert_eq!(
        serde_json::to_value(&parsed).unwrap()["settings"]["penImpl"],
        json!("go"),
        "the opt-out is written, or the next start would run rust"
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
