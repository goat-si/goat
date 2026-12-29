//! The shared cases of a cloud session's row, replayed here, through the FFI and in packages/goat2-client.

use goat2_client_core::domains::cloud_agents::cloud_threads;
use serde_json::{Value, json};

const FIXTURE: &str = include_str!("fixtures/cloud-threads.json");

#[test]
fn every_shared_case_holds() {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
    let cases = fixture["cases"].as_array().expect("cases");
    assert!(!cases.is_empty());
    for case in cases {
        let marks = json!({ case["expect"]["key"].as_str().expect("key"): case["marks"] });
        let answer = json!({ "kind": "sessions", "sessions": [case["session"]] });
        let rows = cloud_threads(
            &answer.to_string(),
            case["nodeId"].as_str(),
            &marks.to_string(),
        );
        assert_eq!(
            json!(rows.expect("rows")),
            json!([case["expect"]]),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn an_answer_of_another_kind_is_refused_without_its_content() {
    let error = cloud_threads(r#"{"kind":"overview","providers":[]}"#, None, "").unwrap_err();
    assert_eq!(error.code(), "invalid_result");
    let error =
        cloud_threads(r#"{"kind":"sessions","sessions":[]}"#, None, "{ secret").unwrap_err();
    assert_eq!(error.code(), "invalid_request");
    assert!(!error.to_string().contains("secret"));
}
