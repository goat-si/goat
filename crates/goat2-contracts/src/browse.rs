//! Browse the host's folders by a typed path (C5-23, P5-U's Add project; v1 `filesystem.browse`,
//! `packages/contracts/src/filesystem.ts:29-60` and `apps/server/src/workspace/WorkspaceEntries.ts`
//! `resolveBrowseTarget` / `browse` @ 916b5ccc1b2). The answer for [crate::ClientFrame::BrowseDirectory].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// `command_result.value.directoryBrowse` (v1 `FilesystemBrowseResult`): the folder that was listed
/// and its child folders that match the typed prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryBrowse {
    /// The folder listed, absolute, `~` already expanded by the host.
    pub parent_path: String,
    /// Child folders (and symlinks to folders) whose names start with the typed prefix, in natural
    /// order; at most [crate::limits::BROWSE_ENTRIES_MAX], the first in that order (a host rule).
    pub entries: Vec<DirectoryBrowseEntry>,
    /// `true` when the host left entries out to stay within
    /// [crate::limits::BROWSE_ENTRIES_MAX] (GOAT 2; v1 had no bound). Absent otherwise, never
    /// `false` or null.
    #[serde(
        default,
        skip_serializing_if = "crate::serde_util::is_false",
        deserialize_with = "crate::serde_util::true_when_present"
    )]
    #[ts(type = "true", optional)]
    #[schemars(schema_with = "crate::serde_util::true_schema")]
    pub truncated: bool,
}

/// v1 `FilesystemBrowseEntry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryBrowseEntry {
    pub name: String,
    /// Absolute path of the folder: what the client sends on (for example as
    /// `open_project_folder.workspaceRoot`).
    pub full_path: String,
}
