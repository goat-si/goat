use super::super::testkit;

#[tokio::test]
async fn recorded_aggregate_and_page() {
    for fixture in [
        "diff/simple.json",
        "diff/enterprise.json",
        "diff/page.json",
        "diff/page-next.json",
        "diff/page-invalid.json",
        "diff/status-401.json",
        "diff/status-403.json",
        "diff/status-404.json",
        "diff/rate-limit.json",
        "diff/invalid-cursor.json",
    ] {
        testkit::replay(fixture).await;
    }
}

#[tokio::test]
async fn recorded_diff_contract() {
    for fixture in testkit::fixtures("diff") {
        testkit::replay(&fixture).await;
    }
}
