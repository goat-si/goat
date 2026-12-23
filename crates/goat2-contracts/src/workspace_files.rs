//! Folder listing, folder watching, and file reading and writing for the Files tab (lane P3-F,
//! Part 3).
//!
//! Shapes follow GOAT v1 `packages/contracts/src/project.ts` @ 916b5ccc1b2 (`ProjectEntryKind` :287,
//! `ProjectEntry` :300-305, `ProjectListEntriesInput`/`Result` :346-356): one folder level per
//! request, paths relative to the workspace root with `/` separators, `ignored` set only when git
//! ignores the entry. GOAT 2 adds a watch on exactly the folders the tree has open (PRD
//! `part3/files.md` 4: watch only open folders, zero watches at start).
//!
//! File reads and writes follow v1 `ProjectReadFileInput`/`Result`, `ProjectTextFormat` and
//! `ProjectWriteFileInput`/`Result` (project.ts:454-560). GOAT 2 adds a byte range to a read so a
//! large file shows its first page at once and the rest on scroll (v1 `LargeTextViewer.tsx`:13,
//! 158-159, which paged in the browser; here the host pages).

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

crate::open_enum! {
    /// A path's git status for the Files tree's colours (lane P3-F, PRD part3/files.md: the
    /// `@pierre/trees` `GitStatus` names GOAT 1's tree draws). `ignored` is not here: listings carry it.
    /// Open: a newer host may add a status, which an older tree leaves uncoloured.
    pub enum WorkspaceGitStatus {
        Added => "added",
        Deleted => "deleted",
        Modified => "modified",
        Renamed => "renamed",
        Untracked => "untracked",
    }
}

/// One changed path of `workspace_git_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceGitStatusEntry {
    /// Relative to the workspace root, `/`-separated; an untracked folder ends in `/` (git lists it
    /// once instead of its files). A renamed file is listed at its new path.
    pub path: String,
    pub status: WorkspaceGitStatus,
}

/// `workspace_git_status`: the workspace's changed paths, empty when it is not in a git work tree
/// (outside a repository, inside `.git`, or a bare repository).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceGitStatusList {
    pub entries: Vec<WorkspaceGitStatusEntry>,
    /// More changes than [crate::limits::WORKSPACE_GIT_STATUS_MAX_ENTRIES] (or
    /// [crate::limits::WORKSPACE_GIT_STATUS_MAX_PATH_BYTES] of paths) exist; these are the first.
    pub truncated: bool,
    /// Set when the list is incomplete for a reason that is not an error: `wsl_cross_mount_slow`
    /// means reading across the Windows and WSL bridge was too slow to look for new files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub degraded_reason: Option<String>,
}

crate::open_enum! {
    /// v1 `ProjectTextFormat.encoding` (project.ts:463-468). Open: a newer host may add encodings.
    pub enum WorkspaceTextEncoding {
        Utf8 => "utf-8",
        Unsupported => "unsupported",
    }
}

crate::open_enum! {
    /// v1 `ProjectTextFormat.lineEnding` (project.ts:463-468). Open, as [WorkspaceTextEncoding].
    pub enum WorkspaceLineEnding {
        Lf => "lf",
        Crlf => "crlf",
        Cr => "cr",
        Mixed => "mixed",
    }
}

/// v1 `ProjectTextFormat`: how a text file is stored, so a save writes it back the same way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceTextFormat {
    pub encoding: WorkspaceTextEncoding,
    /// The file starts with a UTF-8 byte order mark.
    pub bom: bool,
    pub line_ending: WorkspaceLineEnding,
}

/// A byte range of a file to read (new in GOAT 2). `offset` is a byte offset that must fall on a
/// UTF-8 character boundary (the host refuses one inside a character); `length` is the most bytes
/// to return, 1..=[crate::limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES]. The host may return fewer
/// bytes so the page ends on a character boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceFileRange {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub offset: u64,
    #[schemars(range(min = 1, max = 1048576))]
    pub length: u32,
}

/// v1 `ProjectReadFileResult`. Without a range the host reads the whole file up to
/// [crate::limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES] (`truncated` true when it stopped short); a
/// client that wants a large file's first page asks for a range (the Files tab asks for 16 KB first,
/// a host-side default of the viewer, not a wire constant).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFile {
    pub relative_path: String,
    /// UTF-8 text of the bytes read (the requested range, or the file from its start): at most
    /// [crate::limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES] bytes, so the answer fits a frame however
    /// JSON escapes it.
    pub contents: String,
    /// The whole file's size in bytes.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub byte_length: u64,
    /// True when `contents` stops before the end of the file (the range, the read cap, or the frame
    /// bound); `nextOffset` then says where the next unread byte is.
    pub truncated: bool,
    /// Opaque, at most [crate::limits::WORKSPACE_FILE_VERSION_MAX_BYTES]: send it back as
    /// `expectedVersion` to save only if the file is unchanged. Present only when the whole file was
    /// read.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub version: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "WorkspaceTextFormat")]
    pub text_format: Option<WorkspaceTextFormat>,
    /// False only for an absent file read with `allowMissing` (v1).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub exists: Option<bool>,
    /// The byte offset `contents` starts at: the request's for a ranged read, 0 for a whole read
    /// that stopped early; absent for a whole read that returned the file whole.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::safe_u64_opt::serialize",
        deserialize_with = "present_safe_u64"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub offset: Option<u64>,
    /// The next unread source byte after `contents` (a UTF-8 boundary, or just past an invalid run
    /// decoded as U+FFFD); equal to `byteLength` at the end of the file. Present with `offset`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serde_util::safe_u64_opt::serialize",
        deserialize_with = "present_safe_u64"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub next_offset: Option<u64>,
}

/// `command_result.value.workspaceDirectoryCreated`: the folder `workspace_create_directory` made,
/// relative to the workspace (`./a`, `a/` and `b/../a` all report `a`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDirectoryCreated {
    pub relative_path: String,
}

/// v1 `ProjectWriteFileResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFileWritten {
    pub relative_path: String,
    /// The saved file's new version (see [WorkspaceFile::version]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub version: Option<String>,
}

/// An absent-only optional safe integer: `null` is refused like any other non-integer.
fn present_safe_u64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    crate::serde_util::safe_u64::deserialize(d).map(Some)
}
