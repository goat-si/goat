//! Contract tests for W5 GitLab writes.

use serde_json::json;

use super::testkit::{self, Exchange, Fixture};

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

#[tokio::test]
async fn reaction_page_limit_returns_result_unknown() {
    let mut exchanges = vec![Exchange::get_json(
        "/api/v4/user",
        200,
        json!({"username": "alice"}),
    )];
    for page in 1..=100 {
        exchanges.push(Exchange::get_json(
            format!(
                "/api/v4/projects/team%2Frepo/merge_requests/7/award_emoji?per_page=100&page={page}"
            ),
            200,
            json!([{"id": page, "name": "heart", "user": {"username": "bob"}}]),
        ));
    }
    let fixture = Fixture::new(
        "reaction-page-limit",
        "pr.set_reaction",
        json!({"host": "{{host}}", "repository": "team/repo", "number": 7, "content": "heart", "reacted": false}),
        None,
        Some("result_unknown"),
        exchanges,
    );
    testkit::run_fixture(&fixture).await.unwrap();
}
