//! GOAT 2 host thread store seam: `ThreadStore` and `LaneAStore` over `goat2-thread-store`, moved out of
//! goat2-host (PART_HOT Wave 0b, `docs/structure/41_host_crates.md`). goat2-host re-exports it at
//! `goat2_host::store`, so `crate::store::...` and `goat2_host::store::...` keep resolving.
//!
//! [artifacts] is the private local artifact store (GOAT Artifacts P1-A,
//! `docs/design/artifacts-p1a.md`), opened by the host by default with an opt-out switch.
//!
//! Feature `test-support` exposes the test-only openers (`LaneAStore::open_with_options`,
//! `LaneAStore::open_unsynced`) to goat2-host's unit tests.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod apps;
pub mod artifacts;
pub mod goat1_import;
pub mod history_import;
pub mod project_servers;
pub mod safe_files;
mod store;
pub mod thread_groups;

pub use goat2_thread_store::{
    ThreadFindScan, bound_item, off_async_workers, scrub_unified_patch_with,
};
pub use store::*;
