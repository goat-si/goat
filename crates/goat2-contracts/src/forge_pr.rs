//! PR read wire types, adapted from GOAT v1 `packages/contracts/src/pullRequest.ts:123-206,242-250,698-764`.
use crate::{ProjectId, PullRequestRef, ThreadId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use ts_rs::TS;

fn nonempty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s.is_empty() || s.trim() != s {
        return Err(serde::de::Error::custom("expected trimmed nonempty string"));
    }
    Ok(s)
}
fn nonempty_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    String::deserialize(d).and_then(|s| match s.is_empty() {
        true => Err(serde::de::Error::custom("expected nonempty string")),
        false => Ok(s),
    })
}
fn thread_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ThreadId, D::Error> {
    nonempty(d).map(ThreadId)
}
fn nullable_project_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ProjectId>, D::Error> {
    let value = Option::<String>::deserialize(d)?;
    match value {
        Some(s) if s.is_empty() || s.trim() != s => {
            Err(serde::de::Error::custom("invalid project id"))
        }
        value => Ok(value.map(ProjectId)),
    }
}
fn optional_nonempty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    nonempty(d).map(Some)
}
/// Maximum UTF-8 bytes of optional review hunk text on the wire.
pub const MAX_REVIEW_HUNK_BYTES: usize = 8192;
fn optional_review_hunk<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(d)?;
    if value.len() > MAX_REVIEW_HUNK_BYTES {
        return Err(serde::de::Error::custom("review hunk exceeds byte limit"));
    }
    Ok(Some(value))
}
fn nullable_nonempty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(d)?;
    match value {
        Some(s) if s.is_empty() || s.trim() != s => {
            Err(serde::de::Error::custom("expected trimmed nonempty string"))
        }
        other => Ok(other),
    }
}
fn nullable_nonempty_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": ["string", "null"], "minLength": 1})
}
fn nullable_string_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": ["string", "null"]})
}
fn nullable_project_id_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": ["string", "null"], "minLength": 1})
}
fn nonempty_strings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let values = Vec::<String>::deserialize(d)?;
    if values.iter().any(|s| s.is_empty() || s.trim() != s) {
        return Err(serde::de::Error::custom(
            "expected trimmed nonempty strings",
        ));
    }
    Ok(values)
}
fn optional_path<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s = String::deserialize(d)?;
    if s.is_empty() || s.encode_utf16().count() > 4096 {
        return Err(serde::de::Error::custom("invalid path length"));
    }
    Ok(Some(s))
}

/// Actor as required by v1 activity: both nullable fields must be present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestActivityActor {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub is_bot: Option<bool>,
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub login: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub name: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum PullRequestReactionContent {
    #[serde(rename = "thumbs-up")]
    ThumbsUp,
    #[serde(rename = "thumbs-down")]
    ThumbsDown,
    #[serde(rename = "laugh")]
    Laugh,
    #[serde(rename = "hooray")]
    Hooray,
    #[serde(rename = "confused")]
    Confused,
    #[serde(rename = "heart")]
    Heart,
    #[serde(rename = "rocket")]
    Rocket,
    #[serde(rename = "eyes")]
    Eyes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum PullRequestCommentKind {
    #[serde(rename = "issue-comment")]
    IssueComment,
    #[serde(rename = "review-comment")]
    ReviewComment,
    #[serde(rename = "review")]
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum PullRequestDiffSide {
    #[serde(rename = "left")]
    Left,
    #[serde(rename = "right")]
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum PullRequestChangeType {
    #[serde(rename = "change")]
    Change,
    #[serde(rename = "rename-pure")]
    RenamePure,
    #[serde(rename = "rename-changed")]
    RenameChanged,
    #[serde(rename = "new")]
    New,
    #[serde(rename = "deleted")]
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestReaction {
    pub content: PullRequestReactionContent,
    pub count: NonZeroU32,
    #[serde(deserialize_with = "nonempty_strings")]
    pub actors: Vec<String>,
    pub viewer_has_reacted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestComment {
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub id: String,
    pub kind: PullRequestCommentKind,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<PullRequestActivityActor>")]
    pub author: Option<PullRequestActivityActor>,
    pub body: String,
    pub created_at: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nullable"
    )]
    #[schemars(with = "Option<String>")]
    #[ts(optional)]
    pub edited_at: Option<Option<String>>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub url: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub path: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub review_state: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestReaction>")]
    #[ts(optional)]
    pub reactions: Option<Vec<PullRequestReaction>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub can_edit: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestThreadComment {
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub id: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<PullRequestActivityActor>")]
    pub author: Option<PullRequestActivityActor>,
    pub body: String,
    pub created_at: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nullable"
    )]
    #[schemars(with = "Option<String>")]
    #[ts(optional)]
    pub edited_at: Option<Option<String>>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nullable"
    )]
    #[schemars(with = "Option<String>")]
    #[ts(optional)]
    pub review_url: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestReaction>")]
    #[ts(optional)]
    pub reactions: Option<Vec<PullRequestReaction>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub can_edit: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_review_hunk"
    )]
    #[schemars(with = "String", length(max = 8192))]
    #[ts(optional)]
    pub diff_hunk: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "NonZeroU32")]
    #[ts(optional)]
    pub original_start_line: Option<NonZeroU32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "NonZeroU32")]
    #[ts(optional)]
    pub original_line: Option<NonZeroU32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestReviewThread {
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub id: String,
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub path: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<NonZeroU32>")]
    pub line: Option<NonZeroU32>,
    pub side: PullRequestDiffSide,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub comments: Vec<PullRequestThreadComment>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "u32")]
    #[ts(optional)]
    pub comment_count: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_nonempty"
    )]
    #[schemars(with = "String", length(min = 1))]
    #[ts(optional)]
    pub next_comments_cursor: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub can_resolve: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestOverviewThread {
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub id: String,
    pub path: (),
    pub line: (),
    pub side: PullRequestDiffSide,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub comments: Vec<PullRequestThreadComment>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "u32")]
    #[ts(optional)]
    pub comment_count: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_nonempty"
    )]
    #[schemars(with = "String", length(min = 1))]
    #[ts(optional)]
    pub next_comments_cursor: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub can_resolve: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestCommit {
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub oid: String,
    pub message_headline: String,
    pub committed_date: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "u32")]
    #[ts(optional)]
    pub additions: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "u32")]
    #[ts(optional)]
    pub deletions: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestActivityActor>")]
    #[ts(optional)]
    pub authors: Option<Vec<PullRequestActivityActor>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestActivity {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nullable"
    )]
    #[schemars(with = "Option<PullRequestActivityActor>")]
    #[ts(optional)]
    pub author: Option<Option<PullRequestActivityActor>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestActivityActor>")]
    #[ts(optional)]
    pub reviewers: Option<Vec<PullRequestActivityActor>>,
    pub comments: Vec<PullRequestComment>,
    pub comment_count: u32,
    pub comments_truncated: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub review_threads_truncated: Option<bool>,
    pub review_threads: Vec<PullRequestReviewThread>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestOverviewThread>")]
    #[ts(optional)]
    pub overview_threads: Option<Vec<PullRequestOverviewThread>>,
    pub commits: Vec<PullRequestCommit>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestReaction>")]
    #[ts(optional)]
    pub reactions: Option<Vec<PullRequestReaction>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDiffRevision {
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub base_sha: String,
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub head_sha: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestReadArgs {
    pub reference: PullRequestRef,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDiffArgs {
    pub reference: PullRequestRef,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_nonempty"
    )]
    #[schemars(with = "String", length(min = 1))]
    #[ts(optional)]
    pub cursor: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_nonempty"
    )]
    #[schemars(with = "String", length(min = 1))]
    #[ts(optional)]
    pub commit: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_path"
    )]
    #[schemars(with = "String", length(min = 1, max = 4096))]
    #[ts(optional)]
    pub path: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestDiffRevision")]
    #[ts(optional)]
    pub revision: Option<PullRequestDiffRevision>,
    /// Also scan this page's patch for merge hazards (conflict markers, secrets, debug
    /// artifacts, binary or generated files) and return the report as `mergeProof`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub merge_proof: Option<bool>,
    /// List this page's files with their sizes, and leave large patches out
    /// (`PullRequestDiffResult.files`). Cannot be combined with a commit, a path or `mergeProof`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub patches_deferred: Option<bool>,
    /// Read the patches of these listed files. `cursor` is the `patchesCursor` of their page.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<String>", length(min = 1, max = 20))]
    #[ts(optional)]
    pub paths: Option<Vec<String>>,
}

/// Most files one `paths` read may name.
pub const PULL_REQUEST_DIFF_PATHS_MAX: usize = 20;

impl PullRequestDiffArgs {
    /// Whether the read is for a file list or a batch of its patches.
    pub fn is_batch(&self) -> bool {
        self.patches_deferred == Some(true) || self.paths.is_some()
    }

    /// Whether the options that belong together, and only those, are given.
    pub fn options_agree(&self) -> bool {
        if !self.is_batch() {
            return true;
        }
        let alone = self.commit.is_none()
            && self.path.is_none()
            && self.revision.is_none()
            && self.merge_proof != Some(true);
        let paths = self.paths.as_ref().is_none_or(|paths| {
            self.patches_deferred != Some(true)
                && self.cursor.is_some()
                && (1..=PULL_REQUEST_DIFF_PATHS_MAX).contains(&paths.len())
                && paths.iter().enumerate().all(|(at, path)| {
                    !path.is_empty()
                        && path.encode_utf16().count() <= 4096
                        && !paths[..at].contains(path)
                })
        });
        alone && paths
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestOmittedFileStat {
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub path: String,
    pub additions: f64,
    pub deletions: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDiffResult {
    pub patch: String,
    pub truncated: bool,
    #[serde(deserialize_with = "nullable_nonempty")]
    #[schemars(schema_with = "nullable_nonempty_schema", required)]
    pub next_cursor: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestOmittedFileStat>")]
    #[ts(optional)]
    pub omitted_file_stats: Option<Vec<PullRequestOmittedFileStat>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestDiffRevision")]
    #[ts(optional)]
    pub revision: Option<PullRequestDiffRevision>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub withheld_files_readable: Option<bool>,
    /// The merge hazard report for this page, when the read asked for it (`mergeProof`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestMergeProof")]
    #[ts(optional)]
    pub merge_proof: Option<PullRequestMergeProof>,
    /// For a `patchesDeferred` read: whether `patch` leaves out any of `files`. Absent when the
    /// forge has no file list, and `patch` is then an ordinary page.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub patches_deferred: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestDiffFile>")]
    #[ts(optional)]
    pub files: Option<Vec<PullRequestDiffFile>>,
    /// Send it as `cursor` with `paths` to read the patches this page left out.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub patches_cursor: Option<String>,
}

/// One changed file of a `patchesDeferred` read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDiffFile {
    #[serde(deserialize_with = "nonempty_text")]
    #[schemars(length(min = 1))]
    pub path: String,
    /// The old path of a renamed file.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub previous_path: Option<String>,
    pub change_type: PullRequestChangeType,
    pub additions: u32,
    pub deletions: u32,
    /// `patch` does not hold this file.
    pub patch_deferred: bool,
}

/// The worst merge-proof finding: `block` (conflict markers, credentials), `warn` (debug
/// leftovers, binary or generated files) or `clean`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestMergeProofVerdict {
    Clean,
    Warn,
    Block,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestMergeProofSeverity {
    Warn,
    Block,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestMergeProofCategory {
    ConflictMarker,
    Secret,
    DebugArtifact,
    BinaryOrGenerated,
}

/// One hazard on an added line (`line` is the new-side line number) or on a whole file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestMergeProofFinding {
    /// Stable rule id, e.g. `conflict-marker`, `private-key`, `focused-test`.
    pub rule: String,
    pub category: PullRequestMergeProofCategory,
    pub severity: PullRequestMergeProofSeverity,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "u32")]
    #[ts(optional)]
    pub line: Option<u32>,
    /// A short excerpt with every credential masked; never the secret itself.
    pub excerpt: String,
}

/// A deterministic merge hazard report over one diff page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestMergeProof {
    pub verdict: PullRequestMergeProofVerdict,
    /// Sorted by path, line and rule.
    pub findings: Vec<PullRequestMergeProofFinding>,
    pub files_scanned: u32,
    pub added_lines_scanned: u32,
    /// False when the scan did not see the whole change: the diff page was truncated or has a
    /// next page, or the scanner hit its byte bound. A `clean` verdict then proves nothing.
    pub complete: bool,
    /// True when more findings existed than the report keeps.
    pub findings_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDiffFileContentsArgs {
    pub reference: PullRequestRef,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_nonempty"
    )]
    #[schemars(with = "String", length(min = 1))]
    #[ts(optional)]
    pub commit: Option<String>,
    pub change_type: PullRequestChangeType,
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub old_path: String,
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1))]
    pub new_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDiffFileContentsResult {
    pub old_contents: String,
    pub new_contents: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestLinkedThread {
    #[serde(deserialize_with = "thread_id")]
    #[schemars(with = "String", length(min = 1))]
    pub id: ThreadId,
    #[serde(deserialize_with = "nullable_project_id")]
    #[schemars(schema_with = "nullable_project_id_schema", required)]
    pub project_id: Option<ProjectId>,
    pub title: String,
    #[serde(deserialize_with = "Option::<String>::deserialize")]
    #[schemars(schema_with = "nullable_string_schema", required)]
    pub archived_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub settled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestLinkedThreads {
    pub threads: Vec<PullRequestLinkedThread>,
}
