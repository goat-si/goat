use goat2_contracts::{ClientFrame, CommandValue, HostFrame, codegen};
use serde_json::json;

#[test]
fn older_host_status_defaults_to_unsupported_capability() {
    let old: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let frame: HostFrame = serde_json::from_value(old.clone()).unwrap();
    assert!(matches!(
        &frame,
        HostFrame::HostStatus {
            storage_measure: false,
            ..
        }
    ));
    assert!(
        serde_json::to_value(frame)
            .unwrap()
            .get("storageMeasure")
            .is_none()
    );
    let mut current = old;
    current["storageMeasure"] = json!(true);
    let frame: HostFrame = serde_json::from_value(current.clone()).unwrap();
    assert!(matches!(
        &frame,
        HostFrame::HostStatus {
            storage_measure: true,
            ..
        }
    ));
    assert!(
        jsonschema::validator_for(&codegen::schema_value::<HostFrame>())
            .unwrap()
            .is_valid(&current)
    );
}

#[test]
fn request_is_closed_and_requires_valid_ids() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    let good = json!({"type":"measure_storage","reqId":"r","clientRequestId":"c"});
    let frame: ClientFrame = serde_json::from_value(good.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), good);
    assert!(schema.is_valid(&good));
    for bad in [
        json!({"type":"measure_storage","reqId":"r"}),
        json!({"type":"measure_storage","reqId":"","clientRequestId":"c"}),
        json!({"type":"measure_storage","reqId":"r","clientRequestId":"c","extra":true}),
    ] {
        assert!(serde_json::from_value::<ClientFrame>(bad.clone()).is_err());
        assert!(!schema.is_valid(&bad));
    }
}

#[test]
fn measurement_roundtrips_and_rejects_invalid_values() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap();
    for status in ["complete", "partial", "unsupported"] {
        let value = json!({"type":"command_result", "reqId":"r", "ok":true,
            "value":{"storageMeasurement":{"status":status,"categories":{"cache":12},
                "threads":{"t":4},"totalBytes":null,"recoverableBytes":4}}});
        let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap(), value);
        assert!(schema.is_valid(&value));
        for (field, bad) in [
            ("status", json!("unknown")),
            ("totalBytes", json!(-1)),
            ("categories", json!({"cache": -1})),
        ] {
            let mut invalid = value.clone();
            invalid["value"]["storageMeasurement"][field] = bad;
            assert!(serde_json::from_value::<HostFrame>(invalid.clone()).is_err());
            assert!(!schema.is_valid(&invalid));
        }
    }
    assert!(
        serde_json::to_value(CommandValue::default())
            .unwrap()
            .get("storageMeasurement")
            .is_none()
    );
}
