//! Contract replay for the GitLab activity port.

use serde_json::{Value, json};

use super::testkit::{self, Exchange, Fixture};

const AWARDS_QUERY: &str = "query($fullPath: ID!, $iid: String!, $cursor: String) {\n  currentUser { username }\n  project(fullPath: $fullPath) {\n    mergeRequest(iid: $iid) {\n      awardEmoji { nodes { name user { username } } }\n      notes(first: 100, after: $cursor) {\n        pageInfo { hasNextPage endCursor }\n        nodes { id author { username bot } lastEditedAt lastEditedBy { username } resolved awardEmoji { nodes { name user { username } } } }\n      }\n    }\n  }\n}";
const PERMS_QUERY: &str = "query($fullPath: ID!, $iid: String!) {\n  project(fullPath: $fullPath) {\n    mergeRequest(iid: $iid) {\n      userPermissions { adminMergeRequest }\n    }\n  }\n}";

fn common_exchanges() -> Vec<Exchange> {
    vec![
        Exchange::get_json(
            "/api/v4/projects/team%2Frepo/merge_requests/7/commits?per_page=100&with_stats=true",
            200,
            json!([]),
        ),
        Exchange::get_json(
            "/api/v4/projects/team%2Frepo/merge_requests/7?include_diverged_commits_count=true",
            200,
            json!({
                "iid": 7,
                "title": "T",
                "web_url": "{{origin}}/team/repo/-/merge_requests/7",
                "source_branch": "feature",
                "target_branch": "main",
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-02T00:00:00Z"
            }),
        ),
        Exchange::post_json(
            "/api/graphql",
            json!({"query": PERMS_QUERY, "variables": {"fullPath": "team/repo", "iid": "7"}}),
            200,
            json!({"data": {"project": {"mergeRequest": {"userPermissions": {"adminMergeRequest": false}}}}}),
        ),
    ]
}

fn awards_exchange(cursor: Option<&str>, page_info: Value) -> Exchange {
    Exchange::post_json(
        "/api/graphql",
        json!({"query": AWARDS_QUERY, "variables": {"fullPath": "team/repo", "iid": "7", "cursor": cursor}}),
        200,
        json!({
            "data": {
                "currentUser": {"username": "alice"},
                "project": {"mergeRequest": {"awardEmoji": {"nodes": []}, "notes": {"nodes": [], "pageInfo": page_info}}}
            }
        }),
    )
}

#[tokio::test]
async fn recorded_timeline_scenarios() {
    testkit::run_prefixes(&["timeline-"]).await;
}

#[tokio::test]
async fn timeline_page_limits_sets_comments_truncated() {
    let notes_page: Vec<Value> = (0..100)
        .map(|i| json!({"id": i, "body": "ignored", "created_at": "2026-01-01T00:00:00Z", "system": true}))
        .collect();
    let discs_page: Vec<Value> = (0..100)
        .map(|i| json!({"id": i.to_string(), "notes": []}))
        .collect();
    let mut exchanges = common_exchanges();
    exchanges.push(awards_exchange(None, json!({"hasNextPage": false})));
    for page in 1..=10 {
        exchanges.push(Exchange::get_json(
            format!("/api/v4/projects/team%2Frepo/merge_requests/7/notes?per_page=100&page={page}&order_by=created_at&sort=asc"),
            200,
            Value::Array(notes_page.clone()),
        ));
        exchanges.push(Exchange::get_json(
            format!(
                "/api/v4/projects/team%2Frepo/merge_requests/7/discussions?per_page=100&page={page}"
            ),
            200,
            Value::Array(discs_page.clone()),
        ));
    }
    let fixture = Fixture::new(
        "timeline-page-limits",
        "pr.timeline",
        json!({"host": "{{host}}", "repository": "team/repo", "number": 7}),
        Some(
            json!({"reactions": [], "comments": [], "commentCount": 0, "commentsTruncated": true, "reviewThreads": [], "commits": []}),
        ),
        None,
        exchanges,
    );
    testkit::run_fixture(&fixture).await.unwrap();
}

#[tokio::test]
async fn timeline_pagination_follows_rest_and_graphql_pages() {
    let mut exchanges = common_exchanges();
    exchanges.extend([
        Exchange::get_json(
            "/api/v4/projects/team%2Frepo/merge_requests/7/notes?per_page=100&page=1&order_by=created_at&sort=asc",
            200,
            Value::Array((0..100).map(|i| json!({"id": i, "body": "", "created_at": "2026-01-01"})).collect()),
        ),
        Exchange::get_json(
            "/api/v4/projects/team%2Frepo/merge_requests/7/notes?per_page=100&page=2&order_by=created_at&sort=asc",
            200,
            json!([{"id": 101, "body": "second page", "created_at": "2026-01-01"}]),
        ),
        Exchange::get_json(
            "/api/v4/projects/team%2Frepo/merge_requests/7/discussions?per_page=100&page=1",
            200,
            Value::Array((0..100).map(|i| json!({"id": i.to_string(), "notes": []})).collect()),
        ),
        Exchange::get_json(
            "/api/v4/projects/team%2Frepo/merge_requests/7/discussions?per_page=100&page=2",
            200,
            json!([]),
        ),
        awards_exchange(None, json!({"hasNextPage": true, "endCursor": "next"})),
        awards_exchange(Some("next"), json!({"hasNextPage": false, "endCursor": null})),
    ]);
    let fixture = Fixture::new(
        "timeline-pagination",
        "pr.timeline",
        json!({"host": "{{host}}", "repository": "team/repo", "number": 7}),
        Some(json!({
            "reactions": [],
            "comments": [{
                "id": "101",
                "kind": "issue-comment",
                "author": null,
                "body": "second page",
                "createdAt": "2026-01-01",
                "url": "{{origin}}/team/repo/-/merge_requests/7#note_101",
                "path": null,
                "reviewState": null,
                "reactions": []
            }],
            "commentCount": 1,
            "commentsTruncated": false,
            "reviewThreads": [],
            "commits": []
        })),
        None,
        exchanges,
    );
    testkit::run_fixture(&fixture).await.unwrap();
}
