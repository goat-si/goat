//! `delete_finished_threads` (#7237): what is below a thread, what deleting it would lose, and what became of
//! each thread that was named for deletion.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::ThreadId;

/// Threads one request may delete.
pub const THREAD_CLEANUP_BATCH_MAX: usize = 50;

/// A thread to delete, as the preview showed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadCleanupTarget {
    pub thread_id: ThreadId,
    /// The preview's [ThreadCleanupItem::seq]. A thread that changed since is kept.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
}

crate::open_enum! {
    /// Where one thread stands: the first three before a delete, the others after one.
    pub enum ThreadCleanupState {
        Deletable => "deletable",
        /// Its folder holds work that exists nowhere else.
        Unsaved => "unsaved",
        Kept => "kept",
        Deleted => "deleted",
        Failed => "failed",
        /// The request's time was up before this thread. Send it again.
        NotReached => "not_reached",
    }
}

crate::open_enum! {
    /// Why a thread is kept.
    pub enum ThreadCleanupReason {
        Running => "running",
        NeedsYou => "needs_you",
        Queued => "queued",
        BackgroundWork => "background_work",
        NeverFinished => "never_finished",
        Pinned => "pinned",
        Bot => "bot",
        /// A person moved it to another place in the sidebar.
        MovedElsewhere => "moved_elsewhere",
        /// A thread below it stays.
        HasKeptChild => "has_kept_child",
        /// It changed since the preview.
        Changed => "changed",
        /// It is not below the named thread.
        NotBelow => "not_below",
        Unsaved => "unsaved",
        /// This host deletes for good, so unsaved work is never deleted with a thread.
        NotRecoverable => "not_recoverable",
    }
}

/// A thread's own worktree folder and what exists only there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCleanupFolder {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub branch: Option<String>,
    /// Changed and new files.
    pub changed_files: u32,
    /// Ignored files that are no build output, such as a local database.
    pub ignored_files: u32,
    /// Commits on no remote and no other branch.
    pub unpushed_commits: u32,
    /// The folder exists but could not be read, so it counts as unsaved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub unreadable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCleanupItem {
    pub thread_id: ThreadId,
    /// The thread it is directly below. A thread is deletable only once nothing is below it.
    pub parent_thread_id: ThreadId,
    pub title: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    pub state: ThreadCleanupState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ThreadCleanupReason")]
    pub reason: Option<ThreadCleanupReason>,
    /// The host's own words for a failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub message: Option<String>,
    /// Present when the folder holds work that exists nowhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ThreadCleanupFolder")]
    pub folder: Option<ThreadCleanupFolder>,
}

/// The answer of `delete_finished_threads`, children before their parents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCleanupResult {
    pub thread_id: ThreadId,
    pub items: Vec<ThreadCleanupItem>,
    /// More rows follow: ask again with this cursor. Previews only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ThreadId")]
    pub next_cursor: Option<ThreadId>,
    /// Deleted threads can be restored for 7 days. False: they are gone for good.
    pub recoverable: bool,
}

/// The frame's `threads`: 1 to [THREAD_CLEANUP_BATCH_MAX] different threads.
pub(crate) fn read_targets<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<ThreadCleanupTarget>>, D::Error> {
    let targets = Vec::<ThreadCleanupTarget>::deserialize(d)?;
    let ids: std::collections::HashSet<&str> =
        targets.iter().map(|t| t.thread_id.as_str()).collect();
    if targets.is_empty() || targets.len() > THREAD_CLEANUP_BATCH_MAX || ids.len() < targets.len() {
        return Err(serde::de::Error::custom("invalid threads"));
    }
    Ok(Some(targets))
}
