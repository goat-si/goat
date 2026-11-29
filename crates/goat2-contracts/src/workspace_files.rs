//! Folder listing and folder watching for the Files tab (lane P3-F, Part 3).
//!
//! Shapes follow GOAT v1 `packages/contracts/src/project.ts` @ 916b5ccc1b2 (`ProjectEntryKind` :287,
//! `ProjectEntry` :300-305, `ProjectListEntriesInput`/`Result` :346-356): one folder level per
//! request, paths relative to the workspace root with `/` separators, `ignored` set only when git
//! ignores the entry. GOAT 2 adds a watch on exactly the folders the tree has open (PRD
//! `part3/files.md` 4: watch only open folders, zero watches at start).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// v1 `ProjectEntryKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceEntryKind {
    File,
    Directory,
}

/// v1 `ProjectEntry`: a child of the listed folder. A symbolic link is listed with the kind of
/// its target, and only when that target is inside the workspace and outside `.git`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    /// Relative to the workspace root, `/`-separated (`src/main.rs`).
    pub path: String,
    pub kind: WorkspaceEntryKind,
    /// True when git ignores this path (tracked paths never are); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ignored: Option<bool>,
}

/// v1 `ProjectListEntriesResult` for one folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListing {
    pub entries: Vec<WorkspaceEntry>,
    /// Always false for a folder listing (v1 lists a folder whole); kept for v1's shape.
    pub truncated: bool,
}
