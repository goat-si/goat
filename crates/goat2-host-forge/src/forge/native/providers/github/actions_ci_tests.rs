use super::super::super::testkit;
#[tokio::test]
async fn recorded_ci_actions() {
    for fixture in testkit::fixtures("actions-ci") {
        testkit::replay(&fixture).await;
    }
}

#[test]
fn workflow_yaml_subset_fails_closed() {
    use super::{strict_json, strict_yaml};
    let simple = b"name: Deploy\non:\n  workflow_dispatch:\n    inputs:\n      environment:\n        type: choice\n        required: true\n        options:\n          - dev\n          - prod\n";
    let parsed = strict_yaml::parse(simple).unwrap();
    assert_eq!(
        parsed["on"]["workflow_dispatch"]["inputs"]["environment"]["options"][1],
        "prod"
    );
    assert!(strict_yaml::parse(b"on: workflow_dispatch\non: push\n").is_none());
    assert!(strict_yaml::parse(b"on: &x workflow_dispatch\n").is_none());
    assert!(strict_json::parse(br#"{"on":"workflow_dispatch","on":"push"}"#).is_none());
}
