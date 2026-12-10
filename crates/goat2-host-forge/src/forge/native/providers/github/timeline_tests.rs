use super::super::testkit;
use super::bound_review_hunks;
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
