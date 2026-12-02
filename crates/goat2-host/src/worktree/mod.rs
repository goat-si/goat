//! Host worktree module (Part 5, lane P5-W): GOAT-managed git worktrees for threads.
//!
//! Pure git worktree operations live in [`goat2_worktree`] and are re-exported here so all
//! existing `crate::worktree::*` callers continue to work unchanged alongside the host-coupled
//! adapters (`cleanup_run`, `inventory`, `remove_host`, `restore`, `wiring`).

pub use goat2_worktree::*;

pub mod cleanup_run;
pub mod inventory;
pub mod remove_host;
pub mod restore;
pub mod wiring;

// The tests drive real git, sh and Unix permissions.
#[cfg(all(test, unix))]
mod tests;
