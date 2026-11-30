use goat2_contracts::{ClientFrame, PeerFrame, PlacementAnswer, codegen, limits};
use serde_json::{Value, json};

fn start() -> Value {
    json!({"type":"placement_start", "reqId":"r", "key":
        {"ownerKey":"owner", "attempt":1, "issuedAtMs":2, "fence":3}, "payloadJson":" {\"a\": 1} "})
}

#[test]
fn peer_frames_are_closed_and_not_client_frames() {
    let original = start();
    let frame: PeerFrame = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), original);
    assert!(serde_json::from_value::<ClientFrame>(original.clone()).is_err());
    for path in ["frame", "key"] {
        let mut bad = original.clone();
        if path == "frame" {
            bad["sender"] = json!("imposter");
        } else {
            bad["key"]["extra"] = json!(true);
        }
        assert!(serde_json::from_value::<PeerFrame>(bad).is_err());
    }
    let mut bad = original.clone();
    bad["lineageId"] = json!("sender-claimed");
    assert!(serde_json::from_value::<PeerFrame>(bad).is_err());
    let mut bad = original.clone();
    bad["reqId"] = json!("");
    assert!(serde_json::from_value::<PeerFrame>(bad).is_err());
    let mut bad = original;
    bad["reqId"] = json!("😀".repeat(129));
    assert!(serde_json::from_value::<PeerFrame>(bad).is_err());
}

#[test]
fn answers_round_trip_and_reject_extra_fields() {
    for answer in [
        json!({"type":"started", "threadId":"t", "runId":"r"}),
        json!({"type":"started", "threadId":"t"}),
        json!({"type":"not_started", "reason":"fenced"}),
        json!({"type":"not_started", "threadId":"t", "reason":"full", "refused":"full"}),
        json!({"type":"not_started", "reason":"cordoned", "refused":"cordoned"}),
        json!({"type":"refused", "kind":"expired"}),
        json!({"type":"refused", "kind":"future"}),
        json!({"type":"refused", "kind":"placer_bound"}),
        json!({"type":"conflicting"}),
        json!({"type":"pending"}),
        json!({"type":"store_unavailable", "reason":"unavailable"}),
        json!({"type":"resource_exhausted"}),
    ] {
        let decoded: PlacementAnswer = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), answer);
        let frame = json!({"type":"placement_answer", "reqId":"r", "answer":answer});
        assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_err());
        assert!(serde_json::from_value::<PeerFrame>(frame).is_ok());
    }
    assert!(
        serde_json::from_value::<PlacementAnswer>(json!({"type":"pending", "extra":1})).is_err()
    );
    assert!(
        serde_json::from_value::<PlacementAnswer>(json!({"type":"no_answer", "reason":"lost"}))
            .is_err()
    );
}

#[test]
fn payload_bound_applies_to_bytes_on_read_and_write() {
    let mut frame = start();
    frame["payloadJson"] = json!("x".repeat(limits::WS_MAX_CLIENT_MESSAGE_BYTES));
    let mut parsed: PeerFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
    frame["payloadJson"] = json!("é".repeat(limits::WS_MAX_CLIENT_MESSAGE_BYTES / 2 + 1));
    assert!(serde_json::from_value::<PeerFrame>(frame).is_err());
    if let PeerFrame::PlacementStart { payload_json, .. } = &mut parsed {
        payload_json.push('x');
    }
    assert!(serde_json::to_value(parsed).is_err());
}

#[test]
fn peer_schema_closes_variants_and_nested_key() {
    let schema = codegen::schema_value::<PeerFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let valid = start();
    assert!(validator.is_valid(&valid));
    let mut bad = valid.clone();
    bad["extra"] = json!(1);
    assert!(!validator.is_valid(&bad));
    let mut bad = valid;
    bad["key"]["extra"] = json!(1);
    assert!(!validator.is_valid(&bad));
    assert!(!validator.is_valid(
        &json!({"type":"placement_answer", "reqId":"r", "answer":{"type":"pending", "extra":1}})
    ));
}

#[test]
fn optional_answer_fields_reject_null() {
    let answer = json!({"type":"started", "threadId":"t", "runId":null});
    assert!(serde_json::from_value::<PlacementAnswer>(answer.clone()).is_err());
    let frame = json!({"type":"placement_answer", "reqId":"r", "answer":answer});
    assert!(
        !jsonschema::validator_for(&codegen::schema_value::<PeerFrame>())
            .unwrap()
            .is_valid(&frame)
    );
}
