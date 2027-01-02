//! Background host maintenance services:
//! - [`disk_gc`]: policy-driven stale worktree build-artifact and scratch/temp disk GC.
//! - [`stall_watchdog`]: zero-busy-spin Tokio event-loop wakeup lag watchdog.

pub mod disk_gc;
mod disk_gc_safety;
pub mod stall_watchdog;

pub use disk_gc::{
    DEFAULT_LOW_DISK_FREE_BYTES, DEFAULT_LOW_DISK_MIN_AGE, DEFAULT_MIN_AGE, DiskGcEntry, DiskGcEnv,
    DiskGcOutcome, DiskGcPolicy, DiskGcReport, DiskGcRoot, DiskGcRootKind, SystemDiskGcEnv,
    default_worktree_artifact_paths, run_disk_gc, run_disk_gc_with_env,
};
pub use stall_watchdog::{
    DEFAULT_RECENT_CAPACITY, DEFAULT_STALL_THRESHOLD, DEFAULT_WATCHDOG_INTERVAL,
    MAX_RECENT_CAPACITY, MIN_WATCHDOG_INTERVAL, StallSample, StallWatchdog, StallWatchdogConfig,
    StallWatchdogHandle, StallWatchdogMetrics, StallWatchdogSnapshot, SystemWatchdogClock,
    WatchdogClock,
};
