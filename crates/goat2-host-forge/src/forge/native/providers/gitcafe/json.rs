//! GitCafe response schemas from `gitCafePullRequestJson.ts:27-285`.
//! Dates are strings in the v1 contract (`packages/v1/contracts/src/baseSchemas.ts:84`).

use serde::{Deserialize, Deserializer, de::Error as _};

// Required nullable fields use a custom deserializer so serde does not treat a missing key as null.
fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

// Unlike serde's usual Option, an optional non-null field rejects an explicit null.
fn optional<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

// Missing, null, and a value are distinct for optional nullable fields.
fn optional_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// `TrimmedNonEmptyString`, `packages/v1/contracts/src/baseSchemas.ts:7-29`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NonBlank(pub(crate) String);

impl<'de> Deserialize<'de> for NonBlank {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        // ECMAScript trim uses WhiteSpace and LineTerminator, not Rust's Unicode whitespace.
        let trimmed = value.trim_matches(|c: char| {
            matches!(c,
            '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' |
            '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
            '\u{205f}' | '\u{3000}' | '\u{feff}')
        });
        if trimmed.is_empty() {
            return Err(D::Error::custom("expected non-blank string"));
        }
        Ok(Self(trimmed.to_owned()))
    }
}

// JS numbers, including integers outside i64/u64, are IEEE-754 doubles.
macro_rules! integer {
    ($name:ident, $min:expr) => {
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub(crate) struct $name(pub(crate) f64);
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = f64::deserialize(deserializer)?;
                if value.is_finite() && value.fract() == 0.0 && value >= $min {
                    Ok(Self(value))
                } else {
                    Err(D::Error::custom("expected integer in range"))
                }
            }
        }
    };
}
integer!(Int, f64::NEG_INFINITY);
integer!(NonNegativeInt, 0.0);
integer!(PositiveInt, 1.0);

macro_rules! literals {
    ($name:ident { $($variant:ident => $value:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
        pub(crate) enum $name { $(#[serde(rename = $value)] $variant),+ }
    };
}

// `gitCafePullRequestJson.ts:27-52`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum Actor {
    #[serde(rename = "local", rename_all = "camelCase")]
    Local {
        actor_id: String,
        handle: NonBlank,
        #[serde(deserialize_with = "nullable")]
        display_name: Option<String>,
        #[serde(deserialize_with = "nullable")]
        avatar_url: Option<String>,
        #[serde(default, deserialize_with = "optional")]
        bot: Option<bool>,
    },
    #[serde(rename = "github", rename_all = "camelCase")]
    Github {
        actor_id: String,
        login: NonBlank,
        #[serde(deserialize_with = "nullable")]
        avatar_url: Option<String>,
        #[serde(default, deserialize_with = "optional_nullable")]
        account_type: Option<Option<String>>,
        #[serde(default, deserialize_with = "optional_nullable")]
        linked_profile: Option<Option<LinkedProfile>>,
    },
    #[serde(rename = "unavailable", rename_all = "camelCase")]
    Unavailable { actor_id: String },
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LinkedProfile {
    pub(crate) handle: NonBlank,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) actor_id: Option<String>,
}
literals!(PullState { Open => "open", Closed => "closed", Merged => "merged" });
literals!(MergeRoute { Native => "native", Provider => "provider", Unsupported => "unsupported" });
literals!(Side { Left => "left", Right => "right" });
literals!(Verdict { Approve => "approve", RequestChanges => "request_changes", Comment => "comment" });
literals!(SubjectKind { Issue => "issue", IssueComment => "issue_comment", PullRequest => "pull_request", PullRequestComment => "pull_request_comment" });
literals!(DiffStatus { Added => "added", Deleted => "deleted", Modified => "modified", TypeChanged => "typeChanged", Conflicted => "conflicted", Renamed => "renamed", Copied => "copied" });
literals!(CheckStatus { Queued => "queued", InProgress => "in_progress", Completed => "completed" });

// `gitCafePullRequestJson.ts:54-102`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitCafePull {
    pub(crate) id: NonBlank,
    pub(crate) number: PositiveInt,
    pub(crate) title: NonBlank,
    pub(crate) state: PullState,
    pub(crate) draft: bool,
    pub(crate) source_branch: String,
    pub(crate) target_branch: String,
    #[serde(deserialize_with = "nullable")]
    pub(crate) head_oid: Option<String>,
    pub(crate) author: Actor,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
    pub(crate) version: NonNegativeInt,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) reviewers: Option<Vec<Reviewer>>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) labels: Option<Vec<PullLabel>>,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Reviewer {
    pub(crate) actor: Actor,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct PullLabel {
    pub(crate) name: NonBlank,
    #[serde(deserialize_with = "nullable")]
    pub(crate) color: Option<String>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitCafePullDetail {
    #[serde(flatten)]
    pub(crate) pull: GitCafePull,
    #[serde(deserialize_with = "nullable")]
    pub(crate) description: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) closed_at: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) merged_at: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) source_repo: Option<SourceRepo>,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) observed_base_oid: Option<Option<String>>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) merge_route: Option<MergeRoute>,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) locked_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) viewer_actor_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) provider_merge: Option<Option<ProviderMerge>>,
    pub(crate) capabilities: PullCapabilities,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SourceRepo {
    pub(crate) owner: String,
    pub(crate) name: String,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderMerge {
    pub(crate) merged_at: String,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct PullCapabilities {
    pub(crate) comment: bool,
    pub(crate) review: bool,
    pub(crate) merge: bool,
    pub(crate) edit: bool,
    pub(crate) moderate: bool,
}

// `gitCafePullRequestJson.ts:76-79,104-174,276-285`: common paginated envelopes.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Page<T> {
    pub(crate) items: Vec<T>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) next: Option<String>,
}
pub(crate) type GitCafePulls = Page<GitCafePull>;
pub(crate) type GitCafeComments = Page<GitCafeComment>;
pub(crate) type GitCafeReviews = Page<Review>;
pub(crate) type GitCafeLabels = Page<Label>;
pub(crate) type GitCafeActorEntries = Page<ActorEntry>;
pub(crate) type GitCafeReactions = Page<Reaction>;
pub(crate) type GitCafeChecks = Page<Check>;
pub(crate) type GitCafePeople = Page<Person>;
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommentCapabilities {
    pub(crate) edit: bool,
    pub(crate) hide: bool,
    pub(crate) unhide: bool,
    pub(crate) delete: bool,
    pub(crate) resolve: bool,
    pub(crate) unresolve: bool,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitCafeComment {
    pub(crate) id: NonBlank,
    pub(crate) thread_id: NonBlank,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) version: Option<NonNegativeInt>,
    pub(crate) author: Actor,
    #[serde(deserialize_with = "nullable")]
    pub(crate) body: Option<String>,
    pub(crate) created_at: String,
    #[serde(deserialize_with = "nullable")]
    pub(crate) path: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) line: Option<Int>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) side: Option<Side>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) commit_oid: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) resolved_at: Option<String>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) capabilities: Option<CommentCapabilities>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    pub(crate) id: NonBlank,
    pub(crate) author: Actor,
    #[serde(deserialize_with = "nullable")]
    pub(crate) body: Option<String>,
    pub(crate) verdict: Verdict,
    #[serde(deserialize_with = "nullable")]
    pub(crate) dismissed_at: Option<String>,
    pub(crate) created_at: String,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitCafeCommits {
    pub(crate) items: Vec<Commit>,
    pub(crate) truncated: bool,
    #[serde(deserialize_with = "nullable")]
    pub(crate) next: Option<String>,
    pub(crate) head_oid: String,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Commit {
    pub(crate) oid: NonBlank,
    pub(crate) summary: String,
    pub(crate) time: f64,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Label {
    pub(crate) id: NonBlank,
    pub(crate) name: NonBlank,
    #[serde(deserialize_with = "nullable")]
    pub(crate) color: Option<String>,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) description: Option<Option<String>>,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ActorEntry {
    pub(crate) id: NonBlank,
    pub(crate) actor: Actor,
}

// `gitCafePullRequestJson.ts:176-214`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reaction {
    pub(crate) subject: Subject,
    pub(crate) emoji: Emoji,
    pub(crate) count: PositiveInt,
    #[serde(deserialize_with = "nullable")]
    pub(crate) viewer_reaction_id: Option<String>,
    pub(crate) reactors: Vec<Actor>,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Subject {
    pub(crate) kind: SubjectKind,
    pub(crate) id: NonBlank,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum Emoji {
    #[serde(rename = "unicode")]
    Unicode { value: NonBlank },
    #[serde(rename = "custom")]
    Custom { id: NonBlank },
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitCafeStack {
    pub(crate) id: NonBlank,
    pub(crate) number: PositiveInt,
    pub(crate) revision: PositiveInt,
    pub(crate) landing_base: String,
    pub(crate) members: Vec<StackMember>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StackMember {
    pub(crate) pull_request_number: PositiveInt,
    pub(crate) title: String,
    pub(crate) state: PullState,
    pub(crate) draft: bool,
    pub(crate) source_branch: String,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) head_oid: Option<String>,
    pub(crate) position: PositiveInt,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GitCafeStackEnvelope {
    #[serde(deserialize_with = "nullable")]
    pub(crate) stack: Option<GitCafeStack>,
}

// `gitCafePullRequestJson.ts:216-273`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitCafeDiffFile {
    pub(crate) path: NonBlank,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) old_path: Option<Option<String>>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) status: Option<DiffStatus>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) additions: Option<NonNegativeInt>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) deletions: Option<NonNegativeInt>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) binary: Option<bool>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) too_large: Option<bool>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) hunks_omitted: Option<bool>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) is_submodule: Option<bool>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) old_oid: Option<String>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) new_oid: Option<String>,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) hunks: Option<Vec<DiffHunk>>,
}
pub(crate) type GitCafeDiffFiles = Vec<GitCafeDiffFile>;
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiffHunk {
    pub(crate) old_start: NonNegativeInt,
    pub(crate) old_lines: NonNegativeInt,
    pub(crate) new_start: NonNegativeInt,
    pub(crate) new_lines: NonNegativeInt,
    pub(crate) lines: Vec<DiffLine>,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DiffLine {
    pub(crate) origin: String,
    pub(crate) content: String,
}
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GitCafeDiff {
    pub(crate) items: GitCafeDiffFiles,
    #[serde(default, deserialize_with = "optional")]
    pub(crate) truncated: Option<bool>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Check {
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) id: Option<Option<String>>,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) provider: Option<Option<String>>,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) github_app: Option<Option<String>>,
    pub(crate) name: NonBlank,
    pub(crate) status: CheckStatus,
    #[serde(deserialize_with = "nullable")]
    pub(crate) conclusion: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) summary: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) details_url: Option<String>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Person {
    pub(crate) handle: NonBlank,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) display_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "optional_nullable")]
    pub(crate) avatar_url: Option<Option<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn pull() -> Value {
        json!({"id":"  id ","number":1,"title":" title ","state":"open","draft":false,
            "sourceBranch":"", "targetBranch":"main", "headOid":null,
            "author":{"kind":"local","actorId":"a","handle":" h ","displayName":null,"avatarUrl":null},
            "createdAt":"not validated", "updatedAt":"", "version":0})
    }
    #[test]
    fn pull_requires_nullable_fields_and_trims() {
        let value = pull();
        let decoded: GitCafePull = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(decoded.id.0, "id");
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove("headOid");
        assert!(serde_json::from_value::<GitCafePull>(missing).is_err());
        let mut null_optional = value;
        null_optional["reviewers"] = Value::Null;
        assert!(serde_json::from_value::<GitCafePull>(null_optional).is_err());
    }
    #[test]
    fn detail_flatten_retains_required_and_optional_semantics() {
        let mut value = pull();
        value.as_object_mut().unwrap().extend(json!({"description":null,"closedAt":null,"mergedAt":null,
            "sourceRepo":null,"observedBaseOid":null,"capabilities":{"comment":true,"review":true,"merge":false,"edit":false,"moderate":false}}).as_object().unwrap().clone());
        let detail: GitCafePullDetail = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(detail.observed_base_oid, Some(None));
        value.as_object_mut().unwrap().remove("headOid");
        assert!(serde_json::from_value::<GitCafePullDetail>(value).is_err());
    }
    #[test]
    fn rejects_bad_numbers_literals_and_blank_values() {
        for (key, bad) in [
            ("number", json!(0)),
            ("number", json!(1.5)),
            ("version", json!(-1)),
            ("state", json!("unknown")),
            ("title", json!("\u{feff} \t")),
        ] {
            let mut value = pull();
            value[key] = bad;
            assert!(
                serde_json::from_value::<GitCafePull>(value).is_err(),
                "{key}"
            );
        }
        assert!(serde_json::from_value::<PositiveInt>(json!(1.0)).is_ok());
        assert!(serde_json::from_value::<Int>(json!(-12)).is_ok());
        assert_eq!(
            serde_json::from_value::<NonBlank>(json!("\u{feff}x\u{feff}"))
                .unwrap()
                .0,
            "x"
        );
        assert_eq!(
            serde_json::from_value::<NonBlank>(json!("\u{85}"))
                .unwrap()
                .0,
            "\u{85}"
        );
    }
    #[test]
    fn envelope_and_variant_validation() {
        assert!(
            serde_json::from_value::<GitCafePeople>(
                json!({"items":[{"handle":" h ","avatarUrl":null}],"next":null})
            )
            .is_ok()
        );
        assert!(serde_json::from_value::<GitCafePeople>(json!({"items":[]})).is_err());
        assert!(serde_json::from_value::<Actor>(json!({"kind":"github","actorId":"x","login":"h","avatarUrl":null,"linkedProfile":null})).is_ok());
        assert!(serde_json::from_value::<Actor>(json!({"kind":"local","actorId":"x","handle":"h","avatarUrl":null,"displayName":null,"bot":null})).is_err());
        assert!(
            serde_json::from_value::<GitCafeDiff>(
                json!({"items":[{"path":"f","status":"typeChanged","hunks":[]}]})
            )
            .is_ok()
        );
        assert!(
            serde_json::from_value::<GitCafeDiff>(json!({"items":[{"path":"f","status":null}]}))
                .is_err()
        );
        assert!(serde_json::from_value::<GitCafeStackEnvelope>(json!({"stack":null})).is_ok());
    }
}
