//! Lane P3-V stage 0: a `request.opened` line whose hand-off target kind is newer than this build
//! round-trips unchanged and is schema-valid. Kept out of the canonical fixtures because the
//! TypeScript unknown branch is branded (lane C review), so no literal can be checked against it.

use goat2_contracts::{HandoffTarget, LogLine};
use serde_json::{Value, json};

#[test]
fn an_unknown_handoff_target_round_trips_in_a_log_line() {
    let line = json!({
        "at": "2026-11-28T10:00:00Z", "itemId": null, "requestId": "example", "runId": "run-1",
        "seq": 1, "summary": "Finish a step on your phone", "type": "request.opened", "v": 1,
        "kind": "handoff", "origin": "agent", "expiresAt": "2026-11-28T10:30:00Z",
        "handoff": {
            "target": {"kind": "phone", "deviceId": "phone-1", "extra": {"a": [1]}},
            "title": "Finish a step on your phone",
            "location": "The phone paired with this environment."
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
