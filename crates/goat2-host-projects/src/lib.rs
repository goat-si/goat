//! GOAT 2 host: projects (`projects.json`, project commands and lookups, folder clones with their
//! path policy and fd-anchored cleanup, named projects), moved out of goat2-host (PART_HOT Wave 1c,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports it at `goat2_host::projects` and keeps
//! the glue that needs the thread host there (`auto_pull`, `frames`, `scripts`).
//!
//! The module keeps its folder (`src/projects/`) so every moved file is a git rename.

mod projects;

pub use projects::*;

// The old in-crate paths `crate::worktree::...` and `crate::files::...` keep resolving.
#[cfg(unix)]
pub(crate) use goat2_host_assets::files;
pub(crate) use goat2_host_worktree as worktree;

#[cfg(test)]
pub(crate) use goat2_host_testkit::test_self_exe;
