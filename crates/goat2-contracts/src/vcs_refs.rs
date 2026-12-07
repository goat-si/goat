//! Git ref listing for the new-thread branch picker (lane R-REF, `list_refs`).
//!
//! Source: GOAT v1 @ 916b5ccc1b2 `packages/contracts/src/git.ts`: `VcsRef` (84-94),
//! `VcsListRefsInput` (146-157, sent as the fields of the `list_refs` client frame) and
//! `VcsListRefsResult` (295-303, answered as `CommandValue.listRefs`). Names and nullability are
//! v1's, so the lifted v1 picker reads the answer as is.

use crate::project::text_type;
use crate::{GitRefName, ProjectText};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::sync::LazyLock;
use ts_rs::TS;

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// v1 `GIT_LIST_BRANCHES_MAX_LIMIT` (git.ts:17): the largest `limit` a client may ask for.
pub const VCS_LIST_REFS_MAX_LIMIT: u32 = 200;
/// v1 `GIT_LIST_BRANCHES_DEFAULT_LIMIT` (gitBranchListQuery.ts:3): the page size without `limit`.
pub const VCS_LIST_REFS_DEFAULT_LIMIT: u32 = 100;

text_type! {
    /// v1 `VcsListRefsInput.query` (git.ts:148): trimmed, non-empty, at most 256.
    /// Serde is authoritative, as for the project search queries: it trims ECMAScript whitespace and
    /// then counts UTF-16 units (v1's `length`), while JSON Schema counts the untrimmed text in code
    /// points. 256 `a`s with a space around pass serde and fail the schema; 129 emoji (258 UTF-16
    /// units) pass the schema and fail serde (tests/list_refs.rs pins both).
    VcsListRefsQuery { max: Some(256), raw_max: false, pattern: None }
}

/// v1 `VcsListRefsInput.refKind` (git.ts:151). Closed: an unknown kind is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum VcsRefKind {
    All,
    Local,
    Remote,
}

/// v1 `VcsRef` (git.ts:84-94): one local branch or remote-tracking ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VcsRef {
    /// `dev` for a local branch, `origin/dev` for a remote-tracking ref.
    pub name: GitRefName,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub is_remote: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "GitRefName")]
    pub remote_name: Option<GitRefName>,
    /// Full Git ref of a local branch's upstream, for example `refs/remotes/origin/feature`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "GitRefName")]
    pub upstream_ref: Option<GitRefName>,
    pub current: bool,
    pub is_default: bool,
    /// The worktree this branch is checked out in (the asking checkout's root for the current
    /// branch), `null` when none.
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ProjectText>")]
    pub worktree_path: Option<ProjectText>,
}

/// v1 `VcsListRefsResult` (git.ts:295-303). A folder that is not in a Git repository (or does not
/// exist) answers `isRepo: false` with no refs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VcsListRefsResult {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub is_at_repository_root: Option<bool>,
    pub refs: Vec<VcsRef>,
    pub is_repo: bool,
    pub has_primary_remote: bool,
    /// Name of the remote used by the default PR base resolver, when configured.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "GitRefName")]
    pub primary_remote: Option<GitRefName>,
    /// The `cursor` of the next page, `null` on the last page.
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u32>")]
    pub next_cursor: Option<u32>,
    /// Refs matching the kind and query, across all pages.
    pub total_count: u32,
}
