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
    pub admin: bool,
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
    #[serde(default, deserialize_with = "optional_non_null")]
    pub comments: Option<i64>,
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
    pub commit_id: String,
    pub original_commit_id: String,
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
    fn integer_fields_reject_fractional_values() {
        let label = json!({"id": 1.5, "name": "x"});
        assert!(serde_json::from_value::<Label>(label).is_err());
    }
}
