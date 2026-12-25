//! `vaultFenceEnabled`: agents start behind the Vault fence only after a person turned it on.

use goat2_contracts::{ClientFrame, HostSettings, HostSettingsFile};
use serde_json::{Value, json};

const KEY: &str = "vaultFenceEnabled";

fn file(settings: Value) -> Result<HostSettingsFile, serde_json::Error> {
    serde_json::from_value(json!({"version": 1, "settings": settings}))
}

#[test]
fn it_is_off_by_default_and_then_costs_no_bytes() {
    assert!(!HostSettings::default().vault_fence_enabled);
    assert!(!file(json!({})).unwrap().settings.vault_fence_enabled);

    // A feed without the key, of this host while off or of an older one, reads as off.
    let feed = serde_json::to_value(HostSettings::default()).unwrap();
    assert!(feed.get(KEY).is_none());
    let read: HostSettings = serde_json::from_value(feed).unwrap();
    assert!(!read.vault_fence_enabled);
}

#[test]
fn both_values_survive_the_settings_file() {
    for on in [true, false] {
        let read = file(json!({KEY: on})).unwrap();
        assert_eq!(read.settings.vault_fence_enabled, on);
        let written = serde_json::to_string(&read).unwrap();
        assert_eq!(written.contains(KEY), on);
        let again: HostSettingsFile = serde_json::from_str(&written).unwrap();
        assert_eq!(again, read);
    }
}

#[test]
fn a_value_that_is_no_boolean_makes_the_file_unreadable() {
    for bad in [Value::Null, json!("true"), json!(1)] {
        assert!(file(json!({KEY: bad})).is_err(), "{bad}");
    }
}

#[test]
fn update_settings_carries_it_absent_only() {
    let frame = json!({"type": "update_settings", "reqId": "r", "clientRequestId": "c"});
    let without: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert!(serde_json::to_value(without).unwrap().get(KEY).is_none());
    for on in [true, false] {
        let mut frame = frame.clone();
        frame[KEY] = json!(on);
        let read: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), frame);
    }
    for bad in [Value::Null, json!("true"), json!(1)] {
        let mut frame = frame.clone();
        frame[KEY] = bad;
        assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    }
}
