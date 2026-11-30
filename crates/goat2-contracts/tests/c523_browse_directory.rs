//! C5-23 browse_directory (P5-U's Add project; v1 filesystem.browse): closed frame, trimmed bounded
//! paths, and the directoryBrowse answer with an absent-only truncated flag.

use goat2_contracts::{ClientFrame, CommandValue};
use serde_json::{Value, json};

fn frame(partial: Value) -> Value {
    json!({"type":"browse_directory","reqId":"r","clientRequestId":"c","partialPath":partial})
}

#[test]
fn the_frame_round_trips_and_trims_like_v1() {
    let client =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>())
            .unwrap();
    for v in [frame(json!("~/Dev")), {
        let mut v = frame(json!("./src"));
        v["cwd"] = json!("/w/repo");
        v
    }] {
        assert!(client.is_valid(&v), "{v}");
        let parsed: ClientFrame = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(parsed.client_request_id(), Some("c"));
        assert_eq!(serde_json::to_value(parsed).unwrap(), v);
    }
    let mut padded = frame(json!(" ~/Dev\t"));
    padded["cwd"] = json!("\u{feff}/w ");
    let parsed: ClientFrame = serde_json::from_value(padded).unwrap();
    let mut want = frame(json!("~/Dev"));
    want["cwd"] = json!("/w");
    assert_eq!(serde_json::to_value(parsed).unwrap(), want);
}

#[test]
fn paths_are_bounded_in_utf16_after_trimming() {
    let ok = "😀".repeat(256);
    assert!(serde_json::from_value::<ClientFrame>(frame(json!(ok))).is_ok());
    let over = "😀".repeat(256) + "a";
    let mut bad = vec![
        frame(json!(over)),
        frame(json!("")),
        frame(json!("   ")),
        frame(Value::Null),
        frame(json!(7)),
    ];
    let mut with_cwd = frame(json!("a"));
    with_cwd["cwd"] = Value::Null;
    bad.push(with_cwd.clone());
    with_cwd["cwd"] = json!(" ");
    bad.push(with_cwd);
    let mut extra = frame(json!("a"));
    extra["secret"] = json!("sentinel-secret");
    bad.push(extra);
    let mut missing = frame(json!("a"));
    missing.as_object_mut().unwrap().remove("partialPath");
    bad.push(missing);
    for v in bad {
        let error = serde_json::from_value::<ClientFrame>(v.clone())
            .unwrap_err()
            .to_string();
        assert_eq!(error, "invalid client frame", "{v}");
        assert!(!error.contains("sentinel"));
    }
}

#[test]
fn the_answer_round_trips_and_truncated_is_absent_only() {
    let schema = goat2_contracts::codegen::schema_value::<CommandValue>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut v = json!({"directoryBrowse": {"parentPath": "/Users/demo/Developer", "entries": [
        {"name": "api-server", "fullPath": "/Users/demo/Developer/api-server"}
    ]}});
    assert!(validator.is_valid(&v));
    let parsed: CommandValue = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), v);
    v["directoryBrowse"]["truncated"] = json!(true);
    assert!(validator.is_valid(&v));
    let parsed: CommandValue = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), v);
    for bad in [json!(false), Value::Null] {
        v["directoryBrowse"]["truncated"] = bad;
        assert!(!validator.is_valid(&v), "{v}");
        assert!(
            serde_json::from_value::<CommandValue>(v.clone()).is_err(),
            "{v}"
        );
    }
    let null = json!({"directoryBrowse": null});
    assert!(!validator.is_valid(&null));
    assert!(serde_json::from_value::<CommandValue>(null).is_err());
}

#[test]
fn the_limits_are_v1s() {
    assert_eq!(goat2_contracts::limits::BROWSE_PATH_MAX_UTF16, 512);
    assert_eq!(goat2_contracts::limits::BROWSE_ENTRIES_MAX, 1000);
}
