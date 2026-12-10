#[tokio::test]
async fn recorded_simple_actions() {
    for fixture in super::super::super::testkit::fixtures("actions-v1-w10b") {
        super::super::super::testkit::replay(&fixture).await;
    }
}

#[tokio::test]
async fn approval_scenarios() {
    for name in [
        "approve-same-repo",
        "approve-foreign",
        "approve-no-runs",
        "approve-moved",
        "approve-ambiguous",
    ] {
        super::super::super::testkit::replay(&format!("actions-v1-w10b/{name}.json")).await;
    }
}
