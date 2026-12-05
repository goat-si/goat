//! Moved to goat2-host-worktree (PART_HOT Wave 1b); `crate::worktree::...` keeps resolving.
//!
//! The five glue files below reach up into core, the thread store or the running host, so they stay
//! in the facade at their old paths (PART_HOT sections 2 and 4).

pub use goat2_host_worktree::*;

pub mod cleanup_run;
pub mod handoff_person;
pub(crate) mod handoff_receipt;
pub mod inventory;
pub mod managed_record;
pub mod remove_host;
pub mod restore;
pub mod wiring;

// Worktree tests that need the facade (a whole `Host`, core, the store, engines, projects or the glue
// files above), split out of `worktree/tests.rs` when the rest moved. They drive real git, sh and Unix
// permissions.
#[cfg(all(test, unix))]
mod host_tests;
// GOAT 1 #3703: checkpoint restores against runs in overlapping folders.
#[cfg(all(test, unix))]
mod restore_overlap_tests;
