use super::super::testkit;
#[tokio::test]
async fn recorded_get_contracts() {
    for file in testkit::fixtures("issues") {
        if file.contains("/get-") || file.contains("/comments-") || file.contains("/search-") {
            testkit::replay(&file).await;
        }
    }
}
