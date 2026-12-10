#[tokio::test]
async fn helper_recordings() {
    for fixture in super::super::testkit::fixtures("search") {
        super::super::testkit::replay(&fixture).await;
    }
}
