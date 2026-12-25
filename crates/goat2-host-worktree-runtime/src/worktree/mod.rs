//! Worktree runtime modules above `goat2-host-core`.

pub use crate::WorktreeRuntimeDispatch;
pub use goat2_host_core::worktree::{WorktreeRuntimePort, inventory, wiring};
pub use goat2_host_worktree::*;

pub mod build_reclaim;
pub mod cleanup_run;
pub mod handoff_person;
pub mod remove_host;
pub mod restore;
pub mod wiring_cleanup;

#[cfg(all(test, unix))]
mod host_tests;
#[cfg(all(test, unix))]
mod restore_overlap_tests;
#[cfg(test)]
mod wiring_cleanup_tests;
