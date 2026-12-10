use super::super::super::testkit;
#[tokio::test]
async fn recorded_ci_actions() {
    for fixture in testkit::fixtures("actions-ci") {
        testkit::replay(&fixture).await;
    }
}

#[test]
fn dispatch_values_follow_validate_dispatch_inputs() {
    use serde_json::{Map, Value, json};
    let source = "name: Deploy\non:\n  workflow_dispatch:\n    inputs:\n      environment:\n        type: choice\n        required: true\n        options:\n          - dev\n          - prod\n      dry:\n        type: boolean\n        default: false\n      count:\n        type: number\n";
    let fields = super::super::super::ci::dispatch_inputs(source)
        .unwrap()
        .unwrap();
    let values = |v: Value| -> Map<String, Value> { v.as_object().unwrap().clone() };
    let check = |v: Value| super::dispatch::validate_for_tests(&fields, &values(v));
    assert_eq!(
        check(json!({"environment": "prod", "dry": "", "count": "0x10"})),
        Some(values(json!({"environment": "prod", "count": "0x10"})))
    );
    for refused in [
        json!({}),
        json!({"environment": "staging"}),
        json!({"environment": "dev", "dry": "yes"}),
        json!({"environment": "dev", "count": "Infinity"}),
        json!({"environment": "dev", "other": "x"}),
        json!({"environment": 1}),
    ] {
        assert_eq!(check(refused.clone()), None, "{refused}");
    }
    assert_eq!(
        super::super::super::ci::dispatch_inputs("on: push\n"),
        Ok(None)
    );
    assert!(super::super::super::ci::dispatch_inputs("on: &x workflow_dispatch\n").is_err());
}
