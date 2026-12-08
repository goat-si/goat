//! Remote 9-Surface P1: `subscribe_projects` and `mcp_app_request` take an optional, closed `machine` (the machine
//! whose project list, or whose thread's app view, the person means). Without it both frames are what they were.
use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

fn machine() -> Value {
    json!({"nodeId": "peer-b", "name": "Studio"})
}

fn frames() -> Vec<Value> {
    vec![
        json!({"type": "subscribe_projects", "subId": "s"}),
        json!({"type": "mcp_app_request", "reqId": "r", "clientRequestId": "c", "threadId": "t", "itemId": "i",
            "request": {"op": "tool_info", "name": "n"}}),
    ]
}

#[test]
fn both_frames_take_an_optional_closed_machine() {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for local in frames() {
        // Local callers: no machine on the wire, before and after a round trip.
        let parsed: ClientFrame = serde_json::from_value(local.clone()).expect("local frame");
        let back = serde_json::to_value(&parsed).unwrap();
        assert!(back.get("machine").is_none(), "{back}");
        assert!(validator.is_valid(&local), "{local}");

        let mut remote = local.clone();
        remote["machine"] = machine();
        assert!(validator.is_valid(&remote), "schema refuses {remote}");
        let parsed: ClientFrame =
            serde_json::from_value(remote.clone()).unwrap_or_else(|e| panic!("{remote}: {e}"));
        assert_eq!(serde_json::to_value(&parsed).unwrap()["machine"], machine());

        // The machine is closed: an unknown field inside it, or a null, is refused without echoing it.
        for bad_machine in [
            json!({"nodeId": "peer-b", "name": "Studio", "private_field_sentinel": "private_value_sentinel"}),
            Value::Null,
        ] {
            let mut bad = local.clone();
            bad["machine"] = bad_machine;
            let error = serde_json::from_value::<ClientFrame>(bad.clone())
                .expect_err("closed machine")
                .to_string();
            assert_eq!(error, "invalid client frame", "{bad}");
            assert!(!validator.is_valid(&bad), "schema accepts {bad}");
        }
    }
}
