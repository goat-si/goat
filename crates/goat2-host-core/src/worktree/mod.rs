//! Moved to goat2-host-worktree (PART_HOT Wave 1b); `crate::worktree::...` keeps resolving.
//!
//! The glue modules below reach up into core, the thread store or the running host, so they stay
//! in the facade at their old paths (PART_HOT sections 2 and 4). Their host-free steps live in
//! goat2-host-worktree (PART_HOT_W4 Wave A: `restore_core`, `cleanup_core`, `inventory_core`,
//! `remove_core`, with `managed_record` and `handoff_receipt` moved whole); each glue module
//! re-exports its core half, so the old `crate::worktree::<glue>::...` paths keep resolving.

pub use goat2_host_worktree::*;

pub mod cleanup_run;
pub mod handoff_person;
pub mod inventory;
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
