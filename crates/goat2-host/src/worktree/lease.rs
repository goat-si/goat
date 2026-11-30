//! Workspace leases: one holder per checkout at a time.
//!
//! Adapted from v1 `tryWithWorkspaceLease` / `withWorkspaceLease`
//! (`apps/server/src/workspace/workspaceLeaseRegistry.ts`, used by `GitVcsDriverCore.ts:3871-3899` and
//! `WorktreeInventoryService.ts:607-620`). GOAT 2 runs one server per machine
//! (`docs/DECISIONS.md` 2026-11-29), so the registry lives in this process. Keys are real paths, so
//! `/var/…` and `/private/var/…` name the same checkout.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

static LEASES: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

/// Held while a checkout is used exclusively; released on drop.
#[derive(Debug)]
pub struct WorkspaceLease(PathBuf);

impl Drop for WorkspaceLease {
    fn drop(&mut self) {
        LEASES.lock().unwrap().remove(&self.0);
    }
}

fn key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| super::directory::normalize(path))
}

/// The lease on `path`, or `None` when another holder has it (v1 `tryWithWorkspaceLease`).
pub fn try_lease(path: &Path) -> Option<WorkspaceLease> {
    let key = key(path);
    let mut leases = LEASES.lock().unwrap();
    if leases.contains(&key) {
        return None;
    }
    leases.insert(key.clone());
    Some(WorkspaceLease(key))
}
