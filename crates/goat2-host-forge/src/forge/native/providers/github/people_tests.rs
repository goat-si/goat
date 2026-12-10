use super::super::testkit;

#[tokio::test]
async fn people_recordings_match_helper() {
    for fixture in testkit::fixtures("people") {
        testkit::replay(&fixture).await;
    }
}
