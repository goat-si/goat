//! Smoke round trips for the nested flatten + internally tagged shapes.

use goat2_contracts::*;
use serde_json::json;

#[test]
fn item_completed_line_round_trips_with_v1_field_names() {
    let mut line_json: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/log_line/item_command_execution.json"
    ))
    .unwrap();
    line_json["engineLocator"] = json!({"turnId":"turn-1", "itemId":"call-1"});
    line_json["item"]["outputOmitted"] = json!(true);
    line_json["item"]["exitCode"] = json!(0);
    let line: LogLine = serde_json::from_value(line_json.clone()).expect("decode");
    assert_eq!(line.event.type_tag(), "item.completed");
    let LogEvent::ItemCompleted(event) = &line.event else {
        panic!("wrong variant")
    };
    assert_eq!(event.item.body.type_tag(), "command_execution");
    assert_eq!(serde_json::to_value(&line).expect("encode"), line_json);
}

#[test]
fn capabilities_apply_v1_decoding_defaults() {
    let mut value: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/provider_capabilities/example.json")).unwrap();
    value.as_object_mut().unwrap().remove("runtimePolicy");
    let sessions = value["sessions"].as_object_mut().unwrap();
    for key in ["sourceRestriction", "executionLocation", "followUp"] {
        sessions.remove(key);
    }
    let caps: ProviderCapabilities = serde_json::from_value(value.clone()).expect("decode");
    assert_eq!(
        caps.sessions.source_restriction,
        CloudSourceRestriction::PublishedRef
    );
    assert_eq!(caps.sessions.execution_location, ExecutionLocation::Local);
    assert!(caps.sessions.follow_up.supported);
    assert_eq!(
        caps.runtime_policy.enforcement,
        RuntimePolicyEnforcement::ClientBoundary
    );

    let sessions = value["sessions"].as_object_mut().expect("object");
    sessions.insert("sourceRestriction".into(), json!("published-ref"));
    sessions.insert("executionLocation".into(), json!("local"));
    sessions.insert("followUp".into(), json!({ "supported": true }));
    value["runtimePolicy"] = json!({ "enforcement": "client-boundary" });
    assert_eq!(serde_json::to_value(&caps).expect("encode"), value);
}
