//! Diff scopes and checkpoint file summaries (Part 3, lane P3-D).
//!
//! Source: GOAT v1 @ 916b5ccc1b2: `apps/web/src/diffPanelStore.ts:25-29` (selection kinds),
//! `packages/contracts/src/orchestrationV2.ts:1213-1227` (`OrchestrationV2CheckpointFileSummary`,
//! `OrchestrationV2CheckpointFileTotals`). GOAT 2 adds the `thread` and `pr` scopes (PRD
//! `part3/diff.md`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{RunId, ThreadId};

crate::open_enum! {
    /// The Changes tab scope: v1 selection kinds plus GOAT 2 `thread` (first turn to now) and `pr`.
    pub enum DiffScope => DiffScopeKnown {
    /// This turn (v1 `turn`).
    Turn => "turn",
    /// GOAT 2: from the first turn's start checkpoint to the working tree, one git diff.
    Thread => "thread",
    Uncommitted => "uncommitted",
    Staged => "staged",
    Unstaged => "unstaged",
    /// Branch vs base (v1 `branch`).
    Branch => "branch",
    /// A single issued commit against its first parent.
    Commit => "commit",
    ToolCall => "tool-call",
    /// GOAT 2: the linked pull request's diff.
    Pr => "pr",
    }
}

/// A local commit issued for a thread or turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LocalGitCommit {
    pub sha: String,
    pub subject: String,
    pub author: String,
    pub committed_at: String,
    pub parents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LocalGitCommitList {
    pub commits: Vec<LocalGitCommit>,
    pub truncated: bool,
}

/// v1 `OrchestrationV2CheckpointFileSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFileSummary {
    pub path: String,
    pub kind: String,
    pub additions: u32,
    pub deletions: u32,
}

/// v1 `OrchestrationV2CheckpointFileTotals`: sent only when `files` is a prefix of the full list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFileTotals {
    pub count: u32,
    pub additions: u32,
    pub deletions: u32,
}

/// One changed file in a Changes tab list (v1 `ReviewDiffFileStat`,
/// `packages/contracts/src/review.ts:38-44`). `changeType` is one of v1's `change`,
/// `rename-pure`, `rename-changed`, `new`, `deleted` (`reviewFileChangeType`, `:47-62`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileStat {
    pub path: String,
    pub previous_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub change_type: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    /// True when git `--numstat` reported `-` instead of line counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub binary: Option<bool>,
}

crate::open_enum! {
    /// Whether a Changes tab list could be read (GOAT 2; v1 spread these over query errors and
    /// `DiffPanelTurn` states).
    pub enum DiffListState => DiffListStateKnown {
    Ready => "ready",
    /// The thread's folder is not inside a git work tree.
    NotRepository => "not_repository",
    /// No turn has a checkpoint yet (`turn` / `thread` scopes).
    NoCheckpoint => "no_checkpoint",
    /// The latest run has not ended, so its checkpoint does not exist yet; another turn is never shown
    /// in its place (v1 `DiffPanel.logic.ts:6-34`, `resolveDiffPanelTurn`).
    WaitingForCheckpoint => "waiting_for_checkpoint",
    /// The scope is not served yet, or git failed; `message` says why.
    Unavailable => "unavailable",
    }
}

/// One turn checkpoint of a thread: turn `0` is the folder before the first run, turn `n` the folder
/// when run `n` ended (v1 `checkpoint` turn items, `OrchestrationV2Checkpoint`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnCheckpoint {
    pub turn: u32,
    pub run_id: Option<RunId>,
    /// v1 checkpoint status: `ready`, `missing` (the folder cannot be checkpointed), `error`; GOAT 2 adds `running` (reserved when the run started; read as unavailable once the run ended without a capture), `pending` (the run ended and its capture is reserved; read as unavailable once no capture runs for it) and `cancelled` (the capture was still running when the next run started).
    pub status: String,
    pub captured_at: String,
    /// The turn's files against the checkpoint before it (none for turn 0 or a failed capture).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub files: Option<CheckpointFileTotals>,
    /// The turn was undone by a checkpoint file restore ("Revert files too") to an earlier turn, and
    /// no Undo has brought it back since. The host keeps these markers (backlog P1.md:318; GOAT 2
    /// kept them only in the browser). Sent only by a host with `checkpointRevertMarkers`; omitted
    /// when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub reverted: bool,
}

/// Shared-folder external edit conflict summary for checkpoint rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRestoreSafety {
    /// Total number of files edited outside GOAT since the thread's latest checkpoint or restore
    /// that would be overwritten by restoring a checkpoint.
    pub external_edit_count: u32,
    /// Sorted relative paths of externally edited files (capped at 50 for wire safety).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_edit_paths: Vec<String>,
    /// True when `external_edit_paths` is a prefix of `external_edit_count`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// Answer to `vcs_diff`: the file list of one scope, without patches. Patches come one request per
/// opened file (`vcs_patch`) between `from` and `to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffList {
    pub scope: DiffScope,
    pub state: DiffListState,
    /// The run whose turn is shown (`turn` scope).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub turn: Option<u32>,
    /// Commit ids to pass to `vcs_patch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub to: Option<String>,
    pub files: Vec<DiffFileStat>,
    pub totals: CheckpointFileTotals,
    /// \`branch\` scope: the base the branch is compared with (v1 review source \`baseRef\`, e.g.
    /// \`origin/main\`); absent when no base was found (then the comparison is with HEAD, as v1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base_ref: Option<String>,
    /// \`branch\` scope: the folder's branch (v1 \`headRef\`); absent on a detached HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub head_ref: Option<String>,
    /// The thread's turn checkpoints, oldest first.
    pub turns: Vec<TurnCheckpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
    /// Durable indicator that an undo snapshot ref exists for this thread (survives UI reload).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub has_undo: Option<bool>,
    /// External-edit safety summary for checkpoint restore on this thread's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub restore_safety: Option<CheckpointRestoreSafety>,
    /// The thread's latest `checkpoint_restore` / `checkpoint_redo` record: send it as
    /// `checkpoint_redo`'s `redoId` to bring back the files from before (survives a reload).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub redo_id: Option<String>,
    /// Which direction the thread's `redoId` moves next (`restored`: Undo brings back pre-restore
    /// files; `undone`: Redo re-applies the restore).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub redo_phase: Option<crate::CheckpointRedoPhase>,
}

/// Answer to `vcs_patch`: the unified patch of the asked paths, cut at 10,000,000 bytes with v1's
/// `\n\n[truncated]` marker (`checkpointDiff.ts:8`, `CheckpointDiffQuery.ts:236-267`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffPatch {
    pub patch: String,
    pub truncated: bool,
}

/// Maximum size in bytes of one file side read by `vcs_diff_file_contents` (1 MiB, v1
/// `REVIEW_DIFF_FILE_MAX_OUTPUT_BYTES` in `GitVcsDriverCore.ts:3194-3198` @ 064e2b2814d).
pub const DIFF_FILE_CONTENTS_MAX_BYTES: usize = 1_048_576;

/// File change kind for `vcs_diff_file_contents` (v1 `ReviewDiffFileContentsInput["changeType"]`,
/// `packages/contracts/src/review.ts:82` @ 064e2b2814d).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum DiffFileChangeType {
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

/// Answer to `vcs_diff_file_contents`: full old and new UTF-8 file contents between two commits
/// a `vcs_diff` answer named (v1 `ReviewDiffFileContentsResult`,
/// `packages/contracts/src/review.ts:90-94` @ 064e2b2814d).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileContents {
    pub old_contents: String,
    pub new_contents: String,
}

/// Answer to `revert_checkpoint` in `CommandValue.checkpointRevert`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRevertResult {
    pub thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reverted_to_turn: Option<u32>,
    pub restored_files: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub restored_commit: Option<String>,
    pub undo_available: bool,
}
