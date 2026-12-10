//! Decoder cases from v1's bitbucketPullRequestJson tests.

use serde_json::json;

use super::*;

fn raw() -> Value {
    json!({
        "id": 7, "title": "Fix", "description": null, "state": "MERGED", "draft": false,
        "author": {"nickname": "ann", "display_name": "Ann", "uuid": "{a}", "links": {"avatar": {"href": "https://x/a.png"}}},
        "source": {"branch": {"name": " feature "}, "commit": {"hash": "abcdef0"}, "repository": {"full_name": "fork/web"}},
        "destination": {"branch": {"name": "main"}},
        "created_on": "2026-01-01T00:00:00.123456+00:00", "updated_on": "2026-01-02T00:00:00+00:00",
        "closed_on": null,
        "reviewers": [{"display_name": "Bo", "uuid": "{b}"}],
        "participants": [{"user": {"nickname": "bo"}, "approved": true, "participated_on": "2026-01-03T00:00:00+00:00"}],
        "links": {"html": {"href": "https://bitbucket.org/acme/web/pull-requests/7"}}
    })
}

#[test]
fn pull_requests_decode_like_v1() {
    let decoded = pull_request(&raw()).unwrap();
    assert_eq!(decoded.state, "merged");
    assert_eq!(decoded.head_branch, "feature");
    assert_eq!(decoded.head_repository.as_deref(), Some("fork/web"));
    assert_eq!(decoded.created_at, "2026-01-01T00:00:00.123Z");
    assert_eq!(decoded.reviewer_ids, vec!["{b}".to_owned()]);
    assert_eq!(decoded.reviews[0]["reviewState"], "approved");
    assert_eq!(decoded.reviews[0]["id"], "7:bo");
    let mut wrong = raw();
    wrong["draft"] = json!(null);
    assert_eq!(pull_request(&wrong), Err(Invalid));
}

#[test]
fn statuses_dedupe_by_key_and_sort_failures_first() {
    let page = json!({"values": [
        {"key": "ci", "name": "build", "state": "INPROGRESS"},
        {"key": "ci", "name": "build", "state": "SUCCESSFUL"},
        {"key": "lint", "name": "build", "state": "FAILED", "url": " https://x "},
        {"name": 3}
    ]});
    let checks = statuses(&page).unwrap().items;
    assert_eq!(checks.len(), 2);
    assert_eq!(
        (
            checks[0].name.as_str(),
            checks[0].status.as_str(),
            checks[0].url.as_deref()
        ),
        ("lint / build", "failure", Some("https://x"))
    );
    assert_eq!(
        (checks[1].name.as_str(), checks[1].status.as_str()),
        ("ci / build", "success")
    );
}

#[test]
fn threads_gather_replies_under_inline_roots() {
    let page = json!({"values": [
        {"id": 1, "content": {"raw": "root"}, "created_on": "2026-01-01T00:00:00+00:00", "inline": {"path": "a.rs", "to": 4}},
        {"id": 2, "content": {"raw": "reply"}, "created_on": "2026-01-02T00:00:00+00:00", "parent": {"id": 1}},
        {"id": 3, "content": {"raw": "general"}, "created_on": "2026-01-01T00:00:00+00:00"},
        {"id": 4, "content": {"raw": " "}, "created_on": "2026-01-01T00:00:00+00:00"},
        {"id": 5, "content": {"raw": "gone"}, "created_on": "2026-01-01T00:00:00+00:00", "deleted": true}
    ], "next": " "});
    let (comments, kept, next) = comments(&page).unwrap();
    assert_eq!(next, None);
    assert_eq!(comments.len(), 3);
    assert_eq!(comments[0]["kind"], "review-comment");
    let threads = review_threads(&kept);
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0]["side"], "right");
    assert_eq!(threads[0]["line"], 4);
    assert_eq!(threads[0]["comments"].as_array().unwrap().len(), 2);
}

#[test]
fn permissions_and_commits_follow_v1() {
    assert_eq!(
        repository_permission(&json!({"values": [{"permission": "read"}]})),
        Ok(false)
    );
    assert_eq!(repository_permission(&json!({"values": []})), Ok(true));
    let page = commits(&json!({"values": [
        {"hash": "b", "message": "second\nbody", "date": "2026-01-02T00:00:00+00:00", "author": {"raw": "Ann <a@x>"}},
        {"hash": "a", "message": "first", "date": "2026-01-01T00:00:00+00:00"}
    ]})).unwrap();
    assert_eq!(page.items[0]["oid"], "a");
    assert_eq!(page.items[1]["messageHeadline"], "second");
    assert_eq!(page.items[1]["authors"][0]["login"], "Ann <a@x>");
}
