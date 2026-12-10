use super::super::testkit;

#[tokio::test]
async fn recorded_summary_contracts() {
    for fixture in testkit::fixtures("summary") {
        testkit::replay(&fixture).await;
    }
}
