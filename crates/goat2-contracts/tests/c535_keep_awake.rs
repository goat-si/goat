//! C5-35: keep this machine awake while agents work (G6 S5; v1 keepAwakeWhileAgentsWork).
use goat2_contracts::*;

/// A settings.json written before C5-35 reads the v1 default, true.
#[test]
fn an_older_settings_file_keeps_the_machine_awake() {
    let file: HostSettingsFile =
        serde_json::from_value(serde_json::json!({"version": 1, "settings": {}})).unwrap();
    assert!(file.settings.keep_awake_while_agents_work);
    assert!(!file.settings.keep_awake_display);
    assert!(HostSettings::default().keep_awake_while_agents_work);
    assert!(!HostSettings::default().keep_awake_display);
}

#[test]
fn keep_awake_display_round_trips_and_rejects_null_update() {
    let default_json = serde_json::to_value(HostSettings::default()).unwrap();
    assert!(default_json.get("keepAwakeDisplay").is_none());

    let file: HostSettingsFile = serde_json::from_value(serde_json::json!({
        "version": 1,
        "settings": { "keepAwakeDisplay": true }
    }))
    .unwrap();
    assert!(file.settings.keep_awake_display);

    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r1",
        "clientRequestId": "c1",
        "keepAwakeDisplay": true
    }))
    .unwrap();
    assert!(matches!(
        frame,
        ClientFrame::UpdateSettings {
            keep_awake_display: Some(true),
            ..
        }
    ));

    let null_err = serde_json::from_value::<ClientFrame>(serde_json::json!({
        "type": "update_settings",
        "reqId": "r2",
        "clientRequestId": "c2",
        "keepAwakeDisplay": null
    }));
    assert!(null_err.is_err());
}

/// host_status without the capability writes no key (today's bytes), and reads back as false.
#[test]
fn host_status_omits_the_capability_when_false() {
    let text = include_str!("fixtures/host_frame/host_status.json");
    let frame: HostFrame = serde_json::from_str(text).unwrap();
    let HostFrame::HostStatus {
        keep_awake_while_agents_work,
        ..
    } = &frame
    else {
        panic!("host_status")
    };
    assert!(!keep_awake_while_agents_work);
    assert!(!serde_json::to_string(&frame).unwrap().contains("keepAwake"));
    let with: HostFrame = serde_json::from_str(include_str!(
        "fixtures/host_frame/host_status_keep_awake.json"
    ))
    .unwrap();
    let HostFrame::HostStatus {
        keep_awake_while_agents_work,
        ..
    } = with
    else {
        panic!("host_status")
    };
    assert!(keep_awake_while_agents_work);
}
