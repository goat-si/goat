//! Wire and schema contract tests for compact `SubscribeFleetSummary`, `HostFrame::FleetSummary`,
//! `HostFrame::FleetDelta`, and `FleetMachineSummary`.

use goat2_contracts::{
    ClientFrame, FleetMachineSummary, FleetSummary, HostFrame, MachinePath, MachineRef,
    MachineState, codegen, limits,
};
use serde_json::{Value, json};

fn sample_machine_summary(node_id: &str, name: &str, running: u32) -> FleetMachineSummary {
    FleetMachineSummary {
        machine: MachineRef {
            node_id: node_id.into(),
            name: name.into(),
        },
        state: MachineState::Online,
        path: Some(MachinePath::Direct),
        running: Some(running),
        waiting: Some(1),
        threads: Some(running + 1),
        agents: Some(2),
        cached: None,
        last_seen_at: Some("2026-12-01T12:00:00Z".into()),
        version: Some("0.9.0".into()),
        enabled: Some(false),
        hidden: Some(true),
        counters: None,
        live_heads: Some(goat2_contracts::FleetLiveHeads {
            store_epoch: 1_796_688_000_000,
            digest_seq: 3,
            heads: vec![goat2_contracts::FleetLiveHead {
                thread_id: "thr_1".into(),
                title_short: "Fix the build".into(),
                status: goat2_contracts::FleetLiveHeadStatus::NeedsYou,
                provider_instance_id: "codex".into(),
                parent_thread_id: None,
                launched_by_node_id: None,
                needs_you_kind: Some("approval".into()),
                request_hash: Some("0123456789abcdef".into()),
                activity_bucket_30s: 59_889_600,
                unread_attention: true,
            }],
            overflow: 0,
            content_hash: "ab".repeat(32),
        }),
    }
}

#[test]
fn subscribe_fleet_summary_is_closed_and_validated_by_schema() {
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).expect("ClientFrame schema compiles");

    let valid = json!({
        "type": "subscribe_fleet_summary",
        "subId": "fs-1"
    });
    assert!(validator.is_valid(&valid), "valid frame must match schema");
    let frame: ClientFrame = serde_json::from_value(valid.clone()).expect("decodes");
    assert_eq!(
        frame,
        ClientFrame::SubscribeFleetSummary {
            sub_id: "fs-1".into()
        }
    );
    assert!(frame.client_request_id().is_none());
    assert_eq!(serde_json::to_value(&frame).unwrap(), valid);

    // additionalProperties: false — unknown field rejected by both serde and JSON Schema.
    let extra = json!({
        "type": "subscribe_fleet_summary",
        "subId": "fs-1",
        "extra": true
    });
    assert!(
        serde_json::from_value::<ClientFrame>(extra.clone()).is_err(),
        "unknown field must be rejected by serde"
    );
    assert!(
        !validator.is_valid(&extra),
        "unknown field must be rejected by JSON Schema"
    );

    // Empty and overlong subId rejected.
    for bad_sub in ["".to_owned(), "x".repeat(257)] {
        let bad = json!({
            "type": "subscribe_fleet_summary",
            "subId": bad_sub
        });
        assert!(serde_json::from_value::<ClientFrame>(bad.clone()).is_err());
        assert!(!validator.is_valid(&bad));
    }
}

#[test]
fn fleet_machine_summary_roundtrips_and_omits_optional_none_fields() {
    let schema = codegen::schema_value::<FleetMachineSummary>();
    let validator =
        jsonschema::validator_for(&schema).expect("FleetMachineSummary schema compiles");

    let full = sample_machine_summary("mac-1", "Mac Studio", 3);
    let full_val = serde_json::to_value(&full).unwrap();
    assert!(validator.is_valid(&full_val));
    assert_eq!(
        full_val,
        json!({
            "machine": {"nodeId": "mac-1", "name": "Mac Studio"},
            "state": "online",
            "path": "direct",
            "running": 3,
            "waiting": 1,
            "threads": 4,
            "agents": 2,
            "lastSeenAt": "2026-12-01T12:00:00Z",
            "version": "0.9.0",
            "enabled": false,
            "hidden": true,
            "liveHeads": {
                "storeEpoch": 1_796_688_000_000_u64,
                "digestSeq": 3,
                "heads": [{
                    "threadId": "thr_1",
                    "titleShort": "Fix the build",
                    "status": "needs_you",
                    "providerInstanceId": "codex",
                    "needsYouKind": "approval",
                    "requestHash": "0123456789abcdef",
                    "activityBucket30s": 59_889_600,
                    "unreadAttention": true
                }],
                "overflow": 0,
                "contentHash": "ab".repeat(32)
            }
        })
    );
    assert_eq!(
        serde_json::from_value::<FleetMachineSummary>(full_val).unwrap(),
        full
    );
    // A digest over the per-machine cap, or a hash that is not 64 lowercase hex, is refused on read.
    let mut too_many = serde_json::to_value(&full).unwrap();
    let head = too_many["liveHeads"]["heads"][0].clone();
    too_many["liveHeads"]["heads"] = json!(vec![head; goat2_contracts::MAX_FLEET_LIVE_HEADS + 1]);
    assert!(serde_json::from_value::<FleetMachineSummary>(too_many.clone()).is_err());
    assert!(!validator.is_valid(&too_many));
    let mut bad_hash = serde_json::to_value(&full).unwrap();
    bad_hash["liveHeads"]["contentHash"] = json!("AB".repeat(32));
    assert!(serde_json::from_value::<FleetMachineSummary>(bad_hash.clone()).is_err());
    assert!(!validator.is_valid(&bad_hash));

    let minimal = FleetMachineSummary {
        machine: MachineRef {
            node_id: "mac-2".into(),
            name: "Mac mini".into(),
        },
        state: MachineState::Online,
        path: None,
        running: None,
        waiting: None,
        threads: None,
        agents: None,
        cached: None,
        last_seen_at: None,
        version: None,
        enabled: None,
        hidden: None,
        counters: None,
        live_heads: None,
    };
    let min_val = serde_json::to_value(&minimal).unwrap();
    assert!(validator.is_valid(&min_val));
    assert!(min_val.get("path").is_none());
    assert!(min_val.get("running").is_none());
    assert!(min_val.get("waiting").is_none());
    assert!(min_val.get("threads").is_none());
    assert!(min_val.get("agents").is_none());
    assert!(min_val.get("cached").is_none());
    assert!(min_val.get("lastSeenAt").is_none());
    assert!(min_val.get("version").is_none());
    assert!(min_val.get("enabled").is_none());
    assert!(min_val.get("hidden").is_none());
    assert_eq!(
        serde_json::from_value::<FleetMachineSummary>(min_val).unwrap(),
        minimal
    );

    // Null count or cached fields are rejected by present_nonnull and by JSON Schema.
    for field in [
        "running", "waiting", "threads", "agents", "cached", "enabled", "hidden",
    ] {
        let mut bad = json!({
            "machine": {"nodeId": "mac-2", "name": "Mac mini"},
            "state": "online",
        });
        bad[field] = Value::Null;
        assert!(
            serde_json::from_value::<FleetMachineSummary>(bad.clone()).is_err(),
            "{field}: null must fail serde"
        );
        assert!(!validator.is_valid(&bad), "{field}: null must fail schema");
    }

    // Existing goat2-fleet FleetSummary struct remains untouched.
    let legacy = FleetSummary {
        waiting: 2,
        running: 3,
        goat_running: true,
    };
    assert_eq!(
        serde_json::to_value(&legacy).unwrap(),
        json!({"waiting": 2, "running": 3, "goatRunning": true})
    );
}

#[test]
fn host_frame_fleet_summary_and_delta_roundtrip_and_enforce_safe_u64() {
    let schema = codegen::schema_value::<HostFrame>();
    let validator = jsonschema::validator_for(&schema).expect("HostFrame schema compiles");

    let summary_frame = HostFrame::FleetSummary {
        sub_id: "fs-1".into(),
        seq: 1,
        machines: vec![sample_machine_summary("node-a", "Node A", 2)],
        home_node_id: Some("node-a".into()),
        alert_count: 1,
    };
    let summary_val = serde_json::to_value(&summary_frame).unwrap();
    assert_eq!(summary_val["type"], "fleet_summary");
    assert_eq!(summary_val["subId"], "fs-1");
    assert_eq!(summary_val["seq"], 1);
    assert_eq!(summary_val["homeNodeId"], "node-a");
    assert_eq!(summary_val["alertCount"], 1);
    assert!(validator.is_valid(&summary_val));
    assert_eq!(
        serde_json::from_value::<HostFrame>(summary_val).unwrap(),
        summary_frame
    );

    // FleetDelta with updated, removed, and alertCount.
    let full_delta = HostFrame::FleetDelta {
        sub_id: "fs-1".into(),
        seq: 2,
        updated: vec![sample_machine_summary("node-a", "Node A", 4)],
        removed: vec!["node-z".into()],
        home_node_id: Some(Some("node-b".into())),
        alert_count: Some(0),
    };
    let delta_val = serde_json::to_value(&full_delta).unwrap();
    assert_eq!(delta_val["type"], "fleet_delta");
    assert_eq!(delta_val["seq"], 2);
    assert_eq!(delta_val["homeNodeId"], "node-b");
    assert_eq!(delta_val["removed"], json!(["node-z"]));
    assert_eq!(delta_val["alertCount"], 0);
    assert!(validator.is_valid(&delta_val));
    assert_eq!(
        serde_json::from_value::<HostFrame>(delta_val).unwrap(),
        full_delta
    );

    // FleetDelta omits empty updated/removed and None alertCount.
    let sparse_delta = HostFrame::FleetDelta {
        sub_id: "fs-1".into(),
        seq: limits::MAX_SAFE_WIRE_INTEGER,
        updated: Vec::new(),
        removed: vec!["node-b".into()],
        home_node_id: None,
        alert_count: None,
    };
    let sparse_val = serde_json::to_value(&sparse_delta).unwrap();
    assert!(sparse_val.get("homeNodeId").is_none());
    let clear = json!({"type":"fleet_delta","subId":"fs-1","seq":3,"homeNodeId":null});
    assert!(validator.is_valid(&clear));
    let frame: HostFrame = serde_json::from_value(clear.clone()).unwrap();
    assert!(matches!(
        frame,
        HostFrame::FleetDelta {
            home_node_id: Some(None),
            ..
        }
    ));
    assert_eq!(serde_json::to_value(frame).unwrap(), clear);
    assert!(sparse_val.get("updated").is_none());
    assert!(sparse_val.get("alertCount").is_none());
    assert!(validator.is_valid(&sparse_val));
    assert_eq!(
        serde_json::from_value::<HostFrame>(sparse_val).unwrap(),
        sparse_delta
    );

    // alertCount: null is rejected by present_nonnull and by schema.
    let null_alert = json!({
        "type": "fleet_delta",
        "subId": "fs-1",
        "seq": 3,
        "alertCount": Value::Null
    });
    assert!(serde_json::from_value::<HostFrame>(null_alert.clone()).is_err());
    assert!(!validator.is_valid(&null_alert));

    // seq above MAX_SAFE_WIRE_INTEGER is rejected on both FleetSummary and FleetDelta.
    let unsafe_seq = limits::MAX_SAFE_WIRE_INTEGER + 1;
    let bad_summary = json!({
        "type": "fleet_summary",
        "subId": "fs-1",
        "seq": unsafe_seq,
        "machines": [],
        "alertCount": 0
    });
    assert!(serde_json::from_value::<HostFrame>(bad_summary.clone()).is_err());
    assert!(!validator.is_valid(&bad_summary));

    let bad_delta = json!({
        "type": "fleet_delta",
        "subId": "fs-1",
        "seq": unsafe_seq
    });
    assert!(serde_json::from_value::<HostFrame>(bad_delta.clone()).is_err());
    assert!(!validator.is_valid(&bad_delta));
}

/// P1: authoritative thread counters ride on FleetMachineWork and FleetMachineSummary as one optional object
/// (absent from older hosts, never null), with a JSON-safe counterSeq.
#[test]
fn thread_counters_are_optional_absent_only_and_json_safe() {
    use goat2_contracts::{Epoch, FleetMachineWork, ThreadCounters};
    let counters = ThreadCounters {
        store_epoch: Epoch::new("store-epoch-1"),
        counter_seq: 42,
        running: 1,
        attention: 1,
        completed: 5,
        completed_unread: 2,
        failed: 1,
        total: 9,
    };
    let mut summary = sample_machine_summary("mac-1", "MacBook", 1);
    summary.counters = Some(counters.clone());
    let value = serde_json::to_value(&summary).unwrap();
    assert_eq!(
        value["counters"],
        json!({"storeEpoch":"store-epoch-1","counterSeq":42,"running":1,"attention":1,"completed":5,
               "completedUnread":2,"failed":1,"total":9})
    );
    let validator =
        jsonschema::validator_for(&codegen::schema_value::<FleetMachineSummary>()).unwrap();
    assert!(validator.is_valid(&value));
    assert_eq!(
        serde_json::from_value::<FleetMachineSummary>(value.clone()).unwrap(),
        summary
    );
    let mut null = value.clone();
    null["counters"] = Value::Null;
    assert!(serde_json::from_value::<FleetMachineSummary>(null.clone()).is_err());
    assert!(!validator.is_valid(&null));
    let mut unsafe_seq = value;
    unsafe_seq["counters"]["counterSeq"] = json!(limits::MAX_SAFE_WIRE_INTEGER + 1);
    assert!(serde_json::from_value::<FleetMachineSummary>(unsafe_seq.clone()).is_err());
    assert!(!validator.is_valid(&unsafe_seq));

    let old = json!({"running":1,"attention":0,"agents":[]});
    assert_eq!(
        serde_json::from_value::<FleetMachineWork>(old)
            .unwrap()
            .counters,
        None,
        "a host before P1 sends no counters"
    );
    let work = json!({"running":1,"attention":0,"agents":[],"counters":null});
    assert!(serde_json::from_value::<FleetMachineWork>(work).is_err());
}
