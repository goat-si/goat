use serde_json::json;

use super::*;

#[test]
fn an_origin_client_omits_an_absent_hint_and_refuses_null() {
    let value =
        json!({"key": "oc_1", "label": "Work laptop", "kind": "cursor", "transport": "mcp"});
    let client: OriginClient = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(client.agent_hint, None);
    assert_eq!(serde_json::to_value(&client).unwrap(), value);
    let mut null = value;
    null["agentHint"] = json!(null);
    assert!(serde_json::from_value::<OriginClient>(null).is_err());
}

#[test]
fn a_newer_kind_transport_and_grouping_read_back() {
    let client: OriginClient = serde_json::from_value(
        json!({"key": "oc_1", "label": "l", "kind": "a_new_tool", "transport": "a_new_way"}),
    )
    .unwrap();
    assert_eq!(serde_json::to_value(&client).unwrap()["kind"], "a_new_tool");
    assert_eq!(
        serde_json::to_value(&client).unwrap()["transport"],
        "a_new_way"
    );
    let grouping: ExternalJobGrouping = serde_json::from_value(json!("by_moon_phase")).unwrap();
    assert_eq!(serde_json::to_value(&grouping).unwrap(), "by_moon_phase");
}

#[test]
fn an_action_result_without_failures_omits_them() {
    let result = ExternalJobActionResult {
        job_id: ExternalJobId::new("job_1"),
        affected: 2,
        failed: Vec::new(),
    };
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        json!({"jobId": "job_1", "affected": 2})
    );
}
