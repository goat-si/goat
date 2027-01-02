//! Background host maintenance services:
//! - [`disk_gc`]: policy-driven stale worktree build-artifact and scratch/temp disk GC.
//! - [`stall_watchdog`]: zero-busy-spin Tokio event-loop wakeup lag watchdog.
//! - [`coordinator`]: host-level runtime wiring for both maintenance tasks.

pub mod coordinator;
pub mod disk_gc;
mod disk_gc_ops;
mod disk_gc_safety;
pub mod stall_watchdog;

pub use coordinator::{
    HostMaintenanceRuntime, LiveDiskGcEnv, WatchdogSiteRecorder, WorkspaceLeaseAcquirer,
    active_worktrees_from_cards, disk_gc_summary_json, host_gc_roots, spawn_disk_gc_loop,
    start_host,
};
pub use disk_gc::{
    DEFAULT_GC_INITIAL_DELAY, DEFAULT_GC_SCHEDULE_INTERVAL, DEFAULT_LOW_DISK_FREE_BYTES,
    DEFAULT_LOW_DISK_MIN_AGE, DEFAULT_MIN_AGE, DiskGcEntry, DiskGcEnv, DiskGcOutcome, DiskGcPolicy,
    DiskGcReport, DiskGcRoot, DiskGcRootKind, DiskGcScheduleConfig, MIN_GC_SCHEDULE_INTERVAL,
    SystemDiskGcEnv, WorkspaceLeaseGuard, default_worktree_artifact_paths, run_disk_gc,
    run_disk_gc_with_env,
};
pub use stall_watchdog::{
    AttributionProvider, DEFAULT_PROBE_NAME, DEFAULT_RECENT_CAPACITY, DEFAULT_STALL_THRESHOLD,
    DEFAULT_WATCHDOG_INTERVAL, MAX_RECENT_CAPACITY, MIN_WATCHDOG_INTERVAL, StallSample,
    StallSiteGuard, StallWatchdog, StallWatchdogConfig, StallWatchdogHandle, StallWatchdogMetrics,
    StallWatchdogSnapshot, SystemWatchdogClock, WatchdogClock,
};
