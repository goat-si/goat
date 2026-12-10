use super::super::testkit;

#[tokio::test]
async fn recorded_detail_contracts() {
    for fixture in testkit::fixtures("detail") {
        testkit::replay(&fixture).await;
    }
}
