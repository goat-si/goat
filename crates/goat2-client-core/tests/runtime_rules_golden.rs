//! Replays the shared rule vectors of the runtime zone (`tests/fixtures/runtime-rules.json`) through the Rust client
//! core. The same file runs in `packages/goat2-client/runtime/clientRulesGolden.test.ts`.

use goat2_client_core::domains::prs::requires_default_branch_confirmation;
use goat2_client_core::internal_delivery::{
    parse_legacy_automation_message_id, strip_legacy_automation_prefix,
};
use goat2_client_core::thread_control::{model_selections_match, output_text_indicates_failure};
use goat2_contracts::forge::GitStackedAction;
use goat2_contracts::model::ModelSelection;
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn model_selection_match(input: &Value) -> Value {
    let selection = |key: &str| -> ModelSelection {
        serde_json::from_value(input[key].clone()).expect("model selection")
    };
    json!(model_selections_match(
        &selection("left"),
        &selection("right")
    ))
}

fn default_branch_confirmation(input: &Value) -> Value {
    let action: GitStackedAction = serde_json::from_value(input["action"].clone()).expect("action");
    let is_default = input["isDefaultBranch"].as_bool().expect("isDefaultBranch");
    json!(requires_default_branch_confirmation(action, is_default))
}

fn legacy_automation(input: &Value) -> Value {
    strip_legacy_automation_prefix(text(input, "text")).map_or(Value::Null, |body| {
        json!({ "text": body, "taskId": parse_legacy_automation_message_id(text(input, "id")) })
    })
}

#[test]
fn rust_rules_give_the_answers_of_the_typescript_runtime_rules() {
    golden::replay(
        include_str!("fixtures/runtime-rules.json"),
        &[
            ("defaultBranchConfirmation", default_branch_confirmation),
            ("legacyAutomation", legacy_automation),
            ("modelSelectionMatch", model_selection_match),
            ("toolOutputFailure", |input| {
                json!(output_text_indicates_failure(text(input, "text")))
            }),
        ],
    );
}
