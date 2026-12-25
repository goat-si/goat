//! `compact_storage`, `value.storageCompaction` and `host_status.storageCompact`.
use goat2_contracts::{ClientFrame, CommandValue, HostFrame, StorageCompaction, codegen};
use serde_json::json;

#[test]
fn older_host_status_has_no_compaction_capability() {
    let old: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let frame: HostFrame = serde_json::from_value(old.clone()).unwrap();
    assert!(matches!(
        &frame,
        HostFrame::HostStatus {
            storage_compact: false,
            ..
        }
    ));
    assert!(
        serde_json::to_value(frame)
            .unwrap()
            .get("storageCompact")
            .is_none()
    );
    let mut current = old;
    current["storageCompact"] = json!(true);
    let frame: HostFrame = serde_json::from_value(current.clone()).unwrap();
    assert!(matches!(
        &frame,
        HostFrame::HostStatus {
            storage_compact: true,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(frame).unwrap(), current);
    assert!(
        jsonschema::validator_for(&codegen::schema_value::<HostFrame>())
            .unwrap()
            .is_valid(&current)
    );
}

#[test]
fn request_is_closed_with_optional_dry_run_and_bounded_days() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    for good in [
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c"}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","dryRun":true}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","minIdleDays":0}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","dryRun":false,"minIdleDays":3650}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","dryRun":true,"buildOutputs":true}),
    ] {
        let frame: ClientFrame = serde_json::from_value(good.clone()).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap(), good);
        assert!(schema.is_valid(&good), "{good}");
    }
    let frame: ClientFrame = serde_json::from_value(
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","dryRun":true,"minIdleDays":3}),
    )
    .unwrap();
    assert!(matches!(
        frame,
        ClientFrame::CompactStorage {
            dry_run: Some(true),
            min_idle_days: Some(3),
            ..
        }
    ));
    for bad in [
        json!({"type":"compact_storage","reqId":"r"}),
        json!({"type":"compact_storage","reqId":"","clientRequestId":"c"}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","extra":true}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","dryRun":null}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","dryRun":"yes"}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","minIdleDays":-1}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","minIdleDays":3651}),
        json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","minIdleDays":null}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(bad.clone()).is_err(),
            "{bad}"
        );
        assert!(!schema.is_valid(&bad), "{bad}");
    }
    // Two passes with rules of their own: one request names one of them.
    let both = json!({"type":"compact_storage","reqId":"r","clientRequestId":"c","minIdleDays":3,"buildOutputs":true});
    assert!(serde_json::from_value::<ClientFrame>(both).is_err());
}

#[test]
fn a_build_output_pass_roundtrips_and_is_absent_without_one() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap();
    let plain = serde_json::to_value(StorageCompaction::default()).unwrap();
    assert!(plain.get("buildOutputs").is_none());
    let mut totals = plain;
    totals["buildOutputs"] = json!({"removed":1,"bytesFreed":2000,"kept":1,"remaining":0,
        "rows":[{"path":"/w/a/target/debug","removed":true,"bytes":2000,"reason":"not used"},
            {"path":"/w/b/target/debug","removed":false,"bytes":null,"reason":"a build is running"}],
        "truncated":false});
    let value = json!({"type":"command_result","reqId":"r","ok":true,
        "value":{"storageCompaction": totals}});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    assert!(schema.is_valid(&value));
    let mut missing = value;
    missing["value"]["storageCompaction"]["buildOutputs"]["rows"][1]
        .as_object_mut()
        .unwrap()
        .remove("bytes");
    assert!(serde_json::from_value::<HostFrame>(missing).is_err());
}

#[test]
fn compaction_roundtrips_and_rejects_invalid_values() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap();
    let totals = json!({"dryRun":false,"candidates":3,"threadsCompacted":2,"threadsSkipped":0,
        "threadsFailed":1,"remaining":0,"logBytesBefore":9000,"logBytesAfter":2000,
        "blobsPacked":40,"blobBytesPacked":120000,"looseFilesRemoved":40,
        "looseBytesRemoved":120000,"packBytes":15000});
    let value = json!({"type":"command_result","reqId":"r","ok":true,
        "value":{"storageCompaction": totals}});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    assert!(schema.is_valid(&value));
    let parsed: StorageCompaction = serde_json::from_value(totals).unwrap();
    assert_eq!(parsed.threads_compacted, 2);
    for (field, bad) in [
        ("candidates", json!(-1)),
        ("dryRun", json!("no")),
        ("packBytes", json!(null)),
        ("unknown", json!(1)),
    ] {
        let mut invalid = value.clone();
        invalid["value"]["storageCompaction"][field] = bad;
        assert!(serde_json::from_value::<HostFrame>(invalid.clone()).is_err());
        assert!(!schema.is_valid(&invalid), "{field}");
    }
    let mut missing = value;
    missing["value"]["storageCompaction"]
        .as_object_mut()
        .unwrap()
        .remove("remaining");
    assert!(serde_json::from_value::<HostFrame>(missing).is_err());
    assert!(
        serde_json::to_value(CommandValue::default())
            .unwrap()
            .get("storageCompaction")
            .is_none()
    );
}
