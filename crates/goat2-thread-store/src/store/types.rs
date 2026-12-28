use super::*;

/// Store settings.
#[derive(Debug, Clone)]
pub struct StoreOptions {
    /// Sync files, directories and index commits at the points DESIGN.md names. Turn off only for
    /// generated fixtures.
    pub fsync: bool,
    /// Compact a thread's `goat.jsonl` once it holds more than this many bytes of lines: at the
    /// next checkpoint after `run.finished`, the lines before it move into a sealed zstd segment
    /// (see `segment.rs`). 64 MiB by default; tests lower it.
    pub compact_bytes: u64,
    /// At most this many thread logs keep an append handle open; the least recently appended is
    /// closed and reopened (and checked against what the store wrote) on its next append. 128 by
    /// default, so the store stays well under a 256 open-file limit.
    pub max_open_logs: usize,
    /// Maximum combined SQLite database + WAL size permitted before a destructive or rewrite
    /// schema migration/rebuild runs on `cards.sqlite` (`32 GiB` by default; overridable in tests).
    pub migration_preflight_max_bytes: u64,
    /// Injected failures for crash and I/O tests. Not for production use.
    #[doc(hidden)]
    pub faults: Faults,
}

impl Default for StoreOptions {
    fn default() -> Self {
        Self {
            fsync: true,
            compact_bytes: 64 * 1024 * 1024,
            max_open_logs: 128,
            migration_preflight_max_bytes:
                crate::sqlite_space::DEFAULT_MIGRATION_PREFLIGHT_MAX_BYTES,
            faults: Faults::default(),
        }
    }
}

/// Test-only fault switches (see `testing::set_faults`).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Faults {
    /// Opening or probing a thread's log or folder fails with an I/O error.
    pub fail_log_reads: bool,
    /// Checking a thread's log fails with an I/O error once its segments are in order.
    pub fail_tail_check: bool,
    /// Syncing a thread's log fails with an I/O error.
    pub fail_log_syncs: bool,
    /// An index rebuild stops (returns an error) before it writes its rows.
    pub stop_rebuild_before_rows: bool,
    /// Writing card.json fails with an I/O error.
    pub fail_cache_writes: bool,
    /// `delete_thread`: syncing the threads directory after the rename fails.
    pub fail_delete_dir_sync: bool,
    /// `delete_thread`: removing the index row after the rename fails.
    pub fail_delete_index: bool,
    /// Compaction stops after the segment is renamed into place, before `goat.jsonl` is swapped
    /// (as a crash there would).
    pub stop_compaction_before_swap: bool,
    /// Reading the identity of an open `goat.jsonl` handle fails (as on a volume without stable
    /// file ids, or a failed lookup).
    pub fail_file_id: bool,
    /// The data folder's volume is classified as unsupported ("an exFAT volume"), as on a Windows
    /// FAT/exFAT drive or network share: no identity is trusted.
    pub fake_unsupported_volume: bool,
    /// `create_thread`'s cleanup after an identity refusal cannot remove the empty log (as when
    /// another process holds it open).
    pub fail_create_cleanup: bool,
    /// `compact_cold_thread`: stop after the blob pack is written and checked, before any loose
    /// file is unlinked (as a crash there would).
    pub stop_pack_before_unlink: bool,
    /// `purge_connector_data`: stop after this many log files were replaced (as a crash there would).
    pub stop_purge_after_files: Option<u32>,
}

pub(super) fn injected(what: &str) -> std::io::Error {
    std::io::Error::other(format!("injected fault: {what}"))
}

/// What `Store::open` did.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupReport {
    pub threads: usize,
    pub index: IndexOutcome,
    /// `goat.jsonl` files opened during startup. 0 for a clean start.
    pub logs_opened: u64,
    pub refolded: Vec<String>,
    pub settled: Vec<Settled>,
    pub repaired: Vec<Repaired>,
    pub abandoned_creates: Vec<String>,
    pub removed_deleted: Vec<String>,
    pub corrupt: Vec<Problem>,
    pub unsupported: Vec<Problem>,
    /// Folders an index rebuild could not index (the index stays incomplete).
    pub unindexed: Vec<Problem>,
    /// Thread folders a loaded index had no row for and this start indexed: something other than
    /// the store put them in `threads/` (an importer, a restore from a backup) (#5518).
    pub discovered: Vec<String>,
    /// Set when the data folder is on a volume whose file ids the store cannot trust (Windows: not a
    /// local NTFS or ReFS drive): the store opened read-only, repaired and settled nothing, and
    /// refuses every thread write with this message.
    pub read_only: Option<String>,
    /// What a read-only open (or a write gate refusal at startup) left as it found it: a torn tail,
    /// an interrupted compaction, a run or start that was not settled, an unfinished create,
    /// delete or restore. The next writable open handles them; a run or start also the first use
    /// of its thread in a writable store.
    pub untouched: Vec<Problem>,
    pub timings: StartupTimings,
}

impl StartupReport {
    pub(super) fn empty() -> Self {
        StartupReport {
            threads: 0,
            index: IndexOutcome::Loaded,
            logs_opened: 0,
            refolded: Vec::new(),
            settled: Vec::new(),
            repaired: Vec::new(),
            abandoned_creates: Vec::new(),
            removed_deleted: Vec::new(),
            corrupt: Vec::new(),
            unsupported: Vec::new(),
            unindexed: Vec::new(),
            discovered: Vec::new(),
            read_only: None,
            untouched: Vec::new(),
            timings: StartupTimings::default(),
        }
    }

    pub(super) fn leave(&mut self, id: &ThreadId, detail: impl Into<String>) {
        self.untouched.push(Problem {
            thread_id: id.to_string(),
            detail: detail.into(),
        });
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum IndexOutcome {
    Loaded,
    Rebuilt { reason: String, complete: bool },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settled {
    pub thread_id: String,
    pub run_id: String,
    pub outcome: RunOutcome,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repaired {
    pub thread_id: String,
    pub repair: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub thread_id: String,
    pub detail: String,
}

/// Milliseconds per startup phase.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupTimings {
    pub lock_ms: f64,
    pub index_open_ms: f64,
    pub load_ms: f64,
    pub rebuild_ms: f64,
    /// Listing `threads/` for folders a loaded index has no row for, and indexing them.
    pub rescan_ms: f64,
    pub recover_ms: f64,
    pub settle_ms: f64,
    pub total_ms: f64,
}

/// Result of `append`.
#[derive(Debug, Clone)]
pub struct Appended {
    pub lines: Vec<LogLine>,
    pub card: ThreadCard,
    /// The fold after these lines.
    pub fold: Fold,
}

/// State a reader starts from.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The log seq this state includes.
    pub seq: u64,
    pub card: ThreadCard,
    pub fold: Fold,
    /// True when taken from a checkpoint line, false when built from the current state.
    pub from_checkpoint: bool,
}

/// Result of `read`.
#[derive(Debug, Clone)]
pub struct ThreadRead {
    pub reset: Option<ResetReason>,
    pub snapshot: Option<Snapshot>,
    /// Contiguous lines ending at the head, after the snapshot (or the cursor).
    pub lines: Vec<LogLine>,
    /// `(epoch, head)`; absent when the thread is missing.
    pub cursor: Option<ThreadCursor>,
}

/// Result of `read_page`: oldest first.
#[derive(Debug, Clone)]
pub struct Page {
    pub lines: Vec<LogLine>,
    pub has_more: bool,
    /// Seq of the oldest line this page scanned, including lines this build skips (unknown
    /// event types are not in `lines`). Page on with `before = first_seq`: a page of only skipped
    /// lines has no `lines` but still moves the cursor. `None` when nothing was scanned.
    pub first_seq: Option<u64>,
}

/// Result of `read_page_sized`: oldest first, carrying each line's raw JSONL byte size.
#[derive(Debug, Clone)]
pub struct SizedPage {
    pub lines: Vec<LogLine>,
    /// Raw JSONL byte size (including trailing newline, `raw.len() + 1`) for each line in `lines`.
    pub line_bytes: Vec<usize>,
    pub has_more: bool,
    /// Seq of the oldest line this page scanned, including lines this build skips (unknown
    /// event types are not in `lines`). Page on with `before = first_seq`: a page of only skipped
    /// lines has no `lines` but still moves the cursor. `None` when nothing was scanned.
    pub first_seq: Option<u64>,
}

/// Result of `cards_after`.
#[derive(Debug, Clone)]
pub struct CardsRead {
    pub reset: Option<ResetReason>,
    pub cards: Vec<ThreadCard>,
    pub cursor: CardCursor,
}

/// Live card subscription message.
#[derive(Debug, Clone)]
pub enum CardUpdate {
    Changed(Box<ThreadCard>),
    Removed { thread_id: ThreadId, card_seq: u64 },
}

/// Live thread subscription message: lines appended after the replay.
#[derive(Debug, Clone)]
pub struct ThreadUpdate {
    pub lines: Vec<LogLine>,
}

/// Card lookup by index fields. Unset fields match everything.
#[derive(Debug, Clone, Default)]
pub struct CardFilter {
    pub cwd: Option<String>,
    pub parent_thread_id: Option<ThreadId>,
    pub status: Option<ThreadStatus>,
    pub kind: Option<ThreadKind>,
    pub bot_id: Option<BotId>,
    pub project_id: Option<ProjectId>,
    pub archived: Option<bool>,
}

impl CardFilter {
    pub(super) fn matches(&self, card: &ThreadCard) -> bool {
        self.cwd.as_ref().is_none_or(|c| &card.engine.cwd == c)
            && self
                .parent_thread_id
                .as_ref()
                .is_none_or(|p| card.parent.as_ref().is_some_and(|x| &x.thread_id == p))
            && self.status.as_ref().is_none_or(|s| &card.status == s)
            && self.kind.as_ref().is_none_or(|k| &card.kind == k)
            && self
                .bot_id
                .as_ref()
                .is_none_or(|b| card.bot_id.as_ref() == Some(b))
            && self
                .project_id
                .as_ref()
                .is_none_or(|p| card.project_id.as_ref() == Some(p))
            && self
                .archived
                .is_none_or(|a| card.archived_at.is_some() == a)
    }
}
