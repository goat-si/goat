#[tokio::test]
async fn replays_review_writes() {
    for fixture in super::super::testkit::fixtures("review-writes") {
        super::super::testkit::replay(&fixture).await;
    }
}

#[tokio::test]
async fn node_id_is_reused_across_writes() {
    use super::super::{backend::GitHubBackend, testkit};
    use crate::forge::native::replay::{ContractFixture, ReplayServer};
    use crate::secrets::SecretValue;

    let fixture = ContractFixture::load("github/review-writes/comment.json");
    let mut exchanges = fixture.exchanges.clone();
    exchanges.push(exchanges[1].clone());
    let server = ReplayServer::start(exchanges, testkit::TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let identity = testkit::identity("github.com", "octocat");
    let token = SecretValue::new(testkit::TOKEN);
    for _ in 0..2 {
        let cx = backend
            .test_context(&identity, &token, "github.com")
            .unwrap();
        GitHubBackend::call(cx, "pr.comment", fixture.rpc.params.clone())
            .await
            .unwrap();
    }
    server.finish().unwrap();
    assert_eq!(server.received().len(), 3);
}
