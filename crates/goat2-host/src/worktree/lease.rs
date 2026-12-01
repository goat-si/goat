//! Workspace leases over a folder and everything inside it.
//!
//! Adapted from v1 `tryWithWorkspaceLease` / `withWorkspaceLease` / `tryWithWorkspaceSubtree`
//! (`apps/server/src/workspace/workspaceLeaseRegistry.ts`, used by `GitVcsDriverCore.ts:3871-3899`,
//! `WorktreeInventoryService.ts:607-620` and storage cleanup `storageCleanup.ts:906`). GOAT 2 runs one
//! server per machine (`docs/DECISIONS.md` 2026-11-29), so the registry lives in this process. Keys
//! are real paths, so `/var/…` and `/private/var/…` name the same checkout.
//!
//! Two kinds of holder (lane E's claim-ordering review of the removal, 2026-12-01):
//! - **exclusive** ([try_lease]): worktree creation and removal. Refused while another exclusive
//!   holder has the same folder, one inside it or one around it, or while a shared holder uses the
//!   folder or one inside it.
//! - **shared** ([try_share]): a run (engine start to run end), a fork's capture of its source,
//!   preparation in an existing checkout. Any number at once; refused while an exclusive holder has
//!   the folder or one around it, so nothing starts in a checkout that is being removed.

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Exclusive,
    Shared,
}

static LEASES: LazyLock<Mutex<Vec<(u64, PathBuf, Kind)>>> = LazyLock::new(Default::default);
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn release(id: u64) {
    LEASES.lock().unwrap().retain(|(i, _, _)| *i != id);
}

/// Held while a checkout is created or removed; released on drop.
#[derive(Debug)]
pub struct WorkspaceLease(u64);

impl Drop for WorkspaceLease {
    fn drop(&mut self) {
        release(self.0);
    }
}

/// Held while a checkout is used (a run, a capture); released on drop.
#[derive(Debug)]
pub struct SharedHold(u64);

impl Drop for SharedHold {
    fn drop(&mut self) {
        release(self.0);
    }
}

/// Fixed text for a shared taker refused by a removal in progress.
pub const BEING_CLEANED_UP: &str = "this worktree is being cleaned up";

fn key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| super::directory::normalize(path))
}

/// `a` is `b` or inside it, by whole components.
fn within(a: &Path, b: &Path) -> bool {
    a.starts_with(b)
}

/// The exclusive lease on `path` and everything inside it, or `None` while another holder
/// conflicts (v1 `tryWithWorkspaceSubtree`).
pub fn try_lease(path: &Path) -> Option<WorkspaceLease> {
    let key = key(path);
    let mut leases = LEASES.lock().unwrap();
    let conflict = leases.iter().any(|(_, held, kind)| match kind {
        Kind::Exclusive => within(held, &key) || within(&key, held),
        Kind::Shared => within(held, &key),
    });
    if conflict {
        return None;
    }
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    leases.push((id, key, Kind::Exclusive));
    Some(WorkspaceLease(id))
}

/// A shared hold on `path`, or `Err(BEING_CLEANED_UP)` while an exclusive holder has it or a
/// folder around it.
pub fn try_share(path: &Path) -> Result<SharedHold, &'static str> {
    let key = key(path);
    let mut leases = LEASES.lock().unwrap();
    if leases
        .iter()
        .any(|(_, held, kind)| *kind == Kind::Exclusive && within(&key, held))
    {
        return Err(BEING_CLEANED_UP);
    }
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    leases.push((id, key, Kind::Shared));
    Ok(SharedHold(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_and_exclusive_holders_exclude_each_other_by_subtree() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        let inside = wt.join("sub");
        std::fs::create_dir_all(&inside).unwrap();
        let other = dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();

        let run = try_share(&inside).unwrap();
        let fork = try_share(&wt).unwrap();
        assert!(try_lease(&wt).is_none(), "a run inside keeps removal out");
        drop(run);
        assert!(try_lease(&wt).is_none(), "a capture of the folder too");
        drop(fork);
        let removal = try_lease(&wt).unwrap();
        assert_eq!(try_share(&wt).unwrap_err(), BEING_CLEANED_UP);
        assert_eq!(try_share(&inside).unwrap_err(), BEING_CLEANED_UP);
        assert!(
            try_lease(&inside).is_none(),
            "exclusive over exclusive, inside"
        );
        assert!(try_lease(dir.path()).is_none(), "and around");
        assert!(try_share(&other).is_ok(), "an unrelated folder is free");
        // A run in a folder around the leased one (a project root holding an explicit worktree)
        // does not block creating or removing that worktree, and is not refused by it.
        drop(removal);
        let root_run = try_share(dir.path()).unwrap();
        let create = try_lease(&wt).unwrap();
        assert!(try_share(dir.path()).is_ok());
        drop((root_run, create));
        assert!(try_lease(&wt).is_some());
    }
}
