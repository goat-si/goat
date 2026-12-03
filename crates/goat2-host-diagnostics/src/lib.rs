//! GOAT 2 host: diagnostics. Structured `host.jsonl` logging, stray process cleanup and the storage
//! usage/compaction consent guard (CORE-P6-H1), moved out of goat2-host (PART_HOT Wave 1a,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports this crate as `goat2_host::diagnostics`
//! and keeps the `HostDiagnostics` service there (its snapshot stamps the facade's `server::version()`).

pub(crate) use crate as diagnostics;
pub(crate) use goat2_host_kit::{auth, util};

pub mod host_log;
pub mod storage;
pub mod strays;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
mod tests;

pub use host_log::{
    DEFAULT_RING_CAPACITY, HOST_LOG_MAX_BYTES, HOST_LOG_MAX_FILES, HostLogEntry, HostLogLayer,
    HostLogLevel, HostLogStats, HostLogWriter, rotated_log_path,
};
pub use storage::{
    CONSENT_TICKETS_FILENAME, DEFAULT_TICKET_TTL_SECS, StorageCleanItemResult,
    StorageCleanSelection, StorageCompactionOutcome, StorageConsentGuard, StorageConsentTicket,
    StorageItemKind, StorageItemState, StorageUsageItem, StorageUsageReport,
};
pub use strays::{
    ProcessInspector, ProcessRow, STRAY_TEMPORARY_HOME_MIN_AGE_MS, StrayCleanupEntry,
    StrayCleanupOutcome, StrayCleanupResult, StrayProcess, StrayProcessMonitor, StrayReason,
    StrayScanReport, SystemProcessInspector, orphaned_server, orphaned_server_in_table,
    parse_ps_rows, serve_base_dir, stray_reason,
};
