//! The shared cases of the cloud agents rules, replayed here, through the FFI, in Swift and in Kotlin.

use goat2_client_core::domains::cloud_agents::{
    cloud_agent_request, cloud_agents_available, cloud_cost_limit_cents, cloud_refusal_is_definite,
    project_cloud_agents, project_cloud_preflight,
};
use serde_json::{Value, json};

const FIXTURE: &str = include_str!("fixtures/cloud-agents.json");

fn cases<'a>(fixture: &'a Value, key: &str) -> &'a Vec<Value> {
    let cases = fixture[key].as_array().expect("cases");
    assert!(!cases.is_empty(), "{key}");
    cases
}

/// What a case expects: the data, or the code of the refusal.
fn outcome<T: serde::Serialize>(result: Result<T, String>) -> Value {
    match result {
        Ok(data) => json!({ "data": data }),
        Err(code) => json!({ "error": code }),
    }
}

#[test]
fn every_shared_case_holds() {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
    let overview = fixture["overview"].to_string();
    for case in cases(&fixture, "projections") {
        let overview = if case["overview"] == true {
            overview.as_str()
        } else {
            ""
        };
        let shown = project_cloud_agents(&case["result"].to_string(), overview);
        let shown = outcome(shown.map_err(|error| error.code().to_owned()));
        assert_eq!(shown, case["expect"], "{}", case["name"]);
    }
    for case in cases(&fixture, "preflights") {
        let shown = project_cloud_preflight(&case["result"].to_string());
        let shown = outcome(shown.map_err(|error| error.code().to_owned()));
        assert_eq!(shown, case["expect"], "{}", case["name"]);
    }
    for case in cases(&fixture, "requests") {
        let built = cloud_agent_request(&case["step"].to_string())
            .map(|request| serde_json::from_str::<Value>(&request).expect("JSON"));
        let built = outcome(built.map_err(|error| error.code().to_owned()));
        assert_eq!(built, case["expect"], "{}", case["step"]);
    }
    for case in cases(&fixture, "available") {
        let status = case["status"].to_string();
        assert_eq!(
            json!(cloud_agents_available(&status)),
            case["expect"],
            "{status}"
        );
    }
    for case in cases(&fixture, "refusals") {
        let is_definite = cloud_refusal_is_definite(case["code"].as_str());
        assert_eq!(json!(is_definite), case["expect"], "{}", case["code"]);
    }
    for case in cases(&fixture, "limits") {
        let current = case["current"].as_u64().map(|cents| cents as u32);
        let cents = cloud_cost_limit_cents(case["typed"].as_str().expect("typed"), current);
        assert_eq!(json!(cents), case["expect"], "{}", case["typed"]);
    }
}
