#[tokio::test]
async fn recorded_simple_actions() {
    for fixture in super::super::super::testkit::fixtures("actions-v1-w10b") {
        super::super::super::testkit::replay(&fixture).await;
    }
}
