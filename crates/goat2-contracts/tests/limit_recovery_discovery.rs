use goat2_contracts::HostFrame;
use serde_json::json;

#[test]
fn host_status_recovery_capability_is_optional_and_round_trips() {
    let mut old: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let status: HostFrame = serde_json::from_value(old.clone()).unwrap();
    assert!(
        serde_json::to_value(status)
            .unwrap()
            .get("limitRecoveryCommands")
            .is_none()
    );
    old["limitRecoveryCommands"] = json!(true);
    assert!(
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>())
            .unwrap()
            .is_valid(&old)
    );
    let status: HostFrame = serde_json::from_value(old).unwrap();
    assert_eq!(
        serde_json::to_value(status).unwrap()["limitRecoveryCommands"],
        true
    );
}
