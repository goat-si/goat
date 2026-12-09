//! The host-free steps of a thread workspace restore (`Command::RestoreThreadWorkspace`; Part 5 S7c /
//! P5-W Slice A4), moved out of goat2-host-core's `worktree/restore` glue (PART_HOT_W4 Wave A). The glue
//! keeps what needs the running host (thread cards, sessions, terminals, the async setup task) and
//! calls these steps; GOAT 1 sources are listed in that module's header and in `docs/PROVENANCE.md`.
//!
//! - [`error`]: why a restore was refused or failed, and the path checks it runs first.
//! - [`wire`]: wire values (cleanup paths and texts, snapshots) and the thread notice.
//! - [`marker`]: the `RestorePending` marker (v1 `restorePending.ts`).
//! - [`folder`]: leftover folders set aside (v1 `setAsideFolder.ts`).
//! - [`git_ops`]: git helpers for applying a snapshot.
//! - [`apply`] / [`verify`]: applying and verifying a snapshot (v1 `restoreSnapshot.ts`).
//! - [`trash`]: interrupted rename-to-trash recovery and archiving an incomplete restore.
//! - [`setup`]: the restore's setup script.
//! - [`recreate`]: recreating a missing worktree (v1 `RecreateWorktree.ts`).

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::storage_cleanup::{
    CleanupPath, CleanupText, ThreadWorkspaceRestoreFailure, ThreadWorkspaceRestoreResult,
    WorkspaceRestoredFrom, WorkspaceSetupScript, WorktreeSnapshot,
};
use goat2_contracts::{IsoDateTime, ThreadId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::worktree::create::{
    CreateWorktreeInput, create_worktree, primary_remote, release_worktree,
};
use crate::worktree::directory::{is_managed_worktree_path, normalize, same_real_path};
use crate::worktree::git::{Git, GitOptions, QUICK_TIMEOUT, complete};
use crate::worktree::setup_script::{
    ProjectScriptSpec, SetupScriptEnvOptions, SetupScriptGuardOptions,
    run_setup_script_guarded_with_started,
};
use crate::worktree::snapshot::{SnapshotRow, sync_dir_after_rename};

mod apply;
mod error;
mod folder;
mod git_ops;
mod marker;
mod recreate;
mod setup;
mod trash;
mod verify;
mod wire;

pub use apply::*;
pub use error::*;
pub use folder::*;
pub use git_ops::*;
pub use marker::*;
pub use recreate::*;
pub use setup::*;
pub use trash::*;
pub use verify::*;
pub use wire::*;

pub const OP: &str = "worktree.restore";
pub const RESTORE_GIT_TIMEOUT: Duration = Duration::from_secs(300);
pub const MARKER_FILENAME: &str = "goat-restore-pending";
/// `git worktree remove` on Windows (and interrupted removals) can leave only these directories
/// behind without a `.git` checkout link (v1 `setAsideFolder.ts:10`).
pub const LEFTOVER_ENTRIES: [&str; 2] = ["node_modules", ".next"];
