use super::super::testkit;

#[tokio::test]
async fn recorded_diff_contract() {
    for fixture in testkit::fixtures("diff") {
        testkit::replay(&fixture).await;
    }
}
