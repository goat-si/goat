//! Decoder cases from v1's azureDevOpsPullRequestJson tests.

use serde_json::json;

use super::*;

fn raw_pull_request() -> serde_json::Value {
    json!({
        "pullRequestId": 7, "title": "Fix", "description": null, "status": "completed",
        "mergeStatus": "conflicts", "createdBy": {"displayName": " Bob ", "uniqueName": "bob@x"},
        "reviewers": [{"displayName": "Ann"}, {"displayName": ""}],
        "sourceRefName": " refs/heads/feature ", "targetRefName": "refs/heads/main",
        "creationDate": "2026-01-01T00:00:00Z", "closedDate": "2026-01-02T00:00:00Z",
        "autoCompleteSetBy": {"displayName": "Bob"}, "completionOptions": {"squashMerge": true},
        "repository": {"name": "repo", "project": {"name": "proj"}, "webUrl": "https://dev.azure.com/o/proj/_git/repo/"}
    })
}

#[test]
fn pull_requests_decode_like_v1() {
    let decoded = pull_request(&raw_pull_request()).unwrap().unwrap();
    assert_eq!(
        decoded.url,
        "https://dev.azure.com/o/proj/_git/repo/pullrequest/7"
    );
    assert_eq!(decoded.head_branch, "feature");
    assert_eq!(decoded.state, "merged");
    assert_eq!(decoded.mergeability, "conflicting");
    assert_eq!(decoded.updated_at, "2026-01-02T00:00:00Z");
    assert_eq!(decoded.reviewers.len(), 1);
    assert_eq!(decoded.auto_merge_method, Some("squash"));
    assert_eq!(
        decoded.author.as_ref().map(|a| a.login.as_str()),
        Some("bob@x")
    );
    let mut wrong = raw_pull_request();
    wrong["reviewers"] = json!([{"displayName": 3}]);
    assert_eq!(pull_request(&wrong), Err(Invalid));
    let mut blank = raw_pull_request();
    blank["sourceRefName"] = json!("refs/heads/");
    assert_eq!(pull_request(&blank), Ok(None));
    let batch = pull_request_list(&[json!({"bad": true}), raw_pull_request()]);
    assert_eq!((batch.raw_count, batch.raw_indexes.clone()), (2, vec![1]));
}

#[test]
fn threads_keep_visible_comments_oldest_first() {
    let page = json!({"value": [
        {"id": 2, "threadContext": {"filePath": "/src/a.rs"}, "comments": [
            {"id": 1, "content": "later", "publishedDate": "2026-01-03T00:00:00Z", "author": {"uniqueName": "a@x"}}]},
        {"id": 1, "comments": [
            {"id": 1, "content": "first", "publishedDate": "2026-01-01T00:00:00Z"},
            {"id": 2, "content": "system", "commentType": "system", "publishedDate": "2026-01-01T00:00:00Z"},
            {"id": 3, "content": "  ", "publishedDate": "2026-01-01T00:00:00Z"}]},
        {"id": 3, "isDeleted": true, "comments": [{"id": 1, "content": "gone", "publishedDate": "2026-01-01T00:00:00Z"}]},
        {"id": "bad"}
    ]});
    let comments = threads(&page).unwrap();
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0]["id"], "1:1");
    assert_eq!(comments[0]["kind"], "issue-comment");
    assert_eq!(comments[1]["kind"], "review-comment");
    assert_eq!(comments[1]["path"], "src/a.rs");
    assert_eq!(comments[1]["author"]["login"], "a@x");
}

#[test]
fn policy_checks_follow_v1() {
    let row = |status: &str, extra: serde_json::Value| {
        let mut row = json!({"status": status, "configuration": {"isBlocking": true, "url": "https://x/p/_apis/policy/1", "type": {"id": "0609B952-1397-4640-95EC-E00A01B2C241", "displayName": "Build"}}, "context": {"buildId": 9}});
        if let (Some(row), Some(extra)) = (row.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                row.insert(key.clone(), value.clone());
            }
        }
        row
    };
    let page = policy_checks(
        &[
            row("approved", json!({})),
            row("queued", json!({"context": {"isExpired": true}})),
        ],
        false,
    )
    .unwrap();
    assert_eq!(page.checks[0].status, "success");
    assert_eq!(
        page.checks[0].url.as_deref(),
        Some("https://x/p/_build/results?buildId=9")
    );
    assert_eq!(page.checks[1].status, "action-required");
    assert_eq!(
        page.checks[1].description.as_deref(),
        Some("Expired. Queue it again on Azure DevOps.")
    );
    assert!(policy_checks(&[json!({"status": 1})], false).is_err());
    let other = json!({"status": "approved", "configuration": {"type": {"id": "fa4e907d-c16b-4a4c-9dfa-4916e5d171ab"}}});
    assert_eq!(policy_checks(&[other], false).unwrap().checks.len(), 0);
}

#[test]
fn change_entries_and_viewers_decode() {
    let page = json!({"changeEntries": [
        {"changeType": "delete", "sourceServerItem": "/gone.txt", "item": {"objectId": "x"}},
        {"changeType": "rename, edit", "originalPath": "/old.txt", "item": {"path": "/new.txt", "objectId": "a"}},
        {"changeType": "add", "item": {"path": "/dir", "isFolder": true}},
        {"changeType": "add", "item": {"path": "/link", "gitObjectType": "commit"}}
    ], "nextSkip": 0});
    let changes = iteration_changes(&page).unwrap();
    assert_eq!(changes.next_skip, None);
    assert_eq!(changes.changes.len(), 2);
    assert_eq!(
        (
            changes.changes[0].kind,
            changes.changes[0].path.as_str(),
            changes.changes[0].object_id.clone()
        ),
        ("deleted", "gone.txt", None)
    );
    assert_eq!(
        (
            changes.changes[1].kind,
            changes.changes[1].old_path.as_str()
        ),
        ("rename-changed", "old.txt")
    );
    let viewer = connection_data(&json!({"authenticatedUser": {"id": "ABCDEF01-2345-6789-ABCD-EF0123456789", "properties": {"Account": {"$value": " me@x "}}}})).unwrap();
    assert_eq!(
        (viewer.id.as_str(), viewer.login.as_str()),
        ("abcdef01-2345-6789-abcd-ef0123456789", "me@x")
    );
    assert!(
        connection_data(
            &json!({"authenticatedUser": {"id": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"}})
        )
        .is_none()
    );
    assert!(connection_data(&json!({"authenticatedUser": {"id": "abcdef01-2345-6789-abcd-ef0123456789", "descriptor": "System:PublicAccess;x"}})).is_none());
}
