//! Per-thread folder store for GOAT 2 (Part 1, lane A).
//!
//! `<dataDir>/threads/<threadId>/goat.jsonl` is the only source of truth: a header line
//! `{"v":1,"epoch":"<uuid>"}` followed by one [contract::LogLine] per line with a per-thread `seq`.
//! `card.json` (`{"v":1,"card","fold"}`) and `cards.sqlite` are caches that can be rebuilt from the
//! folders. There is no call that reads every thread body: startup reads the card index and only
//! opens the logs of threads whose index row is marked dirty or has an active run.
//!
//! See `DESIGN.md` in this crate for the write protocol, startup steps and the cursor contract.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod blob;
mod blocking;
pub mod contract;
mod copied_log;
mod error;
pub mod find;
pub mod fold;
mod fsutil;
mod index;
mod known;
pub mod limit_auto_resume;
mod line;
mod log;
mod purge_rules;
pub mod remote_card_cache;
pub mod rollups;
mod segment;
pub mod sqlite_open_diag;
pub mod sqlite_space;
mod store;
mod syncgroup;
mod writers;

// Unit tests that need cfg(test)-only hooks reuse tests/common, which names this crate by path.
#[cfg(test)]
extern crate self as goat2_thread_store;
#[cfg(test)]
mod crash_create_tests;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_common;

/// Tool output and file-change patches as the store keeps them, for callers that seal before their own locks.
pub use blob::{
    bound_item, scrub_unified_patch_with, seal_command_text, seal_dynamic_copy,
    seal_file_change_patch, seal_file_change_patch_text, seal_tool_output, seal_tool_outputs,
};
/// Blocking store work from async code without parking a Tokio worker.
pub use blocking::{lock_off_async_workers, off_async_workers};
pub use copied_log::read_copied_log;
pub use error::{Result, StoreError};
pub use find::{FIND_MATCHES_MAX_BYTES, ThreadFindScan};
/// The Windows device-name rule the store applies to new thread folders, for callers naming files.
pub use fsutil::is_windows_reserved_device_name;
pub use index::event_log_lineage::{
    EventLogLineage, EventLogRun, MAX_EVENT_LOG_RUNS, build_run_bounds,
};
pub use index::step_retention::{
    PrunedStep, StagedStep, StepRetentionPolicy, StepRetentionReport, ThreadProtectionState,
    prune_steps_batch,
};
pub use limit_auto_resume::{
    LIMIT_AUTO_RESUME_FILE, LimitAutoResumeError, LimitAutoResumeHold, LimitAutoResumeQueue,
    NewLimitAutoResumeHold,
};
pub use purge_rules::{Asked, ConnectorPurge};
pub use sqlite_open_diag::{
    SqliteOpenDiagnostic, SqliteOpenRemediationCode, is_open_storage_error,
    probe_sqlite_open_failure,
};
pub use store::{
    Appended, CardFilter, CardStatusCounts, CardUpdate, CardsRead, ColdPolicy, ColdReport,
    ConnectorPurgeReport, DrainReport, Faults, FirstCards, FlushWaker, GroupCards, IndexOutcome,
    LINEAGE_LRU_CAPACITY, LOCK_WAIT, Page, PassClaim, Problem, RecoveredThread, Repaired, Resolved,
    Rollups, SHUTDOWN_DRAIN_BUDGET, Settled, SizedPage, Snapshot, StartupReport, StartupTimings,
    Store, StoreOptions, ThreadLineage, ThreadRead, ThreadUpdate, VolumeProblem,
    data_dir_volume_problem,
};

#[doc(hidden)]
pub use store::testing;
