//! Recorded GitLab action, update, and label contracts.

use serde_json::{Value, json};

use super::testkit::{self, Exchange, Fixture};

#[tokio::test]
async fn recorded_action_update_and_label_contracts() {
    testkit::run_prefixes(&["action-", "update-", "labels-"]).await;
}

#[tokio::test]
async fn labels_page_limit_marks_candidates_truncated() {
    let exchanges = vec![
        Exchange::get_json(
            "/api/v4/projects/team%2Frepo/merge_requests/7?include_diverged_commits_count=true",
            200,
            json!({
                "iid": 7,
                "title": "T",
                "web_url": "{{origin}}/team/repo/-/merge_requests/7",
                "source_branch": "f",
                "target_branch": "main",
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-02T00:00:00Z",
                "labels": []
            }),
        ),
        Exchange::get_json(
            "/api/v4/projects/team%2Frepo/labels?per_page=100&include_ancestor_groups=true",
            200,
            Value::Array((0..100).map(|i| json!({"name": format!("l{i}")})).collect()),
        ),
    ];
    let fixture = Fixture::new(
        "labels-page-limit",
        "pr.label_candidates",
        json!({"host": "{{host}}", "repository": "team/repo", "number": 7}),
        Some(json!({
            "candidates": (0..100).map(|i| json!({
                "name": format!("l{i}"),
                "color": null,
                "description": null,
                "isApplied": false
            })).collect::<Vec<_>>(),
            "truncated": true
        })),
        None,
        exchanges,
    );
    testkit::run_fixture(&fixture).await.unwrap();
}
