//! The choices and the requests of a start. The cases that the phones share are in `tests/fixtures/cloud-agent-start.json`.

use serde_json::{Value, json};

use super::*;

fn overview(models: &Value) -> String {
    let capabilities = json!({ "operatingSystems": [], "vmPresets": [], "models": models, "githubAccess": "provider_app",
        "steer": true, "sleep": false, "keepAwake": false, "spendingLimit": false, "resourceSamples": false });
    json!({ "kind": "overview", "providers": [{ "providerId": "codexCloud", "available": true, "selectedInstanceId": "codex",
        "accounts": [{ "providerInstanceId": "codex", "state": "ready", "capabilities": capabilities }] }] })
    .to_string()
}

fn chosen(effort: &str) -> Value {
    json!({ "account": { "providerId": "codexCloud", "providerInstanceId": "codex" },
        "model": { "id": "terra", "label": "Terra" }, "effort": effort })
}

fn start(overview: &str, step: &Value) -> Result<Value, CloudAgentsError> {
    let request = cloud_start_request(overview, &step.to_string())?;
    Ok(serde_json::from_str(&request).expect("JSON"))
}

/// Every step of a person leads to a form whose choice can be handed back as it is.
#[test]
fn a_choice_survives_the_way_through_an_app() {
    let overview = overview(&json!([{ "id": "terra", "label": "Terra", "efforts": ["high"] }]));
    let mut input = json!({});
    for change in [
        json!({ "kind": "model", "id": "terra" }),
        json!({ "kind": "effort", "value": "high" }),
    ] {
        input["change"] = change;
        let form = cloud_start_form(&overview, &input.to_string()).expect("a form");
        input = json!({ "choice": form.choice });
    }
    assert_eq!(input["choice"], chosen("high"));
}

/// Nothing is put in place of a choice, whatever the account offers now.
#[test]
fn a_gone_choice_never_becomes_a_request() {
    for (models, code) in [
        (json!([]), "model_gone"),
        (json!([{ "id": "luna", "efforts": ["high"] }]), "model_gone"),
        (json!([{ "id": "terra", "efforts": [] }]), "effort_gone"),
        (
            json!([{ "id": "terra", "efforts": ["low"] }]),
            "effort_gone",
        ),
    ] {
        let overview = overview(&models);
        let step = json!({ "kind": "start", "choice": chosen("high"), "message": "Go" });
        assert_eq!(
            start(&overview, &step).unwrap_err().code(),
            code,
            "{models}"
        );
        let kept = cloud_start_form(&overview, &json!({ "choice": chosen("high") }).to_string());
        assert_eq!(json!(kept.expect("a form").choice), chosen("high"));
    }
}

/// Without the accounts nothing is known about the choice.
#[test]
fn a_start_without_an_overview_is_refused() {
    let step = json!({ "kind": "start", "choice": chosen("high"), "message": "Go" });
    assert_eq!(start("", &step).unwrap_err().code(), "account_gone");
    assert_eq!(start("{", &step).unwrap_err().code(), "invalid_result");
}

#[test]
fn the_message_and_the_title_keep_the_limits_of_the_host() {
    let overview = overview(&json!([]));
    let step = |message: &str| {
        let account = chosen("high")["account"].clone();
        json!({ "kind": "start", "choice": { "account": account }, "message": message })
    };
    let long = "가".repeat(100_001);
    let refused = start(&overview, &step(&long)).unwrap_err();
    assert_eq!(refused.code(), "message_too_long");
    let whole = "가".repeat(100_000);
    let sent = start(&overview, &step(&whole)).expect("a request");
    assert_eq!(sent["input"]["prompt"].as_str(), Some(whole.as_str()));
    assert_eq!(
        sent["input"]["title"].as_str(),
        Some("가".repeat(200).as_str())
    );
    let lines = start(&overview, &step("\n  Fix it \nplease")).expect("a request");
    assert_eq!(lines["input"]["title"], "Fix it");
}

#[test]
fn a_refusal_never_repeats_the_message() {
    let overview = overview(&json!([]));
    let step = json!({ "kind": "start", "choice": chosen("high"), "message": "planted" });
    assert!(
        !start(&overview, &step)
            .unwrap_err()
            .to_string()
            .contains("planted")
    );
    let wrong = json!({ "choice": { "model": "planted" } }).to_string();
    let error = cloud_start_form(&overview, &wrong).unwrap_err();
    assert_eq!(error.code(), "invalid_request");
    assert!(!error.to_string().contains("planted"));
}

/// A start costs money, so an unanswered one is never sent as new without a question.
#[test]
fn an_unanswered_start_is_repeated_or_asked_about() {
    let outcome = |code| cloud_step_outcome(None, code, None);
    assert_eq!(
        cloud_start_retry(Some(outcome(None)), true),
        CloudStartRetry::Repeat
    );
    for (code, is_same) in [
        (None, false),
        (Some("unknown_outcome"), true),
        (Some("internal"), true),
    ] {
        assert_eq!(
            cloud_start_retry(Some(outcome(code)), is_same),
            CloudStartRetry::Ask,
            "{code:?}"
        );
    }
    assert_eq!(cloud_start_retry(None, true), CloudStartRetry::New);
}
