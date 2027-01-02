//! Host diagnostics, re-exported as `goat2_host::diagnostics`. [HostDiagnostics] combines logs,
//! stray monitoring and storage consent (CORE-P6-H1). The crate also provides MCP telemetry
//! (PERF-P0-09) and opt-in OTLP export (P1-18). See `docs/structure/41_host_crates.md`.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub(crate) use crate as diagnostics;
pub(crate) use goat2_host_kit::{auth, stall, util};

pub mod agent_load;
pub mod content_hash;
pub mod crash_class;
pub mod device_audit;
pub mod doctor;
pub mod host_diagnostics;
pub mod host_log;
pub mod maintenance_health;
pub mod mcp_telemetry;
pub mod memtrace;
pub mod otlp;
pub mod otlp_config;
pub mod problem_report;
mod problem_report_scrub;
pub mod problem_report_zip;
pub mod reclaim;
pub mod storage;
pub mod storage_breakdown;
pub mod storage_hygiene;
pub mod storage_measure;
pub mod strays;
pub mod support_share;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
mod problem_report_tests;
#[cfg(test)]
mod tests;

pub use host_diagnostics::{
    AgentMemoryLimitReport, DataDirVolumeProblem, ForgeQuotaBucket, ForgeQuotaDiagnostics,
    ForgeQuotaPause, ForgeQuotaRefusal, ForgeSpendDiagnostics, ForgeSpendOperation,
    ForgeSpendRoute, ForgeSpendWindow, HostDiagnostics, HostDiagnosticsOptions,
    HostDiagnosticsSnapshot, MemoryWithdrawalCounts, PenProblem, SlowWorkerOpObserver,
    StallSummary,
};
pub use host_log::{
    DEFAULT_RING_CAPACITY, HOST_LOG_MAX_BYTES, HOST_LOG_MAX_FILES, HostLogEntry, HostLogLayer,
    HostLogLevel, HostLogStats, HostLogWriter, rotated_log_path,
};
pub use maintenance_health::{
    DiskGcHealth, EventLoopStallSample, EventLoopWatchdogHealth, MaintenanceHealthSnapshot,
};
pub use mcp_telemetry::{
    LiveEngine, McpLaunch, McpServerLaunch, McpSessionConfig, McpTelemetry, McpTelemetrySnapshot,
};
pub use problem_report::{
    MAX_PROBLEM_REPORT_BODY_BYTES, MAX_RAW_TRANSCRIPT_BYTES, MAX_SUMMARY_BYTES,
    MAX_THREAD_ID_BYTES, MAX_TRANSCRIPT_BYTES, MAX_TRANSCRIPT_TURN_CHARS,
    PROBLEM_REPORT_SCHEMA_VERSION, PrivateLiterals, ProblemReportBundle, ProblemReportCategory,
    ProblemReportInput, ProblemReportRequest, ProblemReportValidationError, RawTranscriptTurn,
    RedactedTranscript, RedactedTranscriptTurn, RedactionSummary, ThreadOutline,
    ToolOutcomeSummary, build_problem_report, extract_thread_report_data,
};
pub use problem_report_zip::{
    PROBLEM_REPORT_ZIP_CONTENT_TYPE, ProblemReportZipError, build_problem_report_zip,
    problem_report_zip_file_name,
};
pub use storage::{
    CONSENT_TICKETS_FILENAME, DEFAULT_TICKET_TTL_SECS, StorageCleanItemResult,
    StorageCleanSelection, StorageCompactionOutcome, StorageConsentGuard, StorageConsentTicket,
    StorageItemKind, StorageItemState, StorageUsageItem, StorageUsageReport,
};
pub use storage_breakdown::{
    BoundedCleanupReport, BreakdownStatus, CategoryDiskUsage, CleanupBounds, CleanupItemReport,
    CleanupOutcome, CleanupPolicy, CleanupScope, CleanupTarget, DiskUsageBreakdown,
    DiskUsageCategory, StorageBreakdownService, ThreadDiskUsage, TraversalLimits,
};
pub use strays::{
    ProcessInspector, ProcessRow, STRAY_TEMPORARY_HOME_MIN_AGE_MS, StrayCleanupEntry,
    StrayCleanupOutcome, StrayCleanupResult, StrayProcess, StrayProcessMonitor, StrayReason,
    StrayScanReport, SystemProcessInspector, orphaned_server, orphaned_server_in_table,
    parse_ps_rows, serve_base_dir, stray_reason,
};
pub use support_share::{
    BotAutonomyDiagnostics, MAX_SUPPORT_SHARE_ZIP_BYTES, SUPPORT_SHARE_SCHEMA_VERSION,
    SUPPORT_SHARE_ZIP_CONTENT_TYPE, SupportShareBundle, SupportShareEntryDigest, SupportShareError,
    SupportShareManifest, SupportShareRedactionProof, SupportShareRequest, build_support_share,
    support_share_zip_file_name, verify_no_residual_leaks,
};
