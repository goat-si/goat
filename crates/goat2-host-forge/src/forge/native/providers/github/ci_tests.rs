use super::super::testkit;
#[tokio::test]
async fn recorded_ci_contracts() {
    for fixture in testkit::fixtures("ci") {
        testkit::replay(&fixture).await;
    }
}
#[tokio::test]
async fn pending_deployments_match_helper() {
    testkit::replay("ci/deploy-pending.json").await;
}
#[tokio::test]
async fn empty_dispatch_list_matches_helper() {
    testkit::replay("ci/workflow-dispatch-empty.json").await;
}
