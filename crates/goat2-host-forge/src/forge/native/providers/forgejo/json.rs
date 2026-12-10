//! Response schemas from `forgejoPullRequestJson.ts:19-119`.
//!
//! Required nullable fields use `required_nullable` so missing fields are rejected. Optional
//! non-nullable fields use `optional_non_null` so an explicit null is rejected, like Effect Schema.

use serde::{Deserialize, Deserializer};

fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

fn optional_non_null<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct User {
    pub login: String,
    pub full_name: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Label {
    pub id: i64,
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Permissions {
    pub push: bool,
    // These fields are decoded to preserve the v1 schema's validation even when mapping does not use them.
    #[serde(rename = "admin")]
    pub _admin: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Repository {
    pub full_name: String,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub permissions: Option<Permissions>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub archived: Option<bool>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub allow_merge_commits: Option<bool>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub allow_squash_merge: Option<bool>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub allow_rebase: Option<bool>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub allow_fast_forward_only_merge: Option<bool>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub allow_rebase_update: Option<bool>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub default_delete_branch_after_merge: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Branch {
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub label: Option<String>,
    pub sha: String,
    #[serde(deserialize_with = "required_nullable")]
    pub repo: Option<Repository>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct PullRequest {
    pub number: i64,
    pub title: String,
    #[serde(deserialize_with = "required_nullable")]
    pub body: Option<String>,
    pub html_url: String,
    #[serde(deserialize_with = "required_nullable")]
    pub user: Option<User>,
    pub state: String,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub draft: Option<bool>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub flow: Option<i64>,
    pub merged: bool,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub mergeable: Option<bool>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub is_locked: Option<bool>,
    pub head: Branch,
    pub base: Branch,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub merge_base: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(deserialize_with = "required_nullable")]
    pub closed_at: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub merged_at: Option<String>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub changed_files: Option<i64>,
    #[serde(default, rename = "comments", deserialize_with = "optional_non_null")]
    pub _comments: Option<i64>,
    #[serde(deserialize_with = "required_nullable")]
    pub labels: Option<Vec<Label>>,
    pub requested_reviewers: Option<Vec<User>>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Comment {
    pub id: i64,
    pub body: String,
    #[serde(deserialize_with = "required_nullable")]
    pub user: Option<User>,
    pub created_at: String,
    pub updated_at: Option<String>,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub html_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Review {
    pub id: i64,
    pub body: String,
    #[serde(deserialize_with = "required_nullable")]
    pub user: Option<User>,
    pub state: String,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub dismissed: Option<bool>,
    pub submitted_at: String,
    #[serde(default, deserialize_with = "optional_non_null")]
    pub html_url: Option<String>,
    pub comments_count: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct ReviewComment {
    #[serde(flatten)]
    pub comment: Comment,
    pub path: String,
    pub position: i64,
    pub original_position: i64,
    #[serde(rename = "commit_id")]
    pub _commit_id: String,
    #[serde(rename = "original_commit_id")]
    pub _original_commit_id: String,
    #[serde(deserialize_with = "required_nullable")]
    pub resolver: Option<User>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Commit {
    pub sha: String,
    #[serde(deserialize_with = "required_nullable")]
    pub author: Option<User>,
    pub commit: CommitInfo,
    pub parents: Vec<CommitParent>,
    pub stats: Option<CommitStats>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct CommitInfo {
    pub message: String,
    pub committer: Committer,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Committer {
    pub date: String,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct CommitParent {
    pub sha: String,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct CommitStats {
    pub additions: i64,
    pub deletions: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Status {
    #[serde(default, deserialize_with = "optional_non_null")]
    pub id: Option<i64>,
    pub context: String,
    pub status: String,
    #[serde(deserialize_with = "required_nullable")]
    pub description: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub target_url: Option<String>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Reaction {
    pub content: String,
    #[serde(deserialize_with = "required_nullable")]
    pub user: Option<User>,
}

/// `forgejoHeadBranch`, `forgejoPullRequests.ts:22-31`.
pub(super) fn head_branch(pr: &PullRequest) -> &str {
    if pr.head.reference.starts_with("refs/pull/")
        && pr.head.repo.is_some()
        && pr.flow != Some(1)
        && let Some(label) = pr.head.label.as_deref().filter(|label| !label.is_empty())
    {
        label
    } else {
        &pr.head.reference
    }
}

/// `forgejoActor`, `forgejoPullRequestJson.ts:121-126`.
pub(super) fn actor(user: Option<&User>) -> serde_json::Value {
    use serde_json::{Value, json};
    match user.filter(|user| !user.login.is_empty()) {
        Some(user) => json!({
            "login": user.login,
            "name": user.full_name.as_deref().filter(|value| !value.is_empty()),
            "avatarUrl": user.avatar_url.as_deref().filter(|value| !value.is_empty()),
        }),
        None => Value::Null,
    }
}

/// `toIsoUtc`, `forgejoPullRequestJson.ts:128-130`. Invalid dates are retained verbatim.
fn iso_utc(value: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(value).map_or_else(
        |_| value.to_owned(),
        |date| {
            date.with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        },
    )
}

/// `forgejoChangeRequest`, `forgejoPullRequestJson.ts:132-160`.
pub(super) fn change_request(pr: &PullRequest) -> serde_json::Value {
    use serde_json::json;
    let title_upper = pr.title.to_ascii_uppercase();
    let labels: Vec<_> = pr
        .labels
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|label| {
            json!({
                "name": label.name,
                "color": label.color,
                "description": label.description.as_deref().filter(|value| !value.is_empty()),
            })
        })
        .collect();
    let reviewers: Vec<_> = pr
        .requested_reviewers
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|user| &user.login)
        .collect();
    json!({
        "number": pr.number, "title": pr.title, "url": pr.html_url,
        "author": actor(pr.user.as_ref()), "headBranch": head_branch(pr),
        "baseBranch": pr.base.reference,
        "headRepositoryNameWithOwner": pr.head.repo.as_ref().map(|repo| &repo.full_name),
        "state": if pr.merged { "merged" } else if pr.state == "closed" { "closed" } else { "open" },
        "isDraft": pr.draft.unwrap_or(title_upper.starts_with("[WIP]") || title_upper.starts_with("WIP:")),
        "mergeability": if pr.mergeable == Some(true) { "mergeable" } else { "unknown" },
        "additions": pr.additions.unwrap_or(0), "deletions": pr.deletions.unwrap_or(0),
        "createdAt": iso_utc(&pr.created_at), "updatedAt": iso_utc(&pr.updated_at),
        "closedAt": pr.closed_at.as_deref().map(iso_utc), "mergedAt": pr.merged_at.as_deref().map(iso_utc),
        "reviewRequestLogins": reviewers, "labels": labels,
    })
}

/// `forgejoComment`, `forgejoPullRequestJson.ts:162-177`.
pub(super) fn comment(comment: &Comment) -> serde_json::Value {
    use serde_json::json;
    let created = iso_utc(&comment.created_at);
    let edited = comment.updated_at.as_deref().map(iso_utc);
    let mut result = json!({"id": comment.id.to_string(), "kind":"issue-comment",
        "author":actor(comment.user.as_ref()), "body":comment.body, "createdAt":created,
        "url":comment.html_url.as_deref().filter(|value| !value.is_empty()),
        "path":null, "reviewState":null});
    if let Some(edited) = edited.filter(|edited| *edited != created) {
        result["editedAt"] = json!(edited);
    }
    result
}

/// `forgejoReview`, `forgejoPullRequestJson.ts:179-196`.
pub(super) fn review(review: &Review) -> serde_json::Value {
    use serde_json::json;
    let state = if review.dismissed == Some(true) {
        "DISMISSED"
    } else if review.state == "REQUEST_CHANGES" {
        "CHANGES_REQUESTED"
    } else if review.state == "COMMENT" {
        "COMMENTED"
    } else {
        &review.state
    };
    json!({"id":format!("review:{}", review.id), "kind":"review", "author":actor(review.user.as_ref()),
        "body":review.body, "createdAt":iso_utc(&review.submitted_at),
        "url":review.html_url.as_deref().filter(|value| !value.is_empty()), "path":null, "reviewState":state})
}

/// `forgejoReviewThread`, `forgejoPullRequestJson.ts:198-212`.
pub(super) fn review_thread(item: &ReviewComment) -> serde_json::Value {
    use serde_json::json;
    let old_side = item.position == 0 && item.original_position > 0;
    let line = if old_side {
        item.original_position
    } else {
        item.position
    };
    json!({"id":item.comment.id.to_string(), "path":item.path,
        "line":(line > 0).then_some(line), "side":if old_side {"left"} else {"right"},
        "isResolved":item.resolver.is_some(), "isOutdated":false, "comments":[comment(&item.comment)]})
}

/// `forgejoCommit`, `forgejoPullRequestJson.ts:214-227`.
pub(super) fn commit(item: &Commit) -> serde_json::Value {
    use serde_json::{Value, json};
    let person = actor(item.author.as_ref());
    let people = if person.is_null() {
        vec![]
    } else {
        vec![person]
    };
    let mut result = json!({"oid":item.sha, "messageHeadline":item.commit.message.split('\n').next().unwrap_or(""),
        "committedDate":iso_utc(&item.commit.committer.date), "authors":people});
    if let Some(stats) = &item.stats {
        result["additions"] = Value::from(stats.additions);
        result["deletions"] = Value::from(stats.deletions);
    }
    result
}

/// `forgejoReactions`, `forgejoPullRequestJson.ts:273-298`.
pub(super) fn reactions(items: &[Reaction], viewer: &str) -> serde_json::Value {
    use serde_json::json;
    let names = [
        ("thumbs-up", "+1"),
        ("thumbs-down", "-1"),
        ("laugh", "laugh"),
        ("hooray", "hooray"),
        ("confused", "confused"),
        ("heart", "heart"),
        ("rocket", "rocket"),
        ("eyes", "eyes"),
    ];
    let result: Vec<_> = names.into_iter().filter_map(|(content, emoji)| {
        let matching: Vec<_> = items.iter().filter(|item| item.content == emoji).collect();
        if matching.is_empty() { return None; }
        let actors: Vec<_> = matching.iter().filter_map(|item| item.user.as_ref())
            .map(|user| user.login.as_str()).filter(|login| !login.is_empty() && *login != viewer).collect();
        let reacted = matching.iter().any(|item| item.user.as_ref().is_some_and(|user| user.login == viewer));
        Some(json!({"content":content,"count":matching.len(),"actors":actors,"viewerHasReacted":reacted}))
    }).collect();
    json!(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nullable_fields_must_be_present_and_optional_fields_refuse_null() {
        let valid = json!({"ref":"main","sha":"abc","repo":null});
        assert!(serde_json::from_value::<Branch>(valid.clone()).is_ok());
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove("repo");
        assert!(serde_json::from_value::<Branch>(missing).is_err());
        let mut null_label = valid;
        null_label["label"] = json!(null);
        assert!(serde_json::from_value::<Branch>(null_label).is_err());
    }

    #[test]
    fn deleted_branch_and_draft_are_mapped() {
        let raw = json!({
            "number": 12, "title": "WIP: work", "body": null,
            "html_url": "https://example.test/o/r/pulls/12", "user": null,
            "state": "open", "merged": false,
            "head": {"ref":"refs/pull/12/head", "label":"alice:topic", "sha":"abc", "repo":{"full_name":"o/r"}},
            "base": {"ref":"main", "sha":"def", "repo":{"full_name":"o/r"}},
            "created_at":"2026-01-02T01:00:00+01:00", "updated_at":"bad date",
            "closed_at":null, "merged_at":null, "labels":null
        });
        let pr: PullRequest = serde_json::from_value(raw).unwrap();
        let mapped = change_request(&pr);
        assert_eq!(mapped["headBranch"], "alice:topic");
        assert_eq!(mapped["isDraft"], true);
        assert_eq!(mapped["createdAt"], "2026-01-02T00:00:00.000Z");
        assert_eq!(mapped["updatedAt"], "bad date");
    }

    #[test]
    fn maps_comment_review_and_reactions() {
        let comment_value = json!({"id":4,"body":"hello","user":{"login":"alice"},
            "created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:01:00Z"});
        let item: Comment = serde_json::from_value(comment_value).unwrap();
        let mapped = comment(&item);
        assert_eq!(mapped["id"], "4");
        assert_eq!(mapped["editedAt"], "2026-01-01T00:01:00.000Z");
        let review_value = json!({"id":7,"body":"","user":null,"state":"REQUEST_CHANGES",
            "submitted_at":"bad", "comments_count":0});
        let item: Review = serde_json::from_value(review_value).unwrap();
        assert_eq!(review(&item)["reviewState"], "CHANGES_REQUESTED");
        let emoji: Vec<Reaction> = serde_json::from_value(json!([
            {"content":"+1","user":{"login":"me"}},
            {"content":"+1","user":{"login":"alice"}}
        ]))
        .unwrap();
        let mapped = reactions(&emoji, "me");
        assert_eq!(mapped[0]["count"], 2);
        assert_eq!(mapped[0]["viewerHasReacted"], true);
        assert_eq!(mapped[0]["actors"], json!(["alice"]));
    }

    #[test]
    fn integer_fields_reject_fractional_values() {
        let label = json!({"id": 1.5, "name": "x"});
        assert!(serde_json::from_value::<Label>(label).is_err());
    }
}
