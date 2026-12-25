//! Workspace leases over a folder and everything inside it.
//!
//! Adapted from v1 `tryWithWorkspaceLease` / `withWorkspaceLease` / `tryWithWorkspaceSubtree`
//! (`apps/server/src/workspace/workspaceLeaseRegistry.ts`, used by `GitVcsDriverCore.ts:3871-3899`,
//! `WorktreeInventoryService.ts:607-620` and storage cleanup `storageCleanup.ts:906`). GOAT 2 runs one
//! server per machine (`docs/DECISIONS.md` 2026-11-29), so the registry lives in this process. Keys
//! are real paths, so `/var/…` and `/private/var/…` name the same checkout.
//!
//! Three kinds of holder (lane E's claim-ordering review of the removal, 2026-12-01):
//! - **exclusive** ([try_lease]): worktree creation and removal. Refused while another exclusive
//!   holder has the same folder, one inside it or one around it, or while a shared holder uses the
//!   folder or one inside it.
//! - **restore** ([try_restore]): a checkpoint file restore ("Revert files too") rewriting a folder
//!   (GOAT 1 #3703; v1 `checkpointRestoreReservation.ts:8-90` @ `905c3e48af9`). It excludes like an
//!   exclusive holder, so no run starts in the folder or inside it while files are rewritten and the
//!   restore does not start while a run uses one; it only refuses with its own reasons.
//! - **shared** ([try_share]): a run (engine start to run end), a fork's capture of its source,
//!   preparation in an existing checkout. Any number at once; refused while an exclusive holder has
//!   the folder or one around it, so nothing starts in a checkout that is being removed.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use super::lease_registry::{Record, Refusal, Registry};

/// What a holder does with its folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Creation or removal of a checkout.
    Exclusive,
    /// A run, a capture, a preparation.
    Shared,
    /// A checkpoint file restore.
    Restore,
}

/// Whether a newcomer taking `key` as `kind` conflicts with a holder of `held` as `held_kind`
/// (each newcomer checks the holders already there): runs never exclude runs; a run does not start
/// in a folder that is being removed, created or restored or inside one, nor (GOAT 1 #3703, v1
/// `checkpointRestoreReservation.ts:30-32`) in a folder around one that is being restored; removals,
/// creations and restores exclude each other at any overlap and do not start while a run uses their
/// folder or one inside it. A run already going in a folder around a restore does not stop the restore
/// (as in v1, whose restore reserves turn starts only), so a thread running in the home folder never
/// makes "Revert files too" unavailable. The same rule holds within this process and across servers.
pub fn conflicts(kind: Kind, key: &Path, held_kind: Kind, held: &Path) -> bool {
    match (kind, held_kind) {
        (Kind::Shared, Kind::Shared) => false,
        (Kind::Shared, Kind::Restore) => within(key, held) || within(held, key),
        (Kind::Shared, Kind::Exclusive) => within(key, held),
        (_, Kind::Shared) => within(held, key),
        _ => within(held, key) || within(key, held),
    }
}

static LEASES: LazyLock<Mutex<Vec<(u64, PathBuf, Kind)>>> = LazyLock::new(Default::default);
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// This server's membership of the machine's registry (GOAT 1 #3703), once joined.
static REGISTRY: OnceLock<Registry> = OnceLock::new();

/// Joins the registry of every GOAT 2 server of this user on this machine, for the rest of this
/// process; from then on every lease, hold and restore is also claimed there. The host's server
/// calls it at start (v1 `holdWorkspaceLeaseRegistry`: a server must not run without it).
pub fn join_registry(dir: &Path) -> Result<(), String> {
    if let Some(joined) = REGISTRY.get() {
        return if joined.dir() == dir {
            Ok(())
        } else {
            Err(format!(
                "already joined the workspace lease registry in {}",
                joined.dir().display()
            ))
        };
    }
    let registry = Registry::join(dir).map_err(|e| {
        format!(
            "GOAT could not join the workspace lease registry in {}, which keeps other GOAT servers on this machine out of folders this one uses: {e}",
            dir.display()
        )
    })?;
    let _ = REGISTRY.set(registry);
    Ok(())
}

/// Claims `key` across servers when the registry is joined.
fn claim_across(kind: Kind, key: &Path) -> Result<Option<Record>, Refusal> {
    match REGISTRY.get() {
        None => Ok(None),
        Some(registry) => registry.claim(kind, key).map(Some).inspect_err(|refusal| {
            if let Refusal::Unavailable(detail) = refusal {
                tracing::warn!(%detail, "workspace lease registry unavailable; the claim is refused");
            }
        }),
    }
}

fn release(id: u64) {
    LEASES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(i, _, _)| *i != id);
}

/// Held while a checkout is created or removed; released on drop, once each step that took a [WorkspaceLease::hold]
/// has ended.
#[derive(Debug)]
pub struct WorkspaceLease(Arc<ExclusiveHold>);

impl WorkspaceLease {
    /// Keeps the lease for a blocking step, which can outlive its caller.
    pub fn hold(&self) -> super::blocking::Hold {
        self.0.clone()
    }
}

#[derive(Debug)]
struct ExclusiveHold {
    id: u64,
    _record: Option<Record>,
}

impl Drop for ExclusiveHold {
    fn drop(&mut self) {
        release(self.id);
    }
}

/// Held while a checkout is used (a run, a capture); released on drop.
#[derive(Debug)]
pub struct SharedHold {
    id: u64,
    _record: Option<Record>,
}

impl Drop for SharedHold {
    fn drop(&mut self) {
        release(self.id);
    }
}

/// Fixed text for a shared taker refused by a removal in progress.
pub const BEING_CLEANED_UP: &str = "this worktree is being cleaned up";

/// Fixed text for a shared taker refused by a checkpoint restore in progress.
pub const BEING_RESTORED: &str = "files in this folder are being restored from a checkpoint";

/// Fixed text for a taker refused because the machine's registry could not be read or written.
pub const REGISTRY_UNAVAILABLE: &str =
    "GOAT could not check whether another GOAT server on this machine uses this folder.";

/// Why [try_restore] refused: a run (or capture, or preparation) uses the folder or one inside it.
pub const RESTORE_IN_USE: &str =
    "Another active thread is using this workspace folder or a folder inside it.";

/// Why [try_restore] refused: a worktree is being created or removed in an overlapping folder.
pub const RESTORE_BEING_CHANGED: &str = "This worktree is being created or cleaned up.";

/// Why [try_restore] refused: another restore rewrites an overlapping folder.
pub const RESTORE_BUSY: &str = "Another checkpoint restore is rewriting this workspace folder.";

/// Held while a checkpoint restore rewrites a folder; released on drop.
#[derive(Debug)]
pub struct RestoreHold {
    id: u64,
    _record: Option<Record>,
}

impl Drop for RestoreHold {
    fn drop(&mut self) {
        release(self.id);
    }
}

fn key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| super::directory::normalize(path))
}

/// `a` is `b` or inside it, by whole components.
fn within(a: &Path, b: &Path) -> bool {
    a.starts_with(b)
}

/// The kind of the first holder in this process a taker conflicts with.
fn conflict_here(leases: &[(u64, PathBuf, Kind)], kind: Kind, key: &Path) -> Option<Kind> {
    leases
        .iter()
        .find(|(_, held, held_kind)| conflicts(kind, key, *held_kind, held))
        .map(|(_, _, held_kind)| *held_kind)
}

/// Admits a taker: free in this process, then claimed across servers. `Err` names the kind it
/// conflicts with, or `None` when the registry could not be checked.
fn admit(kind: Kind, path: &Path) -> Result<(u64, Option<Record>), Option<Kind>> {
    let key = key(path);
    let mut leases = LEASES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(held) = conflict_here(&leases, kind, &key) {
        return Err(Some(held));
    }
    let record = claim_across(kind, &key).map_err(|refusal| match refusal {
        Refusal::Busy(held) => Some(held),
        Refusal::Unavailable(_) => None,
    })?;
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    leases.push((id, key, kind));
    Ok((id, record))
}

/// The exclusive lease on `path` and everything inside it, or `None` while another holder
/// conflicts (v1 `tryWithWorkspaceSubtree`).
pub fn try_lease(path: &Path) -> Option<WorkspaceLease> {
    admit(Kind::Exclusive, path)
        .ok()
        .map(|(id, _record)| WorkspaceLease(Arc::new(ExclusiveHold { id, _record })))
}

/// The restore hold on `path` and everything inside it, or why not (a sentence for the person).
pub fn try_restore(path: &Path) -> Result<RestoreHold, &'static str> {
    match admit(Kind::Restore, path) {
        Ok((id, _record)) => Ok(RestoreHold { id, _record }),
        Err(Some(Kind::Shared)) => Err(RESTORE_IN_USE),
        Err(Some(Kind::Exclusive)) => Err(RESTORE_BEING_CHANGED),
        Err(Some(Kind::Restore)) => Err(RESTORE_BUSY),
        Err(None) => Err(REGISTRY_UNAVAILABLE),
    }
}

/// A shared hold on `path`, or `Err(BEING_CLEANED_UP)` while an exclusive holder has it or a folder
/// around it, or `Err(BEING_RESTORED)` while a restore overlaps it in either direction.
pub fn try_share(path: &Path) -> Result<SharedHold, &'static str> {
    match admit(Kind::Shared, path) {
        Ok((id, _record)) => Ok(SharedHold { id, _record }),
        Err(Some(Kind::Restore)) => Err(BEING_RESTORED),
        Err(Some(_)) => Err(BEING_CLEANED_UP),
        Err(None) => Err(REGISTRY_UNAVAILABLE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_keeps_the_lease_of_a_caller_that_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let lease = try_lease(dir.path()).unwrap();
        let step = lease.hold();
        drop(lease);
        assert!(try_lease(dir.path()).is_none());
        assert_eq!(try_share(dir.path()).unwrap_err(), BEING_CLEANED_UP);
        drop(step);
        assert!(try_lease(dir.path()).is_some());
    }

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

    // GOAT 1 #3703: a restore excludes like a removal, and says why.
    #[test]
    fn a_restore_excludes_runs_inside_and_overlapping_removals_and_restores() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        let inside = wt.join("sub");
        std::fs::create_dir_all(&inside).unwrap();

        let run = try_share(&inside).unwrap();
        assert_eq!(try_restore(&wt).unwrap_err(), RESTORE_IN_USE);
        drop(run);
        let removal = try_lease(&inside).unwrap();
        assert_eq!(try_restore(&wt).unwrap_err(), RESTORE_BEING_CHANGED);
        drop(removal);

        let restore = try_restore(&wt).unwrap();
        assert_eq!(try_share(&wt).unwrap_err(), BEING_RESTORED);
        assert_eq!(try_share(&inside).unwrap_err(), BEING_RESTORED);
        assert!(try_lease(&inside).is_none() && try_lease(dir.path()).is_none());
        assert_eq!(try_restore(&inside).unwrap_err(), RESTORE_BUSY);
        assert_eq!(try_restore(dir.path()).unwrap_err(), RESTORE_BUSY);
        // A run does not start in a folder around it either (v1), but one already going there does
        // not stop a restore.
        assert_eq!(try_share(dir.path()).unwrap_err(), BEING_RESTORED);
        drop(restore);
        let around = try_share(dir.path()).unwrap();
        let restore = try_restore(&wt).unwrap();
        drop((around, restore));
        assert!(try_share(&inside).is_ok());
    }

    // GOAT 1 #3703 across servers: another GOAT server's restore keeps this server's runs and
    // removals out of its folder, and its runs keep this server's restores out; this server's
    // restore keeps its runs out too.
    #[test]
    fn another_servers_claims_hold_this_one_out_and_back() {
        let dir: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
        let reg = dir.path().join("leases");
        join_registry(&reg).unwrap();
        let foreign = Registry::join(&reg).unwrap();
        let wt = dir.path().join("wt");
        let inside = wt.join("sub");
        std::fs::create_dir_all(&inside).unwrap();

        let restore = foreign.claim(Kind::Restore, &key(&wt)).unwrap();
        assert_eq!(try_share(&inside).unwrap_err(), BEING_RESTORED);
        assert!(try_lease(&wt).is_none());
        drop(restore);

        let run = foreign.claim(Kind::Shared, &key(&inside)).unwrap();
        assert_eq!(try_restore(&wt).unwrap_err(), RESTORE_IN_USE);
        assert!(try_lease(&wt).is_none());
        drop(run);

        let hold = try_restore(&wt).unwrap();
        assert_eq!(
            foreign.claim(Kind::Shared, &key(&inside)).unwrap_err(),
            Refusal::Busy(Kind::Restore)
        );
        drop(hold);
        assert!(foreign.claim(Kind::Shared, &key(&inside)).is_ok());
    }
}
