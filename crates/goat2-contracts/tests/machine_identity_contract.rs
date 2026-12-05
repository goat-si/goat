//! Part 10 first run and account menu (lane goat2_p10_owner_ui): "identity_read", "identity_set", their result
//! and the "machineIdentity" host capability (PRD part10 identity.md "세 가지 이름", "첫 실행").

use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, IdentityAccountMode, MachineIdentity, SharedNameReason,
    TailscaleState,
};
use serde_json::json;

fn validator_for<T: schemars::JsonSchema>() -> jsonschema::Validator {
    let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

#[test]
fn identity_frames_are_closed_and_roundtrip() {
    let validator = validator_for::<ClientFrame>();
    for mut frame in [
        json!({"type": "identity_read", "reqId": "r1", "clientRequestId": "c1"}),
        json!({"type": "identity_set", "reqId": "r2", "clientRequestId": "c2"}),
        json!({"type": "identity_set", "reqId": "r3", "clientRequestId": "c3", "ownerName": "병준", "machineName": "home-mac"}),
    ] {
        assert!(validator.is_valid(&frame), "schema rejected {frame}");
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).expect("decode");
        assert!(parsed.client_request_id().is_some(), "{frame} is a command");
        assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
        frame["unknown_sentinel"] = json!(1);
        assert!(!validator.is_valid(&frame));
        assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    }
    // A machine name Pen cannot take never reaches the host as valid wire.
    let bad = json!({"type": "identity_set", "reqId": "r", "clientRequestId": "c", "machineName": "Home Mac"});
    assert!(!validator.is_valid(&bad));
    // null is not "keep the value".
    let null =
        json!({"type": "identity_set", "reqId": "r", "clientRequestId": "c", "ownerName": null});
    assert!(serde_json::from_value::<ClientFrame>(null).is_err());
}

#[test]
fn the_identity_result_names_the_anonymous_tailscale_only_state() {
    let identity = MachineIdentity {
        owner_name: None,
        machine_name: Some("cursor".into()),
        suggested_owner_name: Some("Jun Kim".into()),
        suggested_machine_name: None,
        shared_name: Some(SharedNameReason::ImageHostname),
        account: IdentityAccountMode::Anonymous,
        tailscale: TailscaleState::Running,
        machines: 3,
        needs_confirmation: true,
    };
    let value = CommandValue {
        identity: Some(Box::new(identity.clone())),
        ..CommandValue::default()
    };
    let wire = serde_json::to_value(&value).unwrap();
    assert_eq!(
        wire,
        json!({"identity": {
            "machineName": "cursor",
            "suggestedOwnerName": "Jun Kim",
            "sharedName": "image_hostname",
            "account": "anonymous",
            "tailscale": "running",
            "machines": 3,
            "needsConfirmation": true
        }})
    );
    assert_eq!(
        serde_json::from_value::<CommandValue>(wire.clone()).unwrap(),
        value
    );
    let validator = validator_for::<MachineIdentity>();
    assert!(validator.is_valid(&wire["identity"]));
    let mut extra = wire["identity"].clone();
    extra["signedIn"] = json!(true);
    assert!(serde_json::from_value::<MachineIdentity>(extra).is_err());
}

#[test]
fn host_status_names_the_machine_identity_switch() {
    let schema = serde_json::to_string(&schemars::schema_for!(HostFrame)).unwrap();
    assert!(schema.contains("\"machineIdentity\""));
}
