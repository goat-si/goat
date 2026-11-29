//! Client workspace selection, adapted from v1 orchestrationV2Launch.ts:14-30 @ 916b5ccc1b2.
use crate::{GitRefName, WorktreeSubmodulesKnown};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

/// Existing worktrees map to workspace mode worktree with managed=false; engine.cwd is
/// worktreePath ?? root. Omitted worktree defaults are selected by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceStrategy {
    Root {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "GitRefName")]
        branch: Option<GitRefName>,
    },
    Worktree {
        base_ref: GitRefName,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "GitRefName")]
        branch: Option<GitRefName>,
        /// Absent: use newWorktreesStartFromOrigin.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        start_from_origin: Option<bool>,
        /// Absent: use goat.json, then recursive.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "WorktreeSubmodulesKnown")]
        submodules: Option<WorktreeSubmodulesKnown>,
    },
    ExistingWorktree {
        #[serde(deserialize_with = "absolute_path")]
        #[schemars(regex(pattern = r"^(?:/|[A-Za-z]:[/\\]|\\\\)[^\x00]*$"))]
        worktree_path: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "GitRefName")]
        branch: Option<GitRefName>,
    },
}

fn absolute_path<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    let value = value.trim();
    let bytes = value.as_bytes();
    let absolute = value.starts_with('/')
        || value.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'));
    if !absolute || value.contains('\0') {
        return Err(serde::de::Error::custom("invalid workspace path"));
    }
    Ok(value.to_owned())
}
