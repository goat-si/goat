//! Contract tests for W5 GitLab writes.

use super::testkit;

#[tokio::test]
async fn comments_and_discussions_match_the_helper() {
    testkit::run_prefixes(&[
        "comment-",
        "reply-",
        "resolve-",
        "reaction-",
        "reviewers-",
        "review-",
    ])
    .await;
}
