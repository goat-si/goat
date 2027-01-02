//! GOAT 2 host: the service manager (`service`: launchd, systemd and Windows task units, the
//! updaters), `config`, `update`, `ssh` and the host-process helpers of the facade's `server.rs`
//! (`host_process`: `host.json`, stop, status, the service probes), moved out of goat2-host (PART_HOT
//! Wave 2, W2-service, `docs/lanes/PART_HOT_W2.md`). goat2-host re-exports each module at its old path
//! (`crate::service::...`, `crate::config::...`, `crate::server::service_host`, ...).
//!
//! The module layout is the old one, so the tests that re-run this test binary by name
//! (`config::tests::...`, `service::env::tests::...`, `service::systemd::tests::...`) still find
//! themselves.

pub mod app_host_lifecycle;
pub use goat2_host_kit::archive_teardown::{
    ArchiveTeardownScheduler, CancelOutcome, DEFAULT_ARCHIVE_TEARDOWN_BATCH_SIZE,
    DEFAULT_ARCHIVE_TEARDOWN_GRACE, DEFAULT_ARCHIVE_TEARDOWN_STEP_TIMEOUT, DueTeardown,
    MAX_PENDING_ARCHIVE_TEARDOWNS, ScheduleOutcome,
};
pub use goat2_host_kit::cancel::CancellationToken;
pub mod config;
pub mod decommission;
pub(crate) mod desktop_link;
pub mod group_feed;
pub mod host_process;
pub mod host_restart;
pub mod keepalive;
pub(crate) mod lock_retry;
pub mod maintenance;
pub mod offload;
pub mod offload_fleet;
mod process_identity;
pub mod service;
pub mod ssh;
pub mod uninstall;
pub mod update;
pub(crate) mod windows_system;

// Moved out of goat2-host: the old in-crate paths `crate::util::...` and `crate::http_guard::...`
// keep resolving.
pub(crate) use goat2_host_kit::{http_guard, util};

/// The running test binary (goat2-host-testkit).
#[cfg(test)]
pub(crate) use goat2_host_testkit::test_self_exe;
