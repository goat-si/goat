use super::*;

#[test]
fn device_summary_physical_meta_round_trips_and_omits_none_fields() {
    let sim = DeviceSummary {
        host_id: LOCAL_DEVICE_HOST_ID.into(),
        id: "SIM-1".into(),
        platform: DevicePlatform::Ios,
        name: "iPhone 16".into(),
        version: "18.0".into(),
        booted: true,
        physical: false,
        transport: None,
        paused: None,
        allow_control: None,
        locked: None,
        wait_auth: None,
    };
    let sim_json = serde_json::to_value(&sim).unwrap();
    assert!(sim_json.get("transport").is_none());
    assert!(sim_json.get("paused").is_none());
    assert!(sim_json.get("allowControl").is_none());
    assert!(sim_json.get("locked").is_none());
    assert!(sim_json.get("waitAuth").is_none());

    let phys = DeviceSummary {
        host_id: LOCAL_DEVICE_HOST_ID.into(),
        id: "UDID-1".into(),
        platform: DevicePlatform::Ios,
        name: "Jun's iPhone".into(),
        version: "27.0".into(),
        booted: true,
        physical: true,
        transport: Some("wifi".into()),
        paused: Some(false),
        allow_control: Some(true),
        locked: Some(false),
        wait_auth: Some(DeviceWaitAuth {
            reason: "Face ID".into(),
            thread_id: Some("thr-1".into()),
            generation: 0,
        }),
    };
    let phys_json = serde_json::to_value(&phys).unwrap();
    assert_eq!(phys_json["transport"], "wifi");
    assert_eq!(phys_json["paused"], false);
    assert_eq!(phys_json["allowControl"], true);
    assert_eq!(phys_json["locked"], false);
    assert_eq!(phys_json["waitAuth"]["reason"], "Face ID");
    assert_eq!(phys_json["waitAuth"]["threadId"], "thr-1");
    let decoded: DeviceSummary = serde_json::from_value(phys_json).unwrap();
    assert_eq!(decoded, phys);
}
