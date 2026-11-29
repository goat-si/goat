use goat2_contracts::{ClientFrame, HostSettings, HostSettingsFile};
use serde_json::{Value, json};

#[test]
fn new_worktrees_start_from_origin_defaults_true_and_round_trips() {
    // An older settings.json (no field) reads as true, like v1's decoding default.
    let old: HostSettingsFile =
        serde_json::from_value(json!({"version": 1, "settings": {"goatBotAlerts": "off"}}))
            .unwrap();
    let v = serde_json::to_value(&old).unwrap();
    assert_eq!(v["settings"]["newWorktreesStartFromOrigin"], json!(true));
    assert_eq!(
        serde_json::to_value(HostSettings::default()).unwrap()["newWorktreesStartFromOrigin"],
        json!(true)
    );
    let off = json!({"version": 1, "settings": {"goatBotAlerts": "off", "newWorktreesStartFromOrigin": false}});
    let parsed: HostSettingsFile = serde_json::from_value(off.clone()).unwrap();
    let back = serde_json::to_value(parsed).unwrap();
    assert_eq!(
        back["settings"]["goatBotAlerts"],
        off["settings"]["goatBotAlerts"]
    );
    assert_eq!(
        back["settings"]["newWorktreesStartFromOrigin"],
        json!(false)
    );
}

#[test]
fn update_settings_carries_the_flag_absent_only() {
    let frame = json!({"type": "update_settings", "reqId": "r", "clientRequestId": "c", "newWorktreesStartFromOrigin": false});
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    for bad in [Value::Null, json!("false"), json!(0)] {
        let mut f = frame.clone();
        f["newWorktreesStartFromOrigin"] = bad.clone();
        assert!(
            serde_json::from_value::<ClientFrame>(f).is_err(),
            "accepted {bad}"
        );
    }
    for bad in [Value::Null, json!("true")] {
        let file = json!({"version": 1, "settings": {"newWorktreesStartFromOrigin": bad}});
        assert!(
            serde_json::from_value::<HostSettingsFile>(file).is_err(),
            "settings accepted {bad}"
        );
    }
}
