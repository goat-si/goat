#[tokio::test]
async fn recorded_stack_updates() {
    for fixture in super::super::super::super::testkit::fixtures("actions-stack") {
        super::super::super::super::testkit::replay(&fixture).await;
    }
}
