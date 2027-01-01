//! Host worktree module (Part 5, lane P5-W): GOAT-managed git worktrees for threads.
//!
//! Lifted from GOAT v1 at `916b5ccc1b2` (`apps/server/src/vcs/*`, `worktreesDirectory.ts`,
//! `orchestration-v2/{WorktreePreflight,preparationLog}.ts`, `project/ProjectSetupScriptRunner.ts`);
//! every lift is listed in `docs/PROVENANCE.md`. The host runs the `git` program itself, as v1
//! does, so the user's git config, hooks and credentials apply (PRD part5/worktree §3).
//!
//! - [`names`]: folder names for new worktrees and the next free path.
//! - [`directory`]: the managed folder (`worktreesDirectory` setting), its checks, and whether a
//!   path is GOAT-managed.
//! - [`git`]: running git with v1's environment, stall and total timeouts and per-line output.
//! - [`create`] / [`remove`]: `git worktree add` / `git worktree remove` with v1's rules.
//! - [`preflight`]: checks a worktree launch before it is accepted.
//! - [`prep_log`]: the bounded, redacted preparation log shown with a failure.
//! - [`setup_script`]: runs the project's `runOnWorktreeCreate` script in the new worktree.

pub mod admin;
pub(crate) mod admin_entry;
pub mod agent_rules;
pub mod attach;
pub mod blocking;
pub mod build_artifacts;
pub mod carry;
pub mod checkout_id;
pub mod cleanup_core;
pub mod cleanup_fs;
pub mod cleanup_preview;
pub mod cow_seed;
pub mod create;
pub mod default_branch;
pub mod directory;
pub mod disk_usage;
pub mod folder_access;
pub mod folder_work;
/// Bounded folder probes; the gate lives in goat2-engine-api (layer 0) so every host crate shares
/// one per-folder bound.
pub use goat2_engine_api::fs_gate;
pub mod git;
pub(crate) mod git_link_file;
pub mod handles;
pub mod handoff_receipt;
pub mod home_path;
pub mod include;
pub mod index_refresh;
pub mod inventory_core;
pub mod isolated_index;
pub mod lease;
pub mod lease_registry;
pub mod list;
pub mod managed_record;
pub mod managed_repo;
pub mod multi_repo_preflight;
pub mod names;
pub mod other_homes;
pub mod preflight;
pub mod prep_log;
pub mod prepare;
pub mod redact;
pub mod removal;
pub mod remove;
pub mod remove_core;
pub mod repack;
pub mod restore_core;
pub mod setup_script;
pub mod snapshot;
pub mod space;
pub mod storage;
pub mod stored_launch;
pub mod symlinks;
pub mod thread_cwd;
#[cfg(all(test, unix))]
mod volume_access_tests;
pub mod work_tree_check;
pub use goat2_engine_api::verbatim;

// The tests drive real git, sh and Unix permissions.
#[cfg(all(test, unix))]
mod checkout_id_tests;
#[cfg(all(test, unix))]
mod cow_seed_tests;
#[cfg(all(test, unix))]
mod folder_access_tests;
// Real git on every OS: the index refresh matters most on Windows.
#[cfg(test)]
mod index_refresh_tests;
// #5650: worktree listing with a git before 2.36 (no `worktree list -z`).
#[cfg(all(test, unix))]
mod list_legacy_tests;
#[cfg(all(test, unix))]
mod off_worker_tests;
#[cfg(all(test, unix))]
mod tests;
