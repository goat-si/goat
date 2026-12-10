#[tokio::test]
async fn replays_action_queue_contracts() {
    for fixture in super::super::super::testkit::fixtures("actions-queue") {
        super::super::super::testkit::replay(&fixture).await;
    }
}
