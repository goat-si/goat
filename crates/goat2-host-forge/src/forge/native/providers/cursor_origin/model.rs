//! Cursor Origin REST decoders and pull request mappings.

use serde::Deserialize;
use serde_json::{Value, json};

/// `originPullRequests.ts:22`: Origin int64 values may be numbers or numeric strings.
#[derive(Clone, Debug)]
pub(super) struct Int64(f64);
impl<'de> Deserialize<'de> for Int64 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(f64),
            String(String),
        }
        let value = match Raw::deserialize(deserializer)? {
            Raw::Number(value) => value,
            Raw::String(value) => value
                .trim()
                .parse::<f64>()
                .map_err(serde::de::Error::custom)?,
        };
        if !value.is_finite() {
            return Err(serde::de::Error::custom("invalid number"));
        }
        Ok(Self(value))
    }
}
impl Int64 {
    pub(super) fn number(&self) -> f64 {
        self.0
    }
    pub(super) fn value(&self) -> Value {
        if self.0.fract() == 0.0 && self.0 >= i64::MIN as f64 && self.0 < i64::MAX as f64 {
            Value::from(self.0 as i64)
        } else {
            json!(self.0)
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ActorPerson {
    pub id: Option<String>,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub handle: Option<String>,
}
// `originPullRequests.ts:24`: app and service-account schemas ignore email and handle;
// decoding them as user fields would incorrectly reject unrelated extra properties.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ActorBot {
    pub id: Option<String>,
    pub display_name: Option<String>,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Actor {
    pub user: Option<ActorPerson>,
    pub app: Option<ActorBot>,
    pub service_account: Option<ActorBot>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct GitRef {
    pub r#ref: String,
    pub sha: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Label {
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Parent {
    pub number: Int64,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Stack {
    pub parent_pull_request: Option<Parent>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MergeCommit {
    pub state: Option<String>,
    pub base_sha: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Version {
    pub head_sha: Option<String>,
    pub base_sha: Option<String>,
    pub potential_merge_commit: Option<MergeCommit>,
}
/// `originPullRequests.ts:78`: pull-request response schema.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pull {
    pub number: Int64,
    pub state: Option<String>,
    pub draft: Option<bool>,
    pub merged: Option<bool>,
    pub title: String,
    pub body: Option<String>,
    pub head: GitRef,
    pub base: GitRef,
    pub author: Option<Actor>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
    pub additions: Option<Int64>,
    pub deletions: Option<Int64>,
    pub changed_files: Option<Int64>,
    pub labels: Option<Vec<Label>>,
    pub web_url: String,
    pub stack: Option<Stack>,
    pub version: Option<Version>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Repository {
    pub name: String,
    pub full_name: Option<String>,
    pub owner: Option<Owner>,
    pub default_branch: Option<String>,
    pub clone_url: Option<String>,
    pub allow_merge_commit: Option<bool>,
    pub allow_squash_merge: Option<bool>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Owner {
    pub slug: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadVersion {
    pub head_sha: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Thread {
    pub id: String,
    pub version: Option<ThreadVersion>,
    pub path: Option<String>,
    pub side: Option<String>,
    pub start_line: Option<Int64>,
    pub end_line: Option<Int64>,
    pub resolved_at: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Comment {
    pub id: String,
    pub thread: Option<Thread>,
    pub body: Option<String>,
    pub author: Option<Actor>,
    pub created_at: String,
    pub updated_at: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Review {
    pub id: String,
    pub author: Option<Actor>,
    pub verdict: Option<String>,
    pub body: Option<String>,
    pub submitted_at: String,
    pub dismissal: Option<Dismissal>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Dismissal {
    pub dismissed_at: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Commit {
    pub sha: String,
    pub commit: CommitData,
    pub stats: Option<Stats>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct CommitData {
    pub author: Option<CommitPerson>,
    pub committer: Option<CommitPerson>,
    pub message: String,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct CommitPerson {
    pub date: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Stats {
    pub additions: Option<Int64>,
    pub deletions: Option<Int64>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct File {
    pub filename: String,
    pub status: Option<String>,
    pub patch: Option<String>,
    pub previous_filename: Option<String>,
    pub changes: Option<Int64>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Check {
    pub name: String,
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub details_url: Option<String>,
    pub output: Option<CheckOutput>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct CheckOutput {
    pub title: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Mergeability {
    pub verdict: Option<String>,
    pub head_sha: Option<String>,
    pub blockers: Option<Vec<Blocker>>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Blocker {
    pub kind: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct RefObject {
    pub object: Option<RefSha>,
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct RefSha {
    pub sha: Option<String>,
}

/// `originPullRequests.ts:267`: actor display uses the first available identity.
pub(super) fn actor(actor: Option<&Actor>) -> Value {
    let Some(actor) = actor else {
        return Value::Null;
    };
    if let Some(user) = &actor.user {
        let login = [&user.handle, &user.email, &user.display_name]
            .into_iter()
            .flatten()
            .map(|s| s.trim())
            .find(|s| !s.is_empty());
        if let Some(login) = login {
            return json!({"login":login,"name":user.display_name,"avatarUrl":null});
        }
    }
    let bot = actor.app.as_ref().or(actor.service_account.as_ref());
    if let Some(bot) = bot {
        let name = [&bot.display_name, &bot.id]
            .into_iter()
            .flatten()
            .map(|s| s.trim())
            .find(|s| !s.is_empty());
        if let Some(name) = name {
            return json!({"login":name,"name":name,"avatarUrl":null,"isBot":true});
        }
    }
    Value::Null
}
/// `originPullRequests.ts:308`: pull state.
pub(super) fn state(pull: &Pull) -> &'static str {
    if pull.merged == Some(true)
        || pull.merged_at.as_ref().is_some_and(|s| !s.is_empty())
        || pull.state.as_deref() == Some("merged")
    {
        "merged"
    } else if pull.state.as_deref() == Some("closed") {
        "closed"
    } else {
        "open"
    }
}
fn timestamp(value: Option<&String>) -> Option<&str> {
    value.map(|s| s.trim()).filter(|s| !s.is_empty())
}
/// `originChangeRequests.ts:14`: base provider change-request mapping.
pub(super) fn change_request(pull: &Pull) -> Value {
    let updated = timestamp(pull.updated_at.as_ref())
        .or_else(|| timestamp(pull.created_at.as_ref()))
        .unwrap_or("1970-01-01T00:00:00.000Z");
    let labels: Vec<_> = pull.labels.as_deref().unwrap_or_default().iter().map(|label| json!({
        "name":label.name, "color":label.color.as_deref().unwrap_or("").strip_prefix('#').unwrap_or(label.color.as_deref().unwrap_or("")), "description":label.description
    })).map(|mut label| { if label["color"] == "" { label["color"] = json!("888888"); } label }).collect();
    json!({"number":pull.number.value(),"title":pull.title,"url":pull.web_url,"author":actor(pull.author.as_ref()),
        "headBranch":pull.head.r#ref,"baseBranch":pull.base.r#ref,"state":state(pull),"isDraft":pull.draft == Some(true),
        "mergeability":"unknown","additions":pull.additions.as_ref().map(Int64::value).unwrap_or_else(|| json!(0)),
        "deletions":pull.deletions.as_ref().map(Int64::value).unwrap_or_else(|| json!(0)),"createdAt":timestamp(pull.created_at.as_ref()).unwrap_or(updated),
        "closedAt":timestamp(pull.closed_at.as_ref()),"mergedAt":timestamp(pull.merged_at.as_ref()),"updatedAt":updated,
        "reviewRequestLogins":[],"labels":labels})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actor_schemas_ignore_unknown_fields_but_validate_known_fields() {
        let actor: Actor =
            serde_json::from_value(json!({"app":{"id":"bot", "email":42,"handle":false}})).unwrap();
        assert_eq!(
            super::actor(Some(&actor)),
            json!({"login":"bot","name":"bot","avatarUrl":null,"isBot":true})
        );
        assert!(serde_json::from_value::<Actor>(json!({"user":{"email":42}})).is_err());
        assert!(serde_json::from_value::<Actor>(json!({"app":{"id":42}})).is_err());
    }
}
