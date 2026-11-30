//! C5-20 inbox parts (lane E): additive and absent-only. A subscription opts in with
//! `acceptParts`; an `inbox` frame without `part` is today's whole list.

use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::{Value, json};

fn part(snapshot: Value, index: Value, last: Value) -> Value {
    json!({"type":"inbox","subId":"s","items":[],"part":{"snapshotId":snapshot,"index":index,"last":last}})
}

#[test]
fn todays_frames_parse_and_serialise_exactly_as_before() {
    let sub = r#"{"type":"subscribe_inbox","subId":"s"}"#;
    let again = serde_json::to_string(&serde_json::from_str::<ClientFrame>(sub).unwrap()).unwrap();
    assert_eq!(again, sub);
    let inbox = r#"{"type":"inbox","subId":"s","items":[]}"#;
    let again = serde_json::to_string(&serde_json::from_str::<HostFrame>(inbox).unwrap()).unwrap();
    assert_eq!(again, inbox);
}

#[test]
fn parts_and_the_opt_in_round_trip_and_match_the_schema() {
    let client =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>())
            .unwrap();
    let host =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    for accept in [true, false] {
        let frame = json!({"type":"subscribe_inbox","subId":"s","acceptParts":accept});
        assert!(client.is_valid(&frame));
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
    for (id, index, last) in [
        ("snap-1", 0, false),
        ("a.b_C-9", 7, true),
        (&*"x".repeat(64), 4_294_967_295u32, true),
    ] {
        let frame = part(json!(id), json!(index), json!(last));
        assert!(host.is_valid(&frame), "{frame}");
        let parsed: HostFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
}

#[test]
fn null_bad_ids_and_missing_fields_are_refused_by_serde_and_schema() {
    let client =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>())
            .unwrap();
    let host =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    let null_accept = json!({"type":"subscribe_inbox","subId":"s","acceptParts":null});
    assert!(!client.is_valid(&null_accept));
    assert!(serde_json::from_value::<ClientFrame>(null_accept).is_err());
    let mut bad = vec![json!({"type":"inbox","subId":"s","items":[],"part":null})];
    for id in [
        json!(""),
        json!("x".repeat(65)),
        json!("a b"),
        json!("é"),
        json!("a/b"),
        json!(7),
    ] {
        bad.push(part(id, json!(0), json!(true)));
    }
    bad.push(part(json!("s"), json!(-1), json!(true)));
    bad.push(part(json!("s"), json!(4_294_967_296u64), json!(true)));
    bad.push(part(json!("s"), json!(0), Value::Null));
    for field in ["snapshotId", "index", "last"] {
        let mut frame = part(json!("s"), json!(0), json!(true));
        frame["part"].as_object_mut().unwrap().remove(field);
        bad.push(frame);
    }
    for frame in bad {
        assert!(!host.is_valid(&frame), "schema accepted {frame}");
        assert!(
            serde_json::from_value::<HostFrame>(frame.clone()).is_err(),
            "serde accepted {frame}"
        );
    }
}

#[test]
fn a_newer_hosts_extra_part_field_is_ignored() {
    let mut frame = part(json!("s"), json!(1), json!(false));
    frame["part"]["total"] = json!(3);
    let parsed: HostFrame = serde_json::from_value(frame).unwrap();
    assert_eq!(
        serde_json::to_value(parsed).unwrap(),
        part(json!("s"), json!(1), json!(false))
    );
}

#[test]
fn the_part_bound_is_one_mebibyte() {
    assert_eq!(goat2_contracts::limits::INBOX_PART_MAX_BYTES, 1024 * 1024);
    assert_eq!(goat2_contracts::limits::INBOX_SNAPSHOT_ID_MAX_CHARS, 64);
}
