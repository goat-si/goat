use super::super::testkit;

#[tokio::test]
async fn recorded_metadata_contracts() {
    for fixture in testkit::fixtures("metadata") {
        testkit::replay(&fixture).await;
    }
}
