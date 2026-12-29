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

use super::admin_entry::{self, Removed};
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
        deleting_in_background: Option<PathBuf>,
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
    /// The caller's proof that the folder that moved is the one it meant to remove (a GOAT-made
    /// worktree's recorded identity). Runs on the moved folder after the rename and before git's
    /// entry is forgotten or anything is deleted: a folder swapped in after the ownership check
    /// stays under `trash_root`.
    pub moved_check: Option<MovedFolderCheck>,
}

/// See [RemovalInput::moved_check]: true when the folder at the given (moved) path is the expected one.
#[derive(Clone)]
pub struct MovedFolderCheck(pub std::sync::Arc<dyn Fn(&Path) -> bool + Send + Sync>);

impl std::fmt::Debug for MovedFolderCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MovedFolderCheck")
    }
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
    pub has_submodules: bool,
    pub submodule_paths: Vec<String>,
}

async fn read(git: &Git, cwd: &Path, args: &[&str]) -> Option<String> {
    read_with_env(git, cwd, args, Vec::new()).await
}

async fn read_with_env(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    env: Vec<(String, String)>,
) -> Option<String> {
    let out = git
        .run(
            "worktree.removal",
            cwd,
            args,
            GitOptions {
                env,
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

/// Inspect every initialized gitlink before removal. A submodule's own index, working tree,
/// detached commits, tags, and stash are outside the superproject snapshot and must keep the
/// worktree in place when any of them contain local work.
async fn list_submodule_paths(
    git: &Git,
    worktree: &Path,
    stage: &str,
) -> Result<Vec<String>, String> {
    let mut gitlinks = stage
        .split('\0')
        .filter_map(|entry| {
            let (mode, rest) = entry.split_once(' ')?;
            (mode == "160000").then(|| rest.split_once('\t').map(|(_, path)| path.to_owned()))
        })
        .flatten()
        .collect::<Vec<_>>();
    // Top-level submodules are already listed as `160000` gitlinks in `stage`. Only recurse with
    // `git submodule status --recursive` when nested submodules can exist (at least one gitlink
    // carries its own `.gitmodules`, or `stage` had no gitlinks yet root `.gitmodules` exists).
    let has_root_gitmodules = worktree.join(".gitmodules").exists();
    if gitlinks.is_empty() && !has_root_gitmodules {
        return Ok(gitlinks);
    }
    let has_nested_gitmodules = gitlinks
        .iter()
        .any(|relative| worktree.join(relative).join(".gitmodules").exists());
    if !gitlinks.is_empty() && !has_nested_gitmodules {
        return Ok(gitlinks);
    }
    let recursive = read(git, worktree, &["submodule", "status", "--recursive"])
        .await
        .ok_or_else(|| "submodules could not be inspected".to_owned())?;
    for relative in recursive.lines().filter_map(|line| {
        line.trim_start().split_once(' ').map(|(_, path)| {
            path.split_once(" (")
                .map_or(path, |(path, _)| path)
                .to_owned()
        })
    }) {
        if !gitlinks.contains(&relative) {
            gitlinks.push(relative);
        }
    }
    Ok(gitlinks)
}

async fn check_submodule_paths(git: &Git, worktree: &Path, paths: &[String]) -> Result<(), String> {
    for relative in paths {
        let path = worktree.join(relative);
        let top = read(git, &path, &["rev-parse", "--show-toplevel"])
            .await
            .ok_or_else(|| format!("submodule {relative} could not be inspected"))?;
        let top = std::fs::canonicalize(top.trim())
            .map_err(|_| format!("submodule {relative} could not be inspected"))?;
        let expected = std::fs::canonicalize(&path)
            .map_err(|_| format!("submodule {relative} could not be inspected"))?;
        if top != expected {
            return Err(format!(
                "submodule {relative} is not an initialized repository"
            ));
        }
        let status = read(
            git,
            &path,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        )
        .await
        .ok_or_else(|| format!("submodule {relative} could not be inspected"))?;
        if !status.trim().is_empty() {
            return Err(format!("submodule {relative} has uncommitted changes"));
        }
        let local_commits = read(
            git,
            &path,
            &["rev-list", "--count", "HEAD", "--all", "--not", "--remotes"],
        )
        .await
        .ok_or_else(|| format!("submodule {relative} commits could not be inspected"))?;
        if local_commits
            .trim()
            .parse::<u64>()
            .ok()
            .is_none_or(|count| count > 0)
        {
            return Err(format!("submodule {relative} has unpushed commits"));
        }
        let stash = read(
            git,
            &path,
            &["rev-parse", "--verify", "--quiet", "refs/stash"],
        )
        .await;
        if stash.is_some() {
            return Err(format!("submodule {relative} has a stash"));
        }
    }
    Ok(())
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
    // One git call answers all three (lane WC: it prints one line per option, in order); a
    // missing or empty line fails closed as the three separate calls did.
    let identity = read(
        git,
        path,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--absolute-git-dir",
            "--show-toplevel",
        ],
    )
    .await
    .unwrap_or_default();
    let mut lines = identity.lines().map(|l| l.trim_end_matches('\r'));
    let mut next = || lines.next().filter(|s| !s.is_empty()).map(str::to_string);
    let (Some(common), Some(admin), Some(top)) = (next(), next(), next()) else {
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
    // Isolate read-only git index probes on a private copy so removal preparation never contends
    // on `.git/index.lock` or mutates the live worktree index.
    let Ok(isolated) =
        crate::worktree::isolated_index::IsolatedGitIndex::for_repo_async(path.to_path_buf()).await
    else {
        return keep("its index could not be isolated");
    };
    let index_env = vec![isolated.env_pair()];
    // Snapshots and the re-hash record a submodule's commit only, so its own work would be lost;
    // worktrees with submodules wait for the cleanup run's submodule check (review P2).
    let Some(stage) = read_with_env(git, path, &["ls-files", "-s", "-z"], index_env.clone()).await
    else {
        return keep("its files could not be listed");
    };
    let has_submodules = stage.split('\0').any(|e| e.starts_with("160000 "));
    let submodule_paths = if has_submodules {
        match list_submodule_paths(git, path, &stage).await {
            Ok(paths) => paths,
            Err(reason) => {
                return keep(
                    if reason.contains("submodule") && reason.contains("inspected") {
                        "it has submodules, which cleanup does not remove yet".to_owned()
                    } else {
                        reason
                    },
                );
            }
        }
    } else {
        Vec::new()
    };
    if has_submodules && let Err(reason) = check_submodule_paths(git, path, &submodule_paths).await
    {
        return keep(
            if reason.contains("submodule") && reason.contains("inspected") {
                "it has submodules, which cleanup does not remove yet".to_owned()
            } else {
                reason
            },
        );
    }
    let Some(status) = read_with_env(
        git,
        path,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
        index_env,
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
        has_submodules,
        submodule_paths,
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

/// A moved folder that is not the one GOAT meant to remove: renamed to a name without the move
/// stamp (`kept-not-goat-<id>`), which the cleanup run's trash expiry never removes. If the
/// rename fails it stays where it is (and the warning says so).
fn keep_out_of_expiry(moved: &Path) -> PathBuf {
    let id = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let target = moved.with_file_name(format!("kept-not-goat-{id}"));
    match std::fs::rename(moved, &target) {
        Ok(()) => target,
        Err(error) => {
            tracing::warn!(path = %moved.display(), %error, "could not set a replaced worktree aside from trash expiry");
            moved.to_path_buf()
        }
    }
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
    let scratch = scratch.to_path_buf();
    let tmp = tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&scratch).ok()?;
        let tmp = scratch.join(uuid::Uuid::new_v4().simple().to_string());
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&tmp).ok()?;
        Some(tmp)
    })
    .await
    .ok()??;
    // Agents see neither folder.
    let git = git.with_private_folders(&[moved, &tmp]);
    let index = tmp.join("index");
    // `common_dir` is canonical, so on Windows it is verbatim (`\\?\C:\...`), and git for Windows
    // exits 128 on a verbatim `--git-dir`: git gets the plain form of every path it is handed
    // (docs/design/windows-landmine-audit.md WA-6).
    use goat2_engine_api::verbatim::plain_path;
    let env = vec![(
        "GIT_INDEX_FILE".to_string(),
        plain_path(&index).to_string_lossy().into_owned(),
    )];
    let git_dir = format!("--git-dir={}", plain_path(common_dir).display());
    let work_tree = format!("--work-tree={}", plain_path(moved).display());
    let run = |args: Vec<String>| {
        let (env, git) = (env.clone(), &git);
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
    let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(tmp)).await;
    result
}

/// Removes this worktree's own entry from git (review P2: a repository-wide `git worktree prune`
/// would also drop the entry of any other worktree whose folder is missing right now, such as one
/// on an unmounted volume). Under the repository's admin lock (admin.rs), after checking that the
/// entry still names the moved folder.
async fn forget_entry(_git: &Git, prepared: &Prepared) -> Result<(), String> {
    let _admin = super::admin::lock_resolved(&prepared.common_dir).await;
    let prepared = prepared.clone();
    tokio::task::spawn_blocking(move || {
        let _admin = _admin;
        if prepared.real_path.exists() {
            return Err(
                "the worktree folder returned before its git entry was removed, so it was left"
                    .into(),
            );
        }
        let (Some(entries), Some(name)) =
            (prepared.admin_dir.parent(), prepared.admin_dir.file_name())
        else {
            return Err("git's entry for the worktree has no name, so it was left".into());
        };
        let removed = admin_entry::remove(entries, name, |gitdir| {
            let folder = Path::new(gitdir).parent();
            folder.is_some_and(|p| super::directory::same_real_path(p, &prepared.real_path))
        });
        match removed {
            Ok(Removed::Yes) => Ok(()),
            Ok(Removed::Locked) => {
                Err("git's entry for the worktree was locked meanwhile, so it was left".into())
            }
            Ok(Removed::Other) => {
                Err("git's entry for the worktree names another folder, so it was left".into())
            }
            Err(e) => Err(format!(
                "could not remove git's entry for the worktree: {e}"
            )),
        }
    })
    .await
    .map_err(|e| format!("could not join git entry removal: {e}"))?
}

/// `<data dir>/trash/.scratch`: private indexes for the re-hash.
pub fn removal_scratch(trash_root: &Path) -> PathBuf {
    trash_root.parent().unwrap_or(trash_root).join(".scratch")
}

/// How long a removal waits for the moved folder's deletion before it answers.
pub const DELETE_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Steps 2-3 after `move_aside`: prune the admin entry, re-hash, delete or keep.
pub async fn finish(
    git: &Git,
    prepared: &Prepared,
    moved: &Path,
    scratch: &Path,
) -> RemovalOutcome {
    finish_in_trash(git, prepared, moved, scratch, None).await
}

pub(crate) async fn finish_in_trash(
    git: &Git,
    prepared: &Prepared,
    moved: &Path,
    scratch: &Path,
    trash_root: Option<&Path>,
) -> RemovalOutcome {
    let allowed_root = trash_root.map(Path::to_path_buf);
    finish_with_deleter(git, prepared, moved, scratch, DELETE_WAIT, move |path| {
        goat2_host_kit::safe_delete::safe_remove_dir_all(&path, allowed_root.as_deref())
            .map_err(|e| std::io::Error::other(e.to_string()))
    })
    .await
}

async fn recheck_submodules(
    git: &Git,
    path: &Path,
    has_submodules: bool,
    paths: &[String],
) -> Result<(), String> {
    if !has_submodules {
        return Ok(());
    }
    check_submodule_paths(git, path, paths).await
}

pub(crate) async fn finish_with_deleter(
    git: &Git,
    prepared: &Prepared,
    moved: &Path,
    scratch: &Path,
    bound: std::time::Duration,
    deleter: impl FnOnce(PathBuf) -> std::io::Result<()> + Send + 'static,
) -> RemovalOutcome {
    let unknown = |reason: String, path: Option<PathBuf>| RemovalOutcome::Unknown {
        snapshot_ref: prepared.snapshot_ref.clone(),
        recoverable_path: path,
        reason,
    };
    if let Err(reason) = recheck_submodules(
        git,
        moved,
        prepared.has_submodules,
        &prepared.submodule_paths,
    )
    .await
    {
        return match std::fs::rename(moved, &prepared.real_path) {
            Ok(()) => RemovalOutcome::Kept {
                reason: format!("{reason}; the worktree was restored"),
            },
            Err(error) => unknown(
                format!("{reason}; could not restore the worktree: {error}"),
                Some(moved.to_path_buf()),
            ),
        };
    }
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
        Some(_) => match recheck_submodules(
            git,
            moved,
            prepared.has_submodules,
            &prepared.submodule_paths,
        )
        .await
        {
            Ok(()) => delete_moved(prepared, moved, bound, deleter).await,
            Err(reason) => RemovalOutcome::Retained {
                snapshot_ref: prepared.snapshot_ref.clone(),
                recoverable_path: moved.to_path_buf(),
                why: RetainedWhy::Changed,
                reason: format!("{reason}; it was kept in trash"),
            },
        },
    }
}

/// Deletes the moved folder on the blocking pool and waits at most `bound` for it. A slower
/// deletion keeps running in the background: the snapshot and git's entry are already settled,
/// and a folder left behind stays under `trash/worktrees`, which the cleanup run's trash expiry
/// sweeps.
async fn delete_moved(
    prepared: &Prepared,
    moved: &Path,
    bound: std::time::Duration,
    deleter: impl FnOnce(PathBuf) -> std::io::Result<()> + Send + 'static,
) -> RemovalOutcome {
    let path = moved.to_path_buf();
    let deletion = tokio::task::spawn_blocking(move || {
        let shown = path.display().to_string();
        let result = deleter(path);
        match &result {
            Ok(()) => tracing::info!(path = %shown, "moved worktree deleted"),
            Err(error) => {
                tracing::warn!(path = %shown, %error, "could not delete the moved worktree")
            }
        }
        result
    });
    let removed = |deleting_in_background: Option<PathBuf>| RemovalOutcome::Removed {
        snapshot_ref: prepared.snapshot_ref.clone(),
        has_changes: prepared.has_changes,
        deleting_in_background,
    };
    let failed = |reason: String| RemovalOutcome::Unknown {
        snapshot_ref: prepared.snapshot_ref.clone(),
        recoverable_path: Some(moved.to_path_buf()),
        reason: format!("could not delete the moved worktree: {reason}"),
    };
    match tokio::time::timeout(bound, deletion).await {
        Ok(Ok(Ok(()))) => removed(None),
        Ok(Ok(Err(error))) => failed(error.to_string()),
        Ok(Err(join_error)) => failed(join_error.to_string()),
        Err(_elapsed) => removed(Some(moved.to_path_buf())),
    }
}

/// Why a removal step of the Pool's main bot was not taken (GOAT2_POOL=1): the brain permit of its
/// MCP call ran out first. Callers map a kept removal with this reason to their brain refusal.
pub const BRAIN_PERMIT_RAN_OUT: &str =
    "not removed: this machine's Pool brain permit ran out before this step";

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
    remove_within(git, store, input, handles, still_free, FINISH_WAIT).await
}

/// How long a removal waits, once its checks passed, for the move and the steps after it.
pub const FINISH_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

pub(crate) async fn remove_within(
    git: &Git,
    store: &SnapshotStore,
    input: &RemovalInput,
    handles: Option<&OpenHandles>,
    still_free: impl AsyncFnOnce() -> Option<String>,
    bound: std::time::Duration,
) -> RemovalOutcome {
    let Some(lease) = super::lease::try_lease(&input.worktree_path) else {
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
    // Inside an MCP call of the Pool's main bot (GOAT2_POOL=1) its brain deadline must still hold
    // when the folder moves; the blocking pool may queue the rename, so it is checked there again.
    if goat2_engine_api::brain_deadline::call_brain_deadline_passed() {
        return RemovalOutcome::Kept {
            reason: BRAIN_PERMIT_RAN_OUT.into(),
        };
    }
    let deadline = goat2_engine_api::brain_deadline::call_brain_deadline();
    let snapshot_ref = prepared.snapshot_ref.clone();
    let trash_root = input.trash_root.clone();
    // The move and every step after it run as their own task, off the caller: a caller that stops
    // waiting (or is cancelled) never leaves a moved folder half handled, and the steps that may
    // be slow (the admin lock, the re-hash, the deletion) never hold up its answer for more than
    // `bound`. The lease goes with the rename, so no run starts in the folder before it moves.
    let git = git.clone();
    let input = input.clone();
    let rest = tokio::spawn(async move {
        let moving = input.clone();
        let moved = tokio::task::spawn_blocking(move || {
            let _lease = lease;
            if deadline.is_some_and(|d| d.passed()) {
                return Err(BRAIN_PERMIT_RAN_OUT.to_string());
            }
            move_aside(&moving)
        })
        .await;
        let moved = match moved {
            Ok(Ok(moved)) => moved,
            Ok(Err(reason)) => return RemovalOutcome::Kept { reason },
            Err(e) => {
                return RemovalOutcome::Kept {
                    reason: format!("could not move the worktree aside: {e}"),
                };
            }
        };
        if let Some(check) = input.moved_check.clone() {
            let probe = moved.clone();
            let kept = tokio::task::spawn_blocking(move || {
                (!(check.0)(&probe)).then(|| keep_out_of_expiry(&probe))
            })
            .await
            .unwrap_or_else(|_| Some(moved.clone()));
            if let Some(kept) = kept {
                return RemovalOutcome::Retained {
                    snapshot_ref: prepared.snapshot_ref.clone(),
                    recoverable_path: kept,
                    why: RetainedWhy::Changed,
                    reason: "the folder was replaced before it moved, so it was kept".into(),
                };
            }
        }
        finish_in_trash(
            &git,
            &prepared,
            &moved,
            &removal_scratch(&input.trash_root),
            Some(&input.trash_root),
        )
        .await
    });
    match tokio::time::timeout(bound, rest).await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(e)) => RemovalOutcome::Unknown {
            snapshot_ref,
            recoverable_path: None,
            reason: format!("the removal stopped unexpectedly: {e}"),
        },
        Err(_elapsed) => RemovalOutcome::Unknown {
            snapshot_ref,
            recoverable_path: None,
            reason: format!(
                "it is still being removed in the background; if it changed meanwhile it is kept under {}",
                trash_root.display()
            ),
        },
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// Ends the test's cmd and its PowerShell grandchild on every path, a failed assert included.
    struct Reap {
        child: std::process::Child,
        grandchild: Option<u32>,
    }

    impl Drop for Reap {
        fn drop(&mut self) {
            // While cmd lives, /T reaches the grandchild even before its pid is known.
            if matches!(self.child.try_wait(), Ok(None)) {
                let _ = Command::new("taskkill")
                    .args(["/T", "/F", "/PID", &self.child.id().to_string()])
                    .output();
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
            if let Some(pid) = self.grandchild {
                let _ = Command::new("taskkill")
                    .args(["/F", "/PID", &pid.to_string()])
                    .output();
            }
        }
    }

    /// docs/design/windows-landmine-audit.md cwd-locked-cannot-unlink and
    /// async-child-holds-dir-after-stop: Windows refuses to rename a folder that a live process
    /// uses as its working directory (os error 32), also when the process is a grandchild whose
    /// parent already ended. Removal's first step then keeps the worktree whole and says why;
    /// once the whole tree has ended, the same move goes through.
    #[test]
    fn a_process_in_the_worktree_keeps_it_whole_until_its_tree_ends() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(wt.join("src")).unwrap();
        std::fs::write(wt.join("src").join("a.txt"), b"a").unwrap();
        let input = RemovalInput {
            thread_id: "t1".into(),
            project_id: None,
            worktree_path: wt.clone(),
            branch: None,
            base_ref: None,
            reason: "test".into(),
            trash_root: dir.path().join("trash").join("worktrees"),
            moved_check: None,
        };
        // cmd starts a PowerShell grandchild that records its pid and waits; both have the
        // worktree as cwd. A raw command line: cmd does not read std's backslash-escaped quotes.
        let child = Command::new("cmd")
            .raw_arg(
                "/d /c powershell -NoLogo -NoProfile -NonInteractive -Command \"[IO.File]::WriteAllText('pid.tmp', $PID); Move-Item pid.tmp pid.txt; Start-Sleep 120\"",
            )
            .current_dir(&wt)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut reap = Reap {
            child,
            grandchild: None,
        };
        let started = Instant::now();
        let grandchild: u32 = loop {
            if let Some(pid) = std::fs::read_to_string(wt.join("pid.txt"))
                .ok()
                .and_then(|t| t.trim().parse().ok())
            {
                break pid;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "grandchild never started"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        reap.grandchild = Some(grandchild);
        let refused = move_aside(&input);
        // Kill only cmd: its PowerShell keeps the folder as cwd.
        let _ = reap.child.kill();
        let _ = reap.child.wait();
        let orphan_refused = move_aside(&input);
        // End what is left of the tree, as a provider's kill-on-close job does.
        let killed = Command::new("taskkill")
            .args(["/F", "/PID", &grandchild.to_string()])
            .status()
            .unwrap();
        assert!(
            killed.success(),
            "taskkill of the grandchild failed: {killed}"
        );
        let err = refused.expect_err("moved while a process ran in it");
        assert!(
            err.starts_with("could not move the worktree aside"),
            "{err}"
        );
        assert!(err.contains("(os error 32)"), "{err}");
        assert!(
            orphan_refused.is_err(),
            "moved while the orphaned grandchild ran in it"
        );
        assert!(wt.join("src").join("a.txt").exists());
        // The folder is released shortly after the last process ends.
        let started = Instant::now();
        let moved = loop {
            match move_aside(&input) {
                Ok(moved) => break moved,
                Err(e) => {
                    assert!(started.elapsed() < Duration::from_secs(10), "{e}");
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        };
        assert!(moved.join("src").join("a.txt").exists());
        assert!(!wt.exists());
    }
}
