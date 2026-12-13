//! Checkpoint restore with a dry-run plan, redo and the restore safety gate (part 2-02 §3.1-3.2):
//! [crate::ClientFrame::CheckpointRestore] and [crate::ClientFrame::CheckpointRedo], each answered by
//! the frame of the same name carrying a [CheckpointRestoreAnswer] (or `error` for a host failure).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ThreadId;

crate::open_enum! {
    /// Why a checkpoint file restore or redo was refused. Nothing in the workspace changed.
    pub enum CheckpointRestoreRefusalReason => CheckpointRestoreRefusalReasonKnown {
    /// The thread does not own an isolated git worktree (a local folder, a main checkout, or a
    /// worktree that is not ready).
    NotIsolatedWorktree => "notIsolatedWorktree",
    /// Another thread's folder is the thread's worktree, holds it or sits inside it.
    SharedWorkspace => "sharedWorkspace",
    /// The thread is running, waiting for an answer or still preparing its worktree.
    Busy => "busy",
    /// The working tree changed since the dry run: `actualPlanHash` is the fresh plan's hash.
    StalePlan => "stalePlan",
    /// The plan touches more files than one restore applies.
    PlanTooLarge => "planTooLarge",
    /// The redo id is not the thread's latest restore (or a run started since).
    RedoUnavailable => "redoUnavailable",
    /// Files the restore wrote were changed since: `conflictingPaths` names them.
    RedoConflict => "redoConflict",
    /// This folder cannot be restored this way (sparse checkout, unusual paths, no checkpoint).
    Unsupported => "unsupported",
    }
}

crate::open_enum! {
    /// A way forward the refusal points the person to.
    pub enum CheckpointRestoreAlternative => CheckpointRestoreAlternativeKnown {
    /// Rewind the conversation and leave the files as they are.
    TranscriptOnlyRewind => "transcriptOnlyRewind",
    /// Fork the thread into a new isolated worktree and restore there.
    IsolatedWorktreeFork => "isolatedWorktreeFork",
    }
}

/// Which side of the restore/undo toggle the thread's latest redo record holds:
/// `restored` means files currently reflect the restore (clicking Undo brings back the pre-restore
/// files); `undone` means an undo brought them back (clicking Redo re-applies the restore).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CheckpointRedoPhase {
    #[default]
    Restored,
    Undone,
}

/// A structured refusal: the reason, a sentence for the person and what to do instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRestoreRefusal {
    pub reason: CheckpointRestoreRefusalReason,
    pub message: String,
    /// Threads whose folders overlap this thread's worktree (`sharedWorkspace`), at most 20.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicting_thread_ids: Vec<ThreadId>,
    /// Repository-relative paths (`redoConflict`), at most 50.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicting_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<CheckpointRestoreAlternative>,
    /// `stalePlan`: the hash the caller sent and the fresh plan's hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expected_plan_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub actual_plan_hash: Option<String>,
}

/// One file of a restore plan, repository-relative.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRestorePlanFile {
    pub path: String,
    /// Either side holds a NUL byte in its first 8000 bytes: listed, never diffed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub is_binary: bool,
}

/// What restoring a checkpoint would do to the working tree, computed without writing anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRestorePlan {
    /// `turn:<n>` (`turn:0` is the thread start).
    pub checkpoint_id: String,
    /// The checkpoint commit the files come from.
    pub target_commit: String,
    pub created: Vec<CheckpointRestorePlanFile>,
    pub modified: Vec<CheckpointRestorePlanFile>,
    pub deleted: Vec<CheckpointRestorePlanFile>,
    /// Unified diff from the current files to the checkpoint's, text files only.
    pub unified_diff: String,
    /// `unifiedDiff` was cut (1 MiB in all, 256 KiB per file side).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub unified_diff_truncated: bool,
    /// Plan paths edited outside GOAT since the thread's latest checkpoint or restore.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirty_conflicts: Vec<String>,
    /// SHA-256 (lower hex) of the plan and the working-tree state it was computed from; send it
    /// back as `expectedPlanHash` to apply exactly this plan.
    pub plan_hash: String,
    /// The restore safety gate refuses applying this plan (shown as a warning on a dry run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub restore_blocked: Option<CheckpointRestoreRefusal>,
}

/// Answer to [crate::ClientFrame::CheckpointRestore] and [crate::ClientFrame::CheckpointRedo].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum CheckpointRestoreAnswer {
    /// `dryRun: true`: the plan; nothing was written.
    Planned { plan: CheckpointRestorePlan },
    /// The files were restored. `redoId` brings back the state from before; `planHash` is the
    /// applied plan's (absent for a redo).
    #[serde(rename_all = "camelCase")]
    Restored {
        redo_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        plan_hash: Option<String>,
        created: u32,
        modified: u32,
        deleted: u32,
    },
    /// Refused before any workspace file changed.
    Refused { refusal: CheckpointRestoreRefusal },
}

/// Most paths a restore plan carries (more refuses `planTooLarge`).
pub const CHECKPOINT_RESTORE_PLAN_MAX_FILES: usize = 10_000;

/// `turn:<n>` as its turn number.
pub fn checkpoint_restore_turn(checkpoint_id: &str) -> Option<u32> {
    let digits = checkpoint_id.strip_prefix("turn:")?;
    if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    digits.parse().ok()
}

/// A git object id as the host writes them (40 or 64 lower-case hex).
pub fn is_checkpoint_object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A plan hash (64 lower-case hex).
pub fn is_checkpoint_plan_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_round_trip_with_the_status_tag_and_omit_empty_fields() {
        let refused = CheckpointRestoreAnswer::Refused {
            refusal: CheckpointRestoreRefusal {
                reason: CheckpointRestoreRefusalReason::SharedWorkspace,
                message: "File restore needs an isolated worktree.".into(),
                conflicting_thread_ids: vec![ThreadId::from("t2")],
                conflicting_paths: Vec::new(),
                alternatives: vec![
                    CheckpointRestoreAlternative::TranscriptOnlyRewind,
                    CheckpointRestoreAlternative::IsolatedWorktreeFork,
                ],
                expected_plan_hash: None,
                actual_plan_hash: None,
            },
        };
        let json = serde_json::to_value(&refused).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "status": "refused",
                "refusal": {
                    "reason": "sharedWorkspace",
                    "message": "File restore needs an isolated worktree.",
                    "conflictingThreadIds": ["t2"],
                    "alternatives": ["transcriptOnlyRewind", "isolatedWorktreeFork"]
                }
            })
        );
        assert_eq!(
            serde_json::from_value::<CheckpointRestoreAnswer>(json).unwrap(),
            refused
        );
        let restored = serde_json::json!({
            "status": "restored", "redoId": "a".repeat(40), "planHash": "b".repeat(64),
            "created": 1, "modified": 2, "deleted": 3
        });
        let parsed: CheckpointRestoreAnswer = serde_json::from_value(restored.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), restored);
        let unknown = serde_json::json!({"reason": "newerReason", "message": "x"});
        let refusal: CheckpointRestoreRefusal = serde_json::from_value(unknown).unwrap();
        assert_eq!(
            refusal.reason.as_str(),
            "newerReason",
            "an unknown reason is kept"
        );
    }

    #[test]
    fn checkpoint_ids_and_object_ids_are_strict() {
        assert_eq!(checkpoint_restore_turn("turn:0"), Some(0));
        assert_eq!(checkpoint_restore_turn("turn:12"), Some(12));
        for bad in [
            "turn:",
            "turn:-1",
            "turn:01",
            "turn:1a",
            "3",
            "turn:1234567890",
            " turn:1",
        ] {
            assert_eq!(checkpoint_restore_turn(bad), None, "{bad}");
        }
        assert!(is_checkpoint_object_id(&"0a".repeat(20)));
        assert!(is_checkpoint_object_id(&"f".repeat(64)));
        assert!(!is_checkpoint_object_id(&"F".repeat(40)));
        assert!(!is_checkpoint_object_id("abc"));
        assert!(
            is_checkpoint_plan_hash(&"1".repeat(64)) && !is_checkpoint_plan_hash(&"1".repeat(40))
        );
    }
}
