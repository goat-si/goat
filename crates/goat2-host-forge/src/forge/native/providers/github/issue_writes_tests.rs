use super::super::testkit;
#[tokio::test]
async fn recorded_permission_and_candidate_contracts() {
    for file in testkit::fixtures("issues") {
        if file.contains("capabilities-")
            || file.contains("candidates-")
            || file.contains("-write-")
        {
            testkit::replay(&file).await;
        }
    }
}
