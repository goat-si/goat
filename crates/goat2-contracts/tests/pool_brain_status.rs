//! host_status.poolBrain and pool_primary_set (W2-Pool Step 3): the wire shape clients read and send, closed
//! frames, Auto as an absent machine, and ids a MachineRef refuses.

use goat2_contracts::{
    ClientFrame, CommandValue, PoolBrainStatus, PoolFailoverNotice, PoolPrimaryResult,
};
use serde_json::json;

fn validator() -> jsonschema::Validator {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

#[test]
fn pool_brain_status_wire_shape() {
    let status = PoolBrainStatus::new(
        "m-b",
        Some("m-home"),
        Some("m-home"),
        Some("m-b"),
        Some(PoolFailoverNotice {
            id: "m-home:4".into(),
            sleeping_machine: "m-home".into(),
            answered_by: Some("m-b".into()),
        }),
    )
    .unwrap();
    let wire = serde_json::to_value(&status).unwrap();
    assert_eq!(
        wire,
        json!({
            "machine": "m-b",
            "primarySet": "m-home",
            "primary": "m-home",
            "answering": "m-b",
            "failover": {"id": "m-home:4", "sleepingMachine": "m-home", "answeredBy": "m-b"}
        })
    );
    assert_eq!(
        serde_json::from_value::<PoolBrainStatus>(wire).unwrap(),
        status
    );
    let auto = PoolBrainStatus::new("m-b", None, None, None, None).unwrap();
    assert_eq!(
        serde_json::to_value(&auto).unwrap(),
        json!({"machine": "m-b"})
    );
    assert!(
        serde_json::from_value::<PoolBrainStatus>(json!({"machine": "m-b", "primarySet": null}))
            .is_err()
    );
    assert!(serde_json::from_value::<PoolBrainStatus>(json!({"machine": "bad id"})).is_err());
    // The schema says what serde reads: a null failover is refused by both.
    let schema = serde_json::to_value(schemars::schema_for!(PoolBrainStatus)).unwrap();
    let status_schema = jsonschema::validator_for(&schema).unwrap();
    let null_failover = json!({"machine": "m-b", "failover": null});
    assert!(serde_json::from_value::<PoolBrainStatus>(null_failover.clone()).is_err());
    assert!(
        !status_schema.is_valid(&null_failover),
        "schema accepted a null failover"
    );
    assert!(status_schema.is_valid(&json!({"machine": "m-b"})));
}

#[test]
fn ids_a_machine_ref_refuses_are_left_out() {
    assert_eq!(PoolBrainStatus::new("bad id", None, None, None, None), None);
    let status = PoolBrainStatus::new(
        "m-b",
        Some("bad id"),
        Some(""),
        Some("m c"),
        Some(PoolFailoverNotice {
            id: "x".into(),
            sleeping_machine: "bad id".into(),
            answered_by: None,
        }),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        json!({"machine": "m-b"})
    );
}

#[test]
fn pool_primary_set_frames() {
    let named =
        json!({"type": "pool_primary_set", "reqId": "r", "clientRequestId": "c", "primary": "m-b"});
    let auto = json!({"type": "pool_primary_set", "reqId": "r", "clientRequestId": "c"});
    for frame in [&named, &auto] {
        assert!(validator().is_valid(frame), "{frame}");
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(parsed.client_request_id(), Some("c"));
        assert_eq!(&serde_json::to_value(&parsed).unwrap(), frame);
    }
    match serde_json::from_value(named).unwrap() {
        ClientFrame::PoolPrimarySet { primary, .. } => assert_eq!(primary.as_deref(), Some("m-b")),
        other => panic!("{other:?}"),
    }
    for bad in [
        json!({"type": "pool_primary_set", "reqId": "r", "clientRequestId": "c", "primary": null}),
        json!({"type": "pool_primary_set", "reqId": "r", "clientRequestId": "c", "primary": "Home Mac"}),
        json!({"type": "pool_primary_set", "reqId": "r", "clientRequestId": "c", "primary": ""}),
        json!({"type": "pool_primary_set", "reqId": "r", "clientRequestId": "c", "extra": 1}),
        json!({"type": "pool_primary_set", "reqId": "r"}),
    ] {
        let err = serde_json::from_value::<ClientFrame>(bad.clone()).unwrap_err();
        assert_eq!(err.to_string(), "invalid client frame", "{bad}");
        assert!(!validator().is_valid(&bad), "schema accepted {bad}");
    }
}

#[test]
fn pool_primary_result_rides_on_command_value() {
    let value = CommandValue {
        pool_primary: Some(Box::new(PoolPrimaryResult {
            primary_set: Some("m-b".into()),
        })),
        ..CommandValue::default()
    };
    let wire = serde_json::to_value(&value).unwrap();
    assert_eq!(wire["poolPrimary"], json!({"primarySet": "m-b"}));
    let auto = CommandValue {
        pool_primary: Some(Box::new(PoolPrimaryResult::default())),
        ..CommandValue::default()
    };
    assert_eq!(
        serde_json::to_value(&auto).unwrap()["poolPrimary"],
        json!({})
    );
}
