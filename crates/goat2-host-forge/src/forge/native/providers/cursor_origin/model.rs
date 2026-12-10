//! Cursor Origin REST decoders and pull request mappings.
//! Models intentionally omit `Debug`: upstream strings may contain credentials or private text.

use serde::Deserialize;
use serde_json::{Value, json};

/// `originPullRequests.ts:22`: Origin int64 values may be numbers or numeric strings.
#[derive(Clone)]
pub(super) struct Int64(f64);
// `Schema.NumberFromString` uses JavaScript `Number`, which returns NaN for malformed
// strings and accepts empty strings, radix-prefixed integers, and infinities.
fn js_number(value: &str) -> f64 {
    let value = value.trim_matches(|c: char| {
        matches!(c,
        '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
        '\u{205f}' | '\u{3000}' | '\u{feff}')
    });
    if value.is_empty() {
        return 0.0;
    }
    match value {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    let radix = if value.starts_with("0x") || value.starts_with("0X") {
        Some(16)
    } else if value.starts_with("0b") || value.starts_with("0B") {
        Some(2)
    } else if value.starts_with("0o") || value.starts_with("0O") {
        Some(8)
    } else {
        None
    };
    if let Some(radix) = radix {
        let digits = &value[2..];
        if digits.is_empty() {
            return f64::NAN;
        }
        return digits
            .chars()
            .try_fold(0.0, |acc, ch| {
                ch.to_digit(radix)
                    .map(|digit| acc * f64::from(radix) + f64::from(digit))
            })
            .unwrap_or(f64::NAN);
    }
    if value
        .chars()
        .any(|c| c.is_ascii_alphabetic() && !matches!(c, 'e' | 'E'))
    {
        return f64::NAN;
    }
    value.parse::<f64>().unwrap_or(f64::NAN)
}
impl<'de> Deserialize<'de> for Int64 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(f64),
            String(String),
        }
        Ok(Self(match Raw::deserialize(deserializer)? {
            Raw::Number(value) => value,
            Raw::String(value) => js_number(&value),
        }))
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

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ActorPerson {
    #[allow(
        dead_code,
        reason = "decoded to refuse a malformed actor; the mapping names actors by handle"
    )]
    pub id: Option<String>,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub handle: Option<String>,
}
// `originPullRequests.ts:24`: app and service-account schemas ignore email and handle;
// decoding them as user fields would incorrectly reject unrelated extra properties.
#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ActorBot {
    pub id: Option<String>,
    pub display_name: Option<String>,
}
#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Actor {
    pub user: Option<ActorPerson>,
    pub app: Option<ActorBot>,
    pub service_account: Option<ActorBot>,
}
#[derive(Clone, Deserialize)]
pub(super) struct GitRef {
    pub r#ref: String,
    pub sha: Option<String>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Label {
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Parent {
    pub number: Int64,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Stack {
    pub parent_pull_request: Option<Parent>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MergeCommit {
    pub state: Option<String>,
    pub base_sha: Option<String>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Version {
    pub head_sha: Option<String>,
    pub base_sha: Option<String>,
    pub potential_merge_commit: Option<MergeCommit>,
}
/// `originPullRequests.ts:78`: pull-request response schema.
#[derive(Clone, Deserialize)]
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
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    dead_code,
    reason = "decoded to refuse a malformed repository; only the merge settings are read"
)]
pub(super) struct Repository {
    pub name: String,
    pub full_name: Option<String>,
    pub owner: Option<Owner>,
    pub default_branch: Option<String>,
    pub clone_url: Option<String>,
    pub allow_merge_commit: Option<bool>,
    pub allow_squash_merge: Option<bool>,
}
#[derive(Clone, Deserialize)]
#[allow(dead_code, reason = "decoded to refuse a malformed repository owner")]
pub(super) struct Owner {
    pub slug: String,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadVersion {
    pub head_sha: Option<String>,
}
#[derive(Clone, Deserialize)]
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
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Comment {
    pub id: String,
    pub thread: Option<Thread>,
    pub body: Option<String>,
    pub author: Option<Actor>,
    pub created_at: String,
    pub updated_at: Option<String>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Review {
    pub id: String,
    pub author: Option<Actor>,
    pub verdict: Option<String>,
    pub body: Option<String>,
    pub submitted_at: String,
    pub dismissal: Option<Dismissal>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Dismissal {
    pub dismissed_at: Option<String>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Commit {
    pub sha: String,
    pub commit: CommitData,
    pub stats: Option<Stats>,
}
#[derive(Clone, Deserialize)]
pub(super) struct CommitData {
    pub author: Option<CommitPerson>,
    pub committer: Option<CommitPerson>,
    pub message: String,
}
#[derive(Clone, Deserialize)]
pub(super) struct CommitPerson {
    pub date: Option<String>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Stats {
    pub additions: Option<Int64>,
    pub deletions: Option<Int64>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct File {
    pub filename: String,
    pub status: Option<String>,
    pub patch: Option<String>,
    pub previous_filename: Option<String>,
    pub changes: Option<Int64>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Check {
    pub name: String,
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub details_url: Option<String>,
    pub output: Option<CheckOutput>,
}
#[derive(Clone, Deserialize)]
pub(super) struct CheckOutput {
    pub title: Option<String>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Mergeability {
    pub verdict: Option<String>,
    pub head_sha: Option<String>,
    pub blockers: Option<Vec<Blocker>>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Blocker {
    pub kind: Option<String>,
}
#[derive(Clone, Deserialize)]
pub(super) struct RefObject {
    pub object: Option<RefSha>,
}
#[derive(Clone, Deserialize)]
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
    #[test]
    fn int64_uses_javascript_number_string_coercion() {
        for (input, expected) in [
            ("", 0.0),
            ("  ", 0.0),
            ("0x10", 16.0),
            ("0b11", 3.0),
            ("0o10", 8.0),
            ("1.25e2", 125.0),
        ] {
            let number: Int64 = serde_json::from_value(json!(input)).unwrap();
            assert_eq!(number.number(), expected);
        }
        for input in ["bad", "inf", "0x", "\u{0085}1"] {
            let number: Int64 = serde_json::from_value(json!(input)).unwrap();
            assert!(number.number().is_nan());
            assert_eq!(number.value(), Value::Null);
        }
        let infinite: Int64 = serde_json::from_value(json!("Infinity")).unwrap();
        assert!(infinite.number().is_infinite());
        assert_eq!(infinite.value(), Value::Null);
        assert!(serde_json::from_value::<Int64>(json!({})).is_err());
    }
}
