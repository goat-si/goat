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
pub mod attach;
pub(crate) mod carry;
pub mod cleanup_run;
pub mod create;
pub mod directory;
pub mod git;
pub mod handles;
pub mod include;
pub mod inventory;
pub mod lease;
pub mod list;
pub mod names;
pub mod preflight;
pub mod prep_log;
pub mod prepare;
pub mod redact;
pub mod removal;
pub mod remove;
pub mod remove_host;
pub mod restore;
pub mod setup_script;
pub mod snapshot;
pub mod space;
pub mod storage;
pub mod symlinks;
pub mod wiring;

// The tests drive real git, sh and Unix permissions.
#[cfg(all(test, unix))]
mod tests;
