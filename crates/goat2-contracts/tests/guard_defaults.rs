//! Opt-in guard defaults (owner 2026-12-19): every user-facing safety, input and privacy-curtain
//! guard in GOAT 2 is off until a person turns it on, and turning it on is kept exactly.

use goat2_contracts::{DeviceSettings, HostSettings, HostSettingsFile};

#[test]
fn host_settings_default_strict_input_guards_off() {
    assert!(!HostSettings::default().cua_strict_input_guards);
    let empty: HostSettingsFile =
        serde_json::from_str(r#"{"version":1,"settings":{}}"#).expect("older file reads");
    assert!(!empty.settings.cua_strict_input_guards);
    let wire: HostSettings = serde_json::from_value(
        serde_json::to_value(HostSettings::default())
            .map(|mut v| {
                v.as_object_mut().map(|o| o.remove("cuaStrictInputGuards"));
                v
            })
            .expect("serializes"),
    )
    .expect("settings without the field decode");
    assert!(!wire.cua_strict_input_guards);
}

#[test]
fn host_settings_explicit_strict_input_guards_opt_in_is_kept() {
    let read: HostSettingsFile =
        serde_json::from_str(r#"{"version":1,"settings":{"cuaStrictInputGuards":true}}"#)
            .expect("opted-in file reads");
    assert!(read.settings.cua_strict_input_guards);
    let encoded = serde_json::to_value(&read.settings).expect("serializes");
    assert_eq!(encoded["cuaStrictInputGuards"], serde_json::json!(true));
}

#[test]
fn device_settings_guards_default_off() {
    let defaults = DeviceSettings::default();
    assert!(!defaults.block_sensitive_apps);
    assert!(!defaults.phone_secure_screen_curtain);
    let decoded: DeviceSettings = serde_json::from_str("{}").expect("empty object decodes");
    assert_eq!(decoded, defaults);
}

#[test]
fn device_settings_opt_in_round_trips_camel_case() {
    let opted_in = DeviceSettings {
        block_sensitive_apps: true,
        phone_secure_screen_curtain: true,
    };
    let encoded = serde_json::to_string(&opted_in).expect("serialize");
    assert_eq!(
        encoded,
        r#"{"blockSensitiveApps":true,"phoneSecureScreenCurtain":true}"#
    );
    let decoded: DeviceSettings = serde_json::from_str(&encoded).expect("deserialize");
    assert_eq!(decoded, opted_in);
}
