//! C5-22: start_thread.projectId (P5-W) and attention gap (lane E): additive and absent-only.

use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::{Value, json};

fn start() -> Value {
    serde_json::from_str(include_str!("fixtures/client_frame/start_thread.json")).unwrap()
}

fn attention() -> Value {
    serde_json::from_str(include_str!("fixtures/host_frame/attention.json")).unwrap()
}

#[test]
fn todays_frames_are_unchanged() {
    let v = start();
    let parsed: ClientFrame = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), v);
    let v = attention();
    let parsed: HostFrame = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), v);
}

#[test]
fn project_id_round_trips_and_refuses_null_and_empty() {
    let client =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>())
            .unwrap();
    let mut v = start();
    v["projectId"] = json!("proj-1");
    assert!(client.is_valid(&v));
    let parsed: ClientFrame = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), v);
    for bad in [Value::Null, json!(""), json!(7)] {
        v["projectId"] = bad;
        assert!(!client.is_valid(&v), "{v}");
        assert!(
            serde_json::from_value::<ClientFrame>(v.clone()).is_err(),
            "{v}"
        );
    }
}

#[test]
fn attention_gap_round_trips_and_refuses_bad_ranges() {
    let host =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    for (from, to, events) in [(1u64, 1u64, true), (3, 900, false)] {
        let mut v = attention();
        if !events {
            v["events"] = json!([]);
        }
        v["gap"] = json!({"from": from, "to": to});
        assert!(host.is_valid(&v), "{v}");
        let parsed: HostFrame = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), v);
    }
    let mut v = attention();
    v["gap"] = Value::Null;
    assert!(!host.is_valid(&v));
    assert!(serde_json::from_value::<HostFrame>(v.clone()).is_err());
    for bad in [
        json!({"from": -1, "to": 2}),
        json!({"from": 1}),
        json!({"to": 1}),
        json!("1-2"),
    ] {
        v["gap"] = bad;
        assert!(!host.is_valid(&v), "{v}");
        assert!(
            serde_json::from_value::<HostFrame>(v.clone()).is_err(),
            "{v}"
        );
    }
    // from > to is refused by serde (JSON Schema cannot compare two fields).
    v["gap"] = json!({"from": 9, "to": 3});
    assert!(serde_json::from_value::<HostFrame>(v).is_err());
}

#[test]
fn a_newer_hosts_extra_gap_field_is_ignored() {
    let mut v = attention();
    v["gap"] = json!({"from": 2, "to": 4, "reason": "pruned"});
    let parsed: HostFrame = serde_json::from_value(v.clone()).unwrap();
    v["gap"] = json!({"from": 2, "to": 4});
    assert_eq!(serde_json::to_value(parsed).unwrap(), v);
}
#[test]
fn the_host_cannot_write_a_reversed_gap() {
    let gap = goat2_contracts::AttentionGap { from: 9, to: 3 };
    assert!(serde_json::to_string(&gap).is_err());
    let ok = goat2_contracts::AttentionGap { from: 3, to: 3 };
    assert_eq!(
        serde_json::to_value(ok).unwrap(),
        json!({"from": 3, "to": 3})
    );
}
