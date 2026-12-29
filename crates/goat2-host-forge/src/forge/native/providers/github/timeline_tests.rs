use super::super::testkit;
use super::bound_review_hunks;
use crate::forge::native::replay::ContractFixture;
use serde_json::json;

#[test]
fn hunk_budget_retains_comments_and_drops_only_oversized_metadata() {
    let mut value = json!({"reviewThreads": [{"comments": [
        {"id": "a", "diffHunk": "ok", "originalLine": 1},
        {"id": "b", "diffHunk": "x".repeat(8193), "originalStartLine": 1, "originalLine": 2},
    ]}], "overviewThreads": [{"comments": [{"id": "c", "diffHunk": "later", "originalLine": 3}]}]});
    bound_review_hunks(&mut value, 100);
    assert_eq!(value["reviewThreads"][0]["comments"][0]["diffHunk"], "ok");
    assert!(
        value["reviewThreads"][0]["comments"][1]
            .get("diffHunk")
            .is_none()
    );
    assert!(
        value["reviewThreads"][0]["comments"][1]
            .get("originalLine")
            .is_none()
    );
    assert!(
        value["overviewThreads"][0]["comments"][0]
            .get("diffHunk")
            .is_none()
    );
}

#[tokio::test]
async fn recorded_timeline_contract() {
    for fixture in testkit::fixtures("timeline") {
        testkit::replay(&fixture).await;
    }
}

#[tokio::test]
async fn reviews_tail_limit_returns_payload_too_large() {
    let mut fixture = ContractFixture::load("github/timeline/reviews-tail.json");
    let template = fixture.exchanges.pop().expect("tail exchange");
    fixture.exchanges[1]
        .response
        .json
        .as_mut()
        .expect("threads")["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0]["comments"]
        ["pageInfo"]["endCursor"] = json!("0");
    for i in 0..100usize {
        let mut ex = template.clone();
        ex.request.json.as_mut().expect("request json")["variables"]["after"] =
            json!(i.to_string());
        ex.response.json = Some(json!({
            "data": {
                "viewer": {"login": "viewer"},
                "repository": {"pullRequest": {"id": "PR_7"}},
                "node": {
                    "__typename": "PullRequestReviewThread",
                    "pullRequest": {"id": "PR_7"},
                    "comments": {
                        "totalCount": 2,
                        "pageInfo": {"hasNextPage": true, "endCursor": (i + 1).to_string()},
                        "nodes": []
                    }
                }
            }
        }));
        fixture.exchanges.push(ex);
    }
    fixture.name = "timeline stops after 100 thread cursors".into();
    fixture.rpc.result = None;
    fixture.rpc.error = Some("payload_too_large".into());
    testkit::replay_fixture(fixture).await;
}
