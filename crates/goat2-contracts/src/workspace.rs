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
        /// Absent: start from the repository's current `HEAD`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "GitRefName")]
        base_ref: Option<GitRefName>,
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

/// Absolute, NUL-free worktree path in a guarded client request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct AbsoluteWorktreePath(
    #[schemars(regex(pattern = r"^(?:/|[A-Za-z]:[/\\]|\\\\)[^\x00]*$"))] pub String,
);
impl<'de> Deserialize<'de> for AbsoluteWorktreePath {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        absolute_path(d).map(Self)
    }
}

/// Bounded display note; the runtime limit counts UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct WorkspaceNote(#[schemars(length(max = 2000))] pub String);
impl<'de> Deserialize<'de> for WorkspaceNote {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let text = text.trim().to_owned();
        if text.encode_utf16().count() > 2000 {
            return Err(serde::de::Error::custom("invalid workspace note"));
        }
        Ok(Self(text))
    }
}
