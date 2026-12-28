use goat2_client_core::domains::agent_approvals::{
    project_agent_approvals, project_human_approval_card,
};
use serde_json::{Value, to_value};

const FIXTURE: &str = include_str!("fixtures/agent-approvals.json");

#[test]
fn agent_approvals_golden_cases() {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("valid fixture json");

    for case in fixture["approvals"].as_array().expect("approvals array") {
        let name = case["name"].as_str().expect("name");
        let projected =
            project_agent_approvals(&case["input"].to_string()).expect("projection ok");
        assert_eq!(to_value(projected).expect("json"), case["expect"], "{name}");
    }

    for case in fixture["humanApprovalCards"]
        .as_array()
        .expect("humanApprovalCards array")
    {
        let name = case["name"].as_str().expect("name");
        let projected =
            project_human_approval_card(&case["wire"].to_string()).expect("card projection ok");
        assert_eq!(to_value(projected).expect("json"), case["expect"], "{name}");
    }
}
