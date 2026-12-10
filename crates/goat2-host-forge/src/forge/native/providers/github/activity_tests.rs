use super::super::testkit;
#[tokio::test]
async fn recorded_activity_contract() {
    for fixture in testkit::fixtures("activity") {
        testkit::replay(&fixture).await;
    }
}
