//! Opt-in guard defaults (owner 2026-12-19): every user-facing safety, input and privacy-curtain
//! guard in GOAT 2 is off until a person turns it on, and turning it on is kept exactly.

use goat2_contracts::{
    ClientFrame, DeviceSettings, DeviceSettingsRequest, HostSettings, HostSettingsFile,
};
use serde_json::{Value, json};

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
    assert!(defaults.protected_apps.is_empty());
    let decoded: DeviceSettings = serde_json::from_str("{}").expect("empty object decodes");
    assert_eq!(decoded, defaults);
}

#[test]
fn device_settings_opt_in_round_trips_camel_case() {
    let opted_in = DeviceSettings {
        block_sensitive_apps: true,
        phone_secure_screen_curtain: true,
        ..DeviceSettings::default()
    };
    let encoded = serde_json::to_string(&opted_in).expect("serialize");
    assert_eq!(
        encoded,
        r#"{"blockSensitiveApps":true,"phoneSecureScreenCurtain":true}"#
    );
    let decoded: DeviceSettings = serde_json::from_str(&encoded).expect("deserialize");
    assert_eq!(decoded, opted_in);
}

/// Protected apps are the person's own choice in Settings > Devices. They travel in the device step
/// alone and are no host setting, so no generic settings write can carry them.
#[test]
fn protected_apps_travel_in_the_device_step_only() {
    let step =
        r#"{"kind":"configure","protectedApps":{"added":["com.example.diary"],"excluded":[]}}"#;
    let request: DeviceSettingsRequest = serde_json::from_str(step).expect("the step decodes");
    assert!(request.changes_setup());
    assert_eq!(serde_json::to_string(&request).expect("serialize"), step);
    let typo = r#"{"kind":"configure","protectedApps":{"add":["com.example.diary"]}}"#;
    assert!(serde_json::from_str::<DeviceSettingsRequest>(typo).is_err());
    let host = serde_json::to_value(HostSettings::default()).expect("serialize");
    assert!(host.get("protectedApps").is_none() && host.get("protectedPhoneApps").is_none());
}

fn check_opt_in(key: &str, enabled: fn(&HostSettings) -> bool) {
    let file = |settings: Value| {
        serde_json::from_value::<HostSettingsFile>(json!({"version":1, "settings":settings}))
    };
    let defaults = HostSettings::default();
    assert!(!enabled(&defaults));
    assert!(!enabled(&file(json!({})).unwrap().settings));
    let feed = serde_json::to_value(defaults).unwrap();
    assert!(feed.get(key).is_none());
    assert!(!enabled(&serde_json::from_value(feed).unwrap()));

    let update = json!({"type":"update_settings", "reqId":"r", "clientRequestId":"c"});
    let without: ClientFrame = serde_json::from_value(update.clone()).unwrap();
    assert!(serde_json::to_value(without).unwrap().get(key).is_none());
    for on in [true, false] {
        let read = file(json!({(key):on})).unwrap();
        assert_eq!(enabled(&read.settings), on);
        let written = serde_json::to_string(&read).unwrap();
        assert_eq!(written.contains(key), on);
        assert_eq!(
            serde_json::from_str::<HostSettingsFile>(&written).unwrap(),
            read
        );

        let mut frame = update.clone();
        frame[key] = json!(on);
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
    for bad in [Value::Null, json!("true"), json!(1)] {
        assert!(file(json!({(key): bad})).is_err(), "{key}={bad}");
        let mut frame = update.clone();
        frame[key] = bad;
        assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    }
}

#[test]
fn vault_fence_requires_explicit_opt_in() {
    check_opt_in("vaultFenceEnabled", |s| s.vault_fence_enabled);
}

#[test]
fn workspace_transfer_guard_requires_explicit_opt_in_in_full_access() {
    check_opt_in("enforceWorkspaceTransferInFullAccess", |s| {
        s.enforce_workspace_transfer_in_full_access
    });
}
