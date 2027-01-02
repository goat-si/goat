//! GOAT 2 host: projects (`projects.json`, project commands and lookups, folder clones with their
//! path policy and fd-anchored cleanup, named projects), moved out of goat2-host (PART_HOT Wave 1c,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports it at `goat2_host::projects` and keeps
//! the glue that needs the thread host there (`auto_pull`, `frames`, `scripts`).
//!
//! The module keeps its folder (`src/projects/`) so every moved file is a git rename.

/// Lists and imports the conversations of the Codex apps (#7315).
pub mod codex_import;
/// Streaming UTF-16LE/BE child output decoding and baseline-relative file edit mojibake guard.
pub mod encoding_guard;
/// Local servers of projects that outlive the thread that started them.
pub mod project_servers;
mod projects;
/// Windows shell helpers: Git Bash env transport, WindowsApps skip, System32 PowerShell, EOF settle.
pub mod windows_shell;

pub use projects::task_folder::check_secrets;
pub use projects::*;

// The host-side OS sandbox hook the project scripts run under (Wave B, out of goat2-host-core,
// which re-exports it at `goat2_host_core::sandbox`).
pub mod sandbox;
mod sandbox_capture;
// Which programs and sessions run behind the Vault fence, and with which policy.
pub mod vault_fence;
// H-28: Dynamic workflow OS sandbox confinement + SHA-256 TOCTOU verification + 1 MiB cap.
pub mod workflow_access;
pub mod workflow_sandbox;

// The old in-crate paths `crate::worktree::...` and `crate::files::...` keep resolving.
#[cfg(unix)]
pub(crate) use goat2_host_assets::files;
pub(crate) use goat2_host_worktree as worktree;

#[cfg(test)]
pub(crate) use goat2_host_testkit::test_self_exe;
