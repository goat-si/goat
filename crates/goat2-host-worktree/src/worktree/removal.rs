//! Removing one worktree safely: the snapshot gate, then the owner's rename-to-trash removal.
//!
//! The gate is v1 `apps/server/src/storageCleanupRemoval.ts` @ `916b5ccc1b2`
//! (`makeWorktreeRemovalGate` :22-95): find the owning repository, read whether there are changes,
//! save and verify a snapshot, refuse while a process holds the folder (or, with changes, while
//! that cannot be checked), then verify the snapshot still matches. Any doubt keeps the worktree.
//!
//! The removal itself follows the owner's decision (P5-M force-removal review, 2026-12-01) in place
//! of v1's `git worktree remove --force`:
//! 1. atomic rename of the folder to `<data dir>/trash/worktrees/<name>-<time>-<id>` (same
//!    filesystem; any rename failure keeps the worktree, nothing else has happened but the
//!    snapshot);
//! 2. `git worktree prune` in the owning repository;
//! 3. re-hash the moved folder against the snapshot tree: equal, delete it now; changed, keep it in
//!    trash and report the recoverable path.
//!
//! Failures after the rename are reported as `Unknown` with what is known (snapshot ref, trash
//! path) and are never retried here. Accepted residual risks (owner): a process with a file open
//! across the rename keeps writing into the moved folder, and a write between the re-hash and the
//! delete is lost (docs/parity, PROVENANCE).

use std::path::{Path, PathBuf};

use super::git::{Git, GitOptions, complete};
use super::handles::OpenHandles;
use super::snapshot::{CaptureInput, Captured, SnapshotStore, verify};

/// What a removal did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemovalOutcome {
    /// Nothing removed (a snapshot may have been saved; it expires on its own).
    Kept { reason: String },
    /// The folder is gone and its admin entry pruned; the snapshot can restore it.
    Removed {
        snapshot_ref: String,
        has_changes: bool,
    },
    /// Moved aside, not deleted: it changed after the final check, or could not be checked.
    Retained {
        snapshot_ref: String,
        recoverable_path: PathBuf,
        why: RetainedWhy,
        reason: String,
    },
    /// A step after the rename failed: the state is known only as far as these fields say.
    Unknown {
        snapshot_ref: String,
        recoverable_path: Option<PathBuf>,
        reason: String,
    },
}

/// Why a moved worktree was kept in trash (distinct codes for the cleanup report).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetainedWhy {
    /// The re-hash differed from the snapshot.
    Changed,
    /// The re-hash could not be computed.
    Unverifiable,
}

/// One worktree to remove.
#[derive(Debug, Clone)]
pub struct RemovalInput {
    pub thread_id: String,
    pub project_id: Option<String>,
    pub worktree_path: PathBuf,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    /// Why cleanup removes it (the report's reason; stored with the snapshot).
    pub reason: String,
    /// `<data dir>/trash/worktrees`.
    pub trash_root: PathBuf,
}

/// The gate passed: a verified snapshot exists and the folder may be moved.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub repository: PathBuf,
    pub common_dir: PathBuf,
    /// `<common>/worktrees/<id>`: this worktree's own entry in git.
    pub admin_dir: PathBuf,
    /// The folder's real path before the move.
    pub real_path: PathBuf,
    pub snapshot_ref: String,
    pub snapshot_tree: String,
    pub has_changes: bool,
}

async fn read(git: &Git, cwd: &Path, args: &[&str]) -> Option<String> {
    let out = git
        .run(
            "worktree.removal",
            cwd,
            args,
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if !out.success() {
        return None;
    }
    complete("worktree.removal", cwd, &out).ok()?;
    Some(out.stdout.trim_end_matches('\n').to_string())
}

fn keep(reason: impl Into<String>) -> Result<Prepared, RemovalOutcome> {
    Err(RemovalOutcome::Kept {
        reason: reason.into(),
    })
}

/// v1 `prepareRemoval`. The open-file listing is read here, right before the verify step, as
/// v1 did per worktree (lane E P2: a listing reused across a long sweep goes stale); tests pass
/// their own.
pub async fn prepare(
    git: &Git,
    store: &SnapshotStore,
    input: &RemovalInput,
    handles: Option<&OpenHandles>,
) -> Result<Prepared, RemovalOutcome> {
    let path = &input.worktree_path;
    // Only a linked worktree's own top folder is ever moved (review P1: v1's git worktree remove
    // refused a main working tree by itself; the rename does not). Every read fails closed.
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => return keep("its path is a symbolic link"),
        Ok(m) if m.is_dir() => {}
        _ => return keep("its folder could not be read"),
    }
    let Ok(real_path) = std::fs::canonicalize(path) else {
        return keep("its folder could not be read");
    };
    let (Some(common), Some(admin), Some(top)) = (
        read(
            git,
            path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await
        .filter(|s| !s.is_empty()),
        read(git, path, &["rev-parse", "--absolute-git-dir"])
            .await
            .filter(|s| !s.is_empty()),
        read(git, path, &["rev-parse", "--show-toplevel"])
            .await
            .filter(|s| !s.is_empty()),
    ) else {
        return keep("couldn't identify the owning repository");
    };
    let (Ok(common_dir), Ok(admin_dir), Ok(top)) = (
        std::fs::canonicalize(&common),
        std::fs::canonicalize(&admin),
        std::fs::canonicalize(&top),
    ) else {
        return keep("couldn't identify the owning repository");
    };
    if admin_dir == common_dir
        || admin_dir.parent() != Some(common_dir.join("worktrees").as_path())
        || top != real_path
    {
        return keep("it is not a linked worktree's top folder");
    }
    let repository = if common_dir.file_name().is_some_and(|n| n == ".git") {
        common_dir.parent().unwrap_or(&common_dir).to_path_buf()
    } else {
        common_dir.clone()
    };
    // A locked worktree: someone asked git to keep it.
    if admin_dir.join("locked").exists() {
        return keep("the worktree is locked");
    }
    // Snapshots and the re-hash record a submodule's commit only, so its own work would be lost;
    // worktrees with submodules wait for the cleanup run's submodule check (review P2).
    let Some(stage) = read(git, path, &["ls-files", "-s", "-z"]).await else {
        return keep("its files could not be listed");
    };
    if stage.split('\0').any(|e| e.starts_with("160000 ")) {
        return keep("it has submodules, which cleanup does not remove yet");
    }
    let Some(status) = read(
        git,
        path,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )
    .await
    else {
        return keep("its status could not be read");
    };
    let has_changes = !status.is_empty();
    let row = match store
        .capture(
            git,
            &CaptureInput {
                thread_id: input.thread_id.clone(),
                project_id: input.project_id.clone(),
                workspace_root: repository.clone(),
                worktree_path: path.clone(),
                branch: input.branch.clone(),
                base_ref: input.base_ref.clone(),
                reason: input.reason.clone(),
            },
        )
        .await
    {
        Ok(row) => row,
        Err(e) => return keep(format!("snapshot failed: {}", e.detail)),
    };
    let fresh;
    let handles = match handles {
        Some(h) => h,
        None => {
            fresh = super::handles::find_open_handles().await;
            &fresh
        }
    };
    if let Some(pid) = handles.first_under(path) {
        return keep(format!("a process is using this worktree (pid {pid})"));
    }
    if !handles.complete && has_changes {
        return keep("couldn't check which processes use this worktree");
    }
    let sha = &row.snapshot_sha;
    let (Some(tree_sha), Some(index_sha), Some(index_tree_sha)) = (
        read(
            git,
            path,
            &["rev-parse", "--verify", &format!("{sha}^{{tree}}")],
        )
        .await,
        read(git, path, &["rev-parse", "--verify", &format!("{sha}^2")]).await,
        read(
            git,
            path,
            &["rev-parse", "--verify", &format!("{sha}^2^{{tree}}")],
        )
        .await,
    ) else {
        return keep("changed while cleaning up");
    };
    let captured = Captured {
        head_sha: row.head_sha.clone(),
        index_sha,
        snapshot_sha: sha.clone(),
        tree_sha: tree_sha.clone(),
        index_tree_sha,
    };
    if let Err(e) = verify(git, path, &row.snapshot_ref, &captured).await {
        return keep(e.detail);
    }
    Ok(Prepared {
        repository,
        common_dir,
        admin_dir,
        real_path,
        snapshot_ref: row.snapshot_ref,
        snapshot_tree: tree_sha,
        has_changes,
    })
}

/// Step 1: the atomic rename into trash. `Err` keeps the worktree in place.
pub fn move_aside(input: &RemovalInput) -> Result<PathBuf, String> {
    let name = input
        .worktree_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "worktree".into());
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let id = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let target = input.trash_root.join(format!("{name}-{stamp}-{id}"));
    std::fs::create_dir_all(&input.trash_root)
        .map_err(|e| format!("could not make the trash folder: {e}"))?;
    // rename(2) never crosses filesystems (EXDEV): the worktree then stays where it is.
    std::fs::rename(&input.worktree_path, &target)
        .map_err(|e| format!("could not move the worktree aside: {e}"))?;
    Ok(target)
}

/// The working tree of `moved` hashed the way the snapshot was (`git add -A` from the snapshot
/// tree into a private index, so ignored files are left out as in the snapshot).
async fn tree_of(
    git: &Git,
    common_dir: &Path,
    moved: &Path,
    base_tree: &str,
    scratch: &Path,
) -> Option<String> {
    // A fixed folder under the data dir (AGENTS.md disk rule); the cleanup run empties it on start.
    std::fs::create_dir_all(scratch).ok()?;
    let tmp = scratch.join(uuid::Uuid::new_v4().simple().to_string());
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&tmp).ok()?;
    let index = tmp.join("index");
    let env = vec![(
        "GIT_INDEX_FILE".to_string(),
        index.to_string_lossy().into_owned(),
    )];
    let git_dir = format!("--git-dir={}", common_dir.display());
    let work_tree = format!("--work-tree={}", moved.display());
    let run = |args: Vec<String>| {
        let env = env.clone();
        async move {
            let out = git
                .run(
                    "worktree.removal",
                    moved,
                    &args,
                    GitOptions {
                        env,
                        ..Default::default()
                    },
                )
                .await
                .ok()?;
            complete("worktree.removal", moved, &out).ok()?;
            Some(out.stdout.trim().to_string())
        }
    };
    let base = |rest: &[&str]| {
        let mut v = vec![git_dir.clone(), work_tree.clone()];
        v.extend(rest.iter().map(|s| s.to_string()));
        v
    };
    let result = async {
        run(base(&["read-tree", base_tree])).await?;
        run(base(&["add", "-A", "--"])).await?;
        run(base(&["write-tree"])).await
    }
    .await;
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Removes this worktree's own entry from git (review P2: a repository-wide `git worktree prune`
/// would also drop the entry of any other worktree whose folder is missing right now, such as one
/// on an unmounted volume). Under the repository's admin lock (admin.rs), after checking that the
/// entry still names the moved folder.
async fn forget_entry(git: &Git, prepared: &Prepared) -> Result<(), String> {
    let _admin = super::admin::lock(git, &prepared.repository)
        .await
        .map_err(|e| {
            format!(
                "could not lock the repository's worktree list: {}",
                e.detail
            )
        })?;
    if prepared.real_path.exists() {
        return Err(
            "the worktree folder returned before its git entry was removed, so it was left".into(),
        );
    }
    let gitdir = std::fs::read_to_string(prepared.admin_dir.join("gitdir"))
        .map_err(|e| format!("could not read git's entry for the worktree: {e}"))?;
    let named = Path::new(gitdir.trim());
    if named
        .parent()
        .is_none_or(|p| !super::directory::same_real_path(p, &prepared.real_path))
    {
        return Err("git's entry for the worktree names another folder, so it was left".into());
    }
    std::fs::remove_dir_all(&prepared.admin_dir)
        .map_err(|e| format!("could not remove git's entry for the worktree: {e}"))
}

/// `<data dir>/trash/.scratch`: private indexes for the re-hash.
pub fn removal_scratch(trash_root: &Path) -> PathBuf {
    trash_root.parent().unwrap_or(trash_root).join(".scratch")
}

/// Snapshot and move a consent-checked worktree into a non-expiring quarantine.
///
/// Success only means that the moved tree still matched the snapshot at the check; it does
/// not authorize deletion. The caller must revalidate before any subsequent operation.
/// A retained outcome always names the quarantined folder, which this function never purges.
/// The caller must establish ownership and bind `input` to its consent record; neither the
/// quarantine location nor this function authorizes selecting an arbitrary worktree.
pub async fn quarantine_checked(
    git: &Git,
    store: &SnapshotStore,
    input: &RemovalInput,
    quarantine_root: &Path,
    handles: Option<&OpenHandles>,
    final_check: impl AsyncFnOnce(&super::lease::WorkspaceLease) -> Option<String>,
) -> Result<(Prepared, PathBuf), RemovalOutcome> {
    let fail = |reason: &str| RemovalOutcome::Kept {
        reason: reason.into(),
    };
    // The only accepted location is the dedicated sibling of <data>/trash, never the
    // expiring worktree trash or a caller-selected arbitrary folder.
    let Some(data) = input.trash_root.parent().and_then(Path::parent) else {
        return Err(fail("invalid trash root"));
    };
    if input
        .trash_root
        .file_name()
        .is_none_or(|n| n != "worktrees")
        || input
            .trash_root
            .parent()
            .and_then(Path::file_name)
            .is_none_or(|n| n != "trash")
        || quarantine_root != data.join("storage-cleanup-retained")
    {
        return Err(fail("invalid quarantine root"));
    }
    let Some(lease) = super::lease::try_lease(&input.worktree_path) else {
        return Err(fail("worktree is in use"));
    };
    let prepared = prepare(git, store, input, handles).await?;
    if std::fs::create_dir_all(quarantine_root).is_err() {
        return Err(fail("could not create quarantine"));
    }
    let (Ok(data_real), Ok(quarantine_real)) = (
        std::fs::canonicalize(data),
        std::fs::canonicalize(quarantine_root),
    ) else {
        return Err(fail("could not identify quarantine"));
    };
    if quarantine_real != data_real.join("storage-cleanup-retained")
        || quarantine_real.starts_with(&prepared.real_path)
    {
        return Err(fail("quarantine is not a protected folder"));
    }
    async fn ignored(git: &Git, path: &Path, admin: &Path) -> Option<bool> {
        let git_dir = format!("--git-dir={}", admin.display());
        let work_tree = format!("--work-tree={}", path.display());
        read(
            git,
            path,
            &[
                &git_dir,
                &work_tree,
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "-z",
            ],
        )
        .await
        .map(|s| !s.is_empty())
    }
    match ignored(git, &input.worktree_path, &prepared.admin_dir).await {
        Some(false) => {}
        Some(true) => return Err(fail("worktree has ignored files")),
        None => return Err(fail("could not check ignored files")),
    }
    if let Some(reason) = final_check(&lease).await {
        return Err(RemovalOutcome::Kept { reason });
    }
    let mut quarantined_input = input.clone();
    quarantined_input.trash_root = quarantine_real;
    let moved = match move_aside(&quarantined_input) {
        Ok(moved) => moved,
        Err(reason) => return Err(RemovalOutcome::Kept { reason }),
    };
    let retained = |why, reason: &str| RemovalOutcome::Retained {
        snapshot_ref: prepared.snapshot_ref.clone(),
        recoverable_path: moved.clone(),
        why,
        reason: reason.into(),
    };
    match ignored(git, &moved, &prepared.admin_dir).await {
        Some(false) => {}
        Some(true) => {
            return Err(retained(
                RetainedWhy::Changed,
                "ignored files appeared; quarantine retained",
            ));
        }
        None => {
            return Err(retained(
                RetainedWhy::Unverifiable,
                "ignored files could not be checked; quarantine retained",
            ));
        }
    }
    match tree_of(
        git,
        &prepared.common_dir,
        &moved,
        &prepared.snapshot_tree,
        &removal_scratch(&input.trash_root),
    )
    .await
    {
        Some(tree) if tree == prepared.snapshot_tree => {
            match ignored(git, &moved, &prepared.admin_dir).await {
                Some(false) => Ok((prepared, moved)),
                Some(true) => Err(retained(
                    RetainedWhy::Changed,
                    "ignored files appeared; quarantine retained",
                )),
                None => Err(retained(
                    RetainedWhy::Unverifiable,
                    "ignored files could not be checked; quarantine retained",
                )),
            }
        }
        Some(_) => Err(retained(
            RetainedWhy::Changed,
            "worktree changed; quarantine retained",
        )),
        None => Err(retained(
            RetainedWhy::Unverifiable,
            "worktree could not be checked; quarantine retained",
        )),
    }
}

/// Remove a caller-authorized worktree after the consent check and Part 5 snapshot gate.
/// Mismatches remain in the non-expiring quarantine. Only `Removed` reports deletion;
/// callers must account retained and unknown outcomes as zero reclaimed bytes.
pub async fn remove_checked(
    git: &Git,
    store: &SnapshotStore,
    input: &RemovalInput,
    quarantine_root: &Path,
    handles: Option<&OpenHandles>,
    final_check: impl AsyncFnOnce(&super::lease::WorkspaceLease) -> Option<String>,
) -> RemovalOutcome {
    let (prepared, moved) =
        match quarantine_checked(git, store, input, quarantine_root, handles, final_check).await {
            Ok(value) => value,
            Err(outcome) => return outcome,
        };
    finish(git, &prepared, &moved, &removal_scratch(&input.trash_root)).await
}

/// Steps 2-3 after `move_aside`: prune the admin entry, re-hash, delete or keep.
pub async fn finish(
    git: &Git,
    prepared: &Prepared,
    moved: &Path,
    scratch: &Path,
) -> RemovalOutcome {
    let unknown = |reason: String, path: Option<PathBuf>| RemovalOutcome::Unknown {
        snapshot_ref: prepared.snapshot_ref.clone(),
        recoverable_path: path,
        reason,
    };
    if let Err(reason) = forget_entry(git, prepared).await {
        return unknown(reason, Some(moved.to_path_buf()));
    }
    match tree_of(
        git,
        &prepared.common_dir,
        moved,
        &prepared.snapshot_tree,
        scratch,
    )
    .await
    {
        None => RemovalOutcome::Retained {
            snapshot_ref: prepared.snapshot_ref.clone(),
            recoverable_path: moved.to_path_buf(),
            why: RetainedWhy::Unverifiable,
            reason: "the moved worktree could not be checked, so it was kept".into(),
        },
        Some(tree) if tree != prepared.snapshot_tree => RemovalOutcome::Retained {
            snapshot_ref: prepared.snapshot_ref.clone(),
            recoverable_path: moved.to_path_buf(),
            why: RetainedWhy::Changed,
            reason: "it changed while being removed, so it was kept".into(),
        },
        Some(_) => match std::fs::remove_dir_all(moved) {
            Ok(()) => RemovalOutcome::Removed {
                snapshot_ref: prepared.snapshot_ref.clone(),
                has_changes: prepared.has_changes,
            },
            Err(e) => unknown(
                format!("could not delete the moved worktree: {e}"),
                moved.exists().then(|| moved.to_path_buf()),
            ),
        },
    }
}

/// The whole removal of one worktree.
///
/// Under the exclusive workspace lease (v1 `tryWithWorkspaceSubtree`; runs, fork captures and
/// preparations hold it shared, so none starts in this folder or inside it meanwhile): the gate
/// (snapshot, open files, verify), then `still_free` (the caller's last card check, defence in
/// depth: `Some(reason)` keeps the worktree), then the rename. The lease is let go after the
/// rename; prune and the re-hash work on the moved folder.
pub async fn remove(
    git: &Git,
    store: &SnapshotStore,
    input: &RemovalInput,
    handles: Option<&OpenHandles>,
    still_free: impl AsyncFnOnce() -> Option<String>,
) -> RemovalOutcome {
    let (prepared, moved) = {
        let Some(_lease) = super::lease::try_lease(&input.worktree_path) else {
            return RemovalOutcome::Kept {
                reason: "worktree is in use".into(),
            };
        };
        let prepared = match prepare(git, store, input, handles).await {
            Ok(p) => p,
            Err(outcome) => return outcome,
        };
        if let Some(reason) = still_free().await {
            return RemovalOutcome::Kept { reason };
        }
        match move_aside(input) {
            Ok(m) => (prepared, m),
            Err(reason) => return RemovalOutcome::Kept { reason },
        }
    };
    finish(git, &prepared, &moved, &removal_scratch(&input.trash_root)).await
}
