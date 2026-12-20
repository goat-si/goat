//! Lane P3-V stage 0: a `request.opened` line whose hand-off target kind is newer than this build
//! round-trips unchanged and is schema-valid. Kept out of the canonical fixtures because the
//! TypeScript unknown branch is branded (lane C review), so no literal can be checked against it.

use goat2_contracts::{HandoffTarget, LogLine};
use serde_json::{Value, json};

#[test]
fn an_unknown_handoff_target_round_trips_in_a_log_line() {
    let line = json!({
        "at": "2026-11-28T10:00:00Z", "itemId": null, "requestId": "example", "runId": "run-1",
        "seq": 1, "summary": "Finish a step on the kiosk", "type": "request.opened", "v": 1,
        "kind": "handoff", "origin": "agent", "expiresAt": "2026-11-28T10:30:00Z",
        "handoff": {
            "target": {"kind": "kiosk", "kioskId": "kiosk-1", "extra": {"a": [1]}},
            "title": "Finish a step on the kiosk",
            "location": "The kiosk paired with this environment."
        }
    });
    let decoded: LogLine = serde_json::from_value(line.clone()).unwrap();
    assert_eq!(serde_json::to_value(&decoded).unwrap(), line);
    let schema = serde_json::to_value(schemars::schema_for!(LogLine)).unwrap();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&line));
    let target: Value = line["handoff"]["target"].clone();
    assert!(matches!(
        serde_json::from_value::<HandoffTarget>(target).unwrap(),
        HandoffTarget::Unknown(_)
    ));
}

#[test]
fn handoff_take_over_and_cua_stop_resume_accept_optional_machine_ref_and_stay_closed() {
    use goat2_contracts::{ClientFrame, CommandValue, HandoffTakeOverResult};

    let machine = json!({"nodeId": "remote-1", "name": "Remote Mac"});
    for frame in [
        json!({
            "type": "handoff_take_over",
            "reqId": "r1",
            "clientRequestId": "c1",
            "threadId": "thr-1",
            "requestId": "req-1",
            "machine": machine,
        }),
        json!({
            "type": "stop_computer_use",
            "reqId": "r2",
            "clientRequestId": "c2",
            "reason": "Taken over remotely",
            "machine": machine,
        }),
        json!({
            "type": "resume_computer_use",
            "reqId": "r3",
            "clientRequestId": "c3",
            "machine": machine,
        }),
    ] {
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).expect("valid frame");
        assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
        let mut with_extra = frame.clone();
        with_extra["unexpected"] = json!(true);
        assert!(
            serde_json::from_value::<ClientFrame>(with_extra).is_err(),
            "closed frame must reject unknown fields: {frame}"
        );
    }

    let val = CommandValue {
        handoff_take_over: Some(Box::new(HandoffTakeOverResult {
            request_id: "req-1".into(),
            target: Some(
                serde_json::from_value(json!({"kind": "desktop", "controlId": "ctl-1"})).unwrap(),
            ),
            taken_over: true,
        })),
        ..CommandValue::default()
    };
    let encoded = serde_json::to_value(&val).unwrap();
    assert_eq!(
        encoded["handoffTakeOver"],
        json!({
            "requestId": "req-1",
            "target": {"kind": "desktop", "controlId": "ctl-1"},
            "takenOver": true
        })
    );
    let roundtrip: CommandValue = serde_json::from_value(encoded).unwrap();
    assert_eq!(roundtrip.handoff_take_over, val.handoff_take_over);
}
