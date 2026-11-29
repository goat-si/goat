//! Worktree directory status, from v1 worktreesDirectoryStatus.ts:3-27.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

crate::open_enum! {
    pub enum WorktreesDirectoryUnavailableReason => WorktreesDirectoryUnavailableReasonKnown {
        Invalid => "invalid",
        Unmounted => "unmounted",
        Missing => "missing",
        NotADirectory => "not-a-directory",
        NotWritable => "not-writable",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct WorktreesDirectoryUnavailable {
    pub reason: WorktreesDirectoryUnavailableReason,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct WorktreesDirectoryStatus {
    pub configured: String,
    pub directory: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<WorktreesDirectoryUnavailable>")]
    pub unavailable: Option<WorktreesDirectoryUnavailable>,
}
