//! GOAT 2 host: GOAT-managed git worktrees (the `worktree` module minus its five glue files) and the
//! `goat.json` reader (`projects/goat_file`), moved out of goat2-host (PART_HOT Wave 1b,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports them at `goat2_host::worktree` and
//! `goat2_host::projects::goat_file`, and keeps the glue that needs the thread host there
//! (`cleanup_run`, `handoff_person`, `inventory`, `remove_host`, `restore`, `wiring`). The
//! host-free halves of that glue moved here in PART_HOT_W4 Wave A: `restore_core`, `cleanup_core`,
//! `inventory_core` and `remove_core`, plus `managed_record` and `handoff_receipt` whole.
//!
//! The module keeps its folder (`src/worktree/`) so every moved file is a git rename.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub mod git_text_history;
pub mod text_generation_route;
mod worktree;

pub use worktree::carry::pack_handoff::rpc::handle_pack_handoff_rpc;
pub use worktree::*;

/// The two pieces of goat2-host's `projects` module that worktree reads; goat2-host re-exports both at
/// their old paths (`projects::goat_file`, `projects::service::PROJECTS_FILE_NAME`).
pub mod projects {
    pub mod goat_file;

    pub use goat_file::load_goat_project_file;

    /// `<dataDir>/projects.json`.
    pub const PROJECTS_FILE_NAME: &str = "projects.json";
}
