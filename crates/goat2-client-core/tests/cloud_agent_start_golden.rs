//! The shared cases of a cloud start, replayed here, through the FFI, in Swift and in Kotlin.

use goat2_client_core::domains::cloud_agents::{
    CloudAgentsError, CloudStepOutcome, cloud_start_form, cloud_start_request, cloud_start_retry,
    cloud_step_outcome,
};
use serde_json::{Value, json};

const FIXTURE: &str = include_str!("fixtures/cloud-agent-start.json");

fn cases<'a>(fixture: &'a Value, key: &str) -> &'a Vec<Value> {
    let cases = fixture[key].as_array().expect("cases");
    assert!(!cases.is_empty(), "{key}");
    cases
}

/// What a case expects: the data, or the code of the refusal.
fn outcome(result: Result<Value, CloudAgentsError>) -> Value {
    match result {
        Ok(data) => json!({ "data": data }),
        Err(error) => json!({ "error": error.code() }),
    }
}

#[test]
fn every_shared_case_holds() {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
    let overview = |case: &Value| {
        let shown = &fixture["overviews"][case["overview"].as_str().expect("a name")];
        assert!(shown.is_object(), "{case}");
        shown.to_string()
    };
    let mut wrong = Vec::new();
    for case in cases(&fixture, "forms") {
        let form = cloud_start_form(&overview(case), &case["input"].to_string());
        let form = outcome(form.map(|form| json!(form)));
        // An app reads the accounts again with the choice it got. Nothing may change by that.
        let input = json!({ "choice": form["data"]["choice"] }).to_string();
        let again = outcome(cloud_start_form(&overview(case), &input).map(|form| json!(form)));
        if again != form {
            wrong.push(format!(
                "{} is not the same again\n  is   {again}",
                case["name"]
            ));
        }
        if form != case["expect"] {
            wrong.push(format!(
                "{}\n  is   {form}\n  want {}",
                case["name"], case["expect"]
            ));
        }
    }
    for case in cases(&fixture, "starts") {
        let request = cloud_start_request(&overview(case), &case["step"].to_string());
        let request = outcome(request.map(|json| serde_json::from_str(&json).expect("JSON")));
        if request != case["expect"] {
            wrong.push(format!(
                "{}\n  is   {request}\n  want {}",
                case["name"], case["expect"]
            ));
        }
    }
    for case in cases(&fixture, "outcomes") {
        let held = case["held"].as_str().map(CloudStepOutcome::from_code);
        let outcome = cloud_step_outcome(None, case["code"].as_str(), held);
        if json!(outcome) != case["expect"] {
            wrong.push(format!("{case} is {}", outcome.as_str()));
        }
    }
    for case in cases(&fixture, "retries") {
        let held = case["held"].as_str().map(CloudStepOutcome::from_code);
        let retry = cloud_start_retry(held, case["isSame"].as_bool().expect("isSame"));
        if json!(retry) != case["expect"] || json!(retry.as_str()) != case["expect"] {
            wrong.push(format!("{case} is {}", retry.as_str()));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} cases:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
