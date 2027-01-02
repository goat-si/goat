#[path = "status_meta_cache.rs"]
mod meta_cache;
use super::restat_index;
use super::*;
use meta_cache::{RepoDirs, cached_base_ref, remember_base_ref, resolve_repo_meta};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, Semaphore, SemaphorePermit};

const RESULT_TTL: Duration = Duration::from_millis(150);
const MAX_IDLE_SLOTS: usize = 16;
/// Revalidate repository membership on every reuse within this window.
const PATHS_TTL: Duration = Duration::from_secs(60);
const MAX_CACHED_PATHS: usize = 64;
static READS: Semaphore = Semaphore::const_new(2);
static WORKTREES: LazyLock<Mutex<HashMap<PathBuf, Arc<WorktreeSlot>>>> =
    LazyLock::new(Mutex::default);
static REPO_PATHS: LazyLock<Mutex<HashMap<PathBuf, RepoPaths>>> = LazyLock::new(Mutex::default);

#[derive(Clone)]
struct RepoPaths {
    /// The index path as Git printed it (relative to the folder, or absolute).
    index_rel: String,
    root_path: String,
    /// The root with every link resolved: the folder's real path has to lead up to it.
    physical_root: PathBuf,
    /// A changed `.git` file may redirect a linked worktree or submodule.
    dot_git: DotGit,
    /// The folder holding the index (the repository's or the worktree's git dir), absolute.
    git_dir: Option<PathBuf>,
    /// The shared repository git common dir (`--git-common-dir`), canonicalized.
    common_dir: Option<PathBuf>,
    looked_up: Instant,
}

#[derive(Clone, PartialEq, Eq)]
enum DotGit {
    Dir,
    File(String),
    Link(PathBuf),
}

fn dot_git(root: &Path) -> Option<DotGit> {
    let path = root.join(".git");
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if meta.is_symlink() {
        std::fs::read_link(&path).ok().map(DotGit::Link)
    } else if meta.is_dir() {
        Some(DotGit::Dir)
    } else {
        std::fs::read_to_string(&path).ok().map(DotGit::File)
    }
}

impl RepoPaths {
    /// Verify freshness, unchanged .git and existing git dir. Resolve symlinks again and reject
    /// nested repositories between cwd and root.
    fn still_valid(&self, cwd: &Path) -> bool {
        if self.looked_up.elapsed() >= PATHS_TTL
            || dot_git(&self.physical_root).as_ref() != Some(&self.dot_git)
            || self.git_dir.as_deref().is_some_and(|dir| !dir.is_dir())
        {
            return false;
        }
        let Ok(physical) = std::fs::canonicalize(cwd) else {
            return false;
        };
        for dir in physical.ancestors() {
            if dir == self.physical_root {
                return true;
            }
            if std::fs::symlink_metadata(dir.join(".git")).is_ok() {
                return false;
            }
        }
        false
    }
}

fn cached_repo_paths(cwd: &Path) -> Option<RepoPaths> {
    #[cfg(test)]
    if UNCACHED_PATHS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|uncached| cwd.starts_with(uncached))
    {
        return None;
    }
    let mut cache = REPO_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    let paths = cache.get(cwd)?.clone();
    if paths.still_valid(cwd) {
        return Some(paths);
    }
    cache.remove(cwd);
    None
}

fn remember_repo_paths(cwd: &Path, paths: RepoPaths) {
    let mut cache = REPO_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= MAX_CACHED_PATHS && !cache.contains_key(cwd) {
        cache.retain(|_, cached| cached.looked_up.elapsed() < PATHS_TTL);
        if cache.len() >= MAX_CACHED_PATHS {
            cache.clear();
        }
    }
    cache.insert(cwd.to_owned(), paths);
}
/// Roots whose reads refresh an index copy however fast they are (tests of PERF-P1-07).
#[cfg(test)]
pub(super) static EAGER_RESTAT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Folders whose reads look the root and index up every time (tests that count those lookups).
#[cfg(test)]
pub(super) static UNCACHED_PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// How slow a porcelain read through the real index has to be before its copy is refreshed.
fn restat_threshold(_root: &Path) -> Duration {
    #[cfg(test)]
    if EAGER_RESTAT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|eager| _root.starts_with(eager))
    {
        return Duration::ZERO;
    }
    restat_index::RESTAT_AFTER
}

struct Snapshot {
    status: GitStatusResult,
    withheld_count: usize,
    branch_changes: tokio::sync::OnceCell<Option<goat2_contracts::GitBranchChanges>>,
    primary_remote: Option<String>,
    default_branch: Option<String>,
    has_untracked: bool,
}

struct Completed {
    started: Instant,
    finished: Instant,
    snapshot: Result<Arc<Snapshot>, GitActionError>,
}

#[derive(Default)]
struct WorktreeSlot {
    gate: Arc<AsyncMutex<()>>,
    completed: Mutex<Option<Completed>>,
}

// --show-toplevel resolves subdirectories and symlinks but distinguishes linked worktrees.
fn slot_for(root: &Path) -> Arc<WorktreeSlot> {
    let mut slots = WORKTREES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = slots.get(root) {
        return Arc::clone(existing);
    }
    let full = slots.len() >= MAX_IDLE_SLOTS;
    slots.retain(|_, slot| {
        Arc::strong_count(slot) > 1
            || (!full
                && slot
                    .completed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .is_some_and(|last| last.finished.elapsed() < RESULT_TTL))
    });
    Arc::clone(slots.entry(root.to_owned()).or_default())
}

// The Git runner retains this through child exit on cancellation, including the registry
// entry so another request cannot acquire a new gate for the same path during cleanup.
struct ReadPermit {
    _slot: Arc<WorktreeSlot>,
    _worktree: OwnedMutexGuard<()>,
    _global: SemaphorePermit<'static>,
}

struct ScanTarget {
    root_path: Option<String>,
    index: Option<PathBuf>,
    repo_dirs: Option<RepoDirs>,
}

impl WorktreeSlot {
    async fn read(
        self: &Arc<Self>,
        git: &Git,
        root: &Path,
        target: ScanTarget,
        requested: Instant,
        fresh: bool,
    ) -> Result<Arc<Snapshot>, GitActionError> {
        let lock = Arc::clone(&self.gate).lock_owned().await;
        {
            let completed = self.completed.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(last) = completed.as_ref()
                && requested <= (if fresh { last.started } else { last.finished })
                && last.finished.elapsed() <= RESULT_TTL
            {
                return last.snapshot.clone();
            }
        }
        let global = READS
            .acquire()
            .await
            .map_err(|_| GitActionError::Unavailable("Git status worker stopped.".into()))?;
        let permit = Arc::new(ReadPermit {
            _slot: Arc::clone(self),
            _worktree: lock,
            _global: global,
        });
        // Worktree scans outlive disconnected RPCs so other callers can share results.
        let git = git.clone();
        let root = root.to_owned();
        let slot = Arc::clone(self);
        tokio::spawn(async move {
            let started = Instant::now();
            let mut slow_without_copy = None;
            let ScanTarget {
                root_path,
                index,
                repo_dirs,
            } = target;
            let snapshot = scan(
                &git,
                &root,
                root_path,
                index.as_deref(),
                repo_dirs.as_ref(),
                Arc::clone(&permit),
                &mut slow_without_copy,
            )
            .await
            .map(Arc::new);
            *slot.completed.lock().unwrap_or_else(|e| e.into_inner()) = Some(Completed {
                started,
                finished: Instant::now(),
                snapshot: snapshot.clone(),
            });
            drop(permit);
            if let (Some(elapsed), Some(index)) = (slow_without_copy, index)
                && elapsed >= restat_threshold(&root)
                && restat_index::wants_refresh(&index)
            {
                // In the background, under the same two-read limit as status scans.
                tokio::spawn(async move {
                    let Ok(_global) = READS.acquire().await else {
                        return;
                    };
                    if let Err(reason) = restat_index::refresh(&git, &root, &index).await {
                        tracing::debug!(reason, "status index copy not refreshed");
                    }
                });
            }
            snapshot
        })
        .await
        .map_err(|_| GitActionError::Unavailable("Git status worker stopped.".into()))?
    }
}

/// Options controlling extra computed fields in [`read_git_status_with_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitStatusOptions {
    pub include_branch_changes: bool,
}

/// Read local Git status (v1 `GitVcsDriverCore.statusDetails`, `:2040-2235`).
pub async fn read_git_status(git: &Git, cwd: &Path) -> Result<GitStatusResult, GitActionError> {
    read_fresh_git_status_with_options(git, cwd, GitStatusOptions::default()).await
}

/// Read local Git status with optional branch-vs-base diff totals and remote-derived provider.
pub async fn read_git_status_with_options(
    git: &Git,
    cwd: &Path,
    options: GitStatusOptions,
) -> Result<GitStatusResult, GitActionError> {
    read_status_for_request(git, cwd, options, false).await
}

/// Read local Git status along with the deterministic count of credential/secret-denied paths
/// withheld from status and diff accounting.
pub async fn read_git_status_with_withheld(
    git: &Git,
    cwd: &Path,
    options: GitStatusOptions,
) -> Result<(GitStatusResult, usize), GitActionError> {
    read_status_with_withheld_for_request(git, cwd, options, false).await
}

/// Watch events, upstream refreshes and mutation checks require a scan started afterward.
pub(crate) async fn read_fresh_git_status_with_options(
    git: &Git,
    cwd: &Path,
    options: GitStatusOptions,
) -> Result<GitStatusResult, GitActionError> {
    read_status_for_request(git, cwd, options, true).await
}

pub(crate) async fn read_status_for_request(
    git: &Git,
    cwd: &Path,
    options: GitStatusOptions,
    fresh: bool,
) -> Result<GitStatusResult, GitActionError> {
    read_status_with_withheld_for_request(git, cwd, options, fresh)
        .await
        .map(|(status, _)| status)
}

async fn read_status_with_withheld_for_request(
    git: &Git,
    cwd: &Path,
    options: GitStatusOptions,
    fresh: bool,
) -> Result<(GitStatusResult, usize), GitActionError> {
    let requested = Instant::now();
    if !cwd.is_absolute() {
        return Err(GitActionError::InvalidRequest(
            "cwd must be an absolute path.".to_owned(),
        ));
    }
    if !cwd.is_dir() {
        return Err(GitActionError::Unavailable(
            "Workspace folder is unavailable.".to_owned(),
        ));
    }

    // Resolve lock path, root and common dir together on cache miss (v1
    // GitVcsDriverCore.ts:1490-1497,2049-2084).
    let (index_rel, root_path, repo_dirs) = match cached_repo_paths(cwd) {
        Some(paths) => (
            paths.index_rel,
            Some(paths.root_path),
            Some(RepoDirs {
                physical_root: paths.physical_root,
                git_dir: paths.git_dir,
                common_dir: paths.common_dir,
            }),
        ),
        None => {
            let rev_out = git
                .run(
                    "git_actions.status.index_path",
                    cwd,
                    &[
                        "rev-parse",
                        "--git-path",
                        "index",
                        "--show-toplevel",
                        "--git-common-dir",
                    ],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)?;
            if !rev_out.success() {
                if is_non_repository_stderr(&rev_out.stderr) {
                    return Ok((non_repo_status(), 0));
                }
                return Err(GitActionError::GitFailed("Git status failed.".to_owned()));
            }
            let mut rev_lines = rev_out.stdout.lines();
            let index_rel = rev_lines
                .next()
                .unwrap_or("")
                .trim_end_matches(['\r', '\n'])
                .to_owned();
            let root_path = rev_lines
                .next()
                .map(|s| s.trim_end_matches(['\r', '\n']).to_owned())
                .filter(|s| !s.is_empty());
            // Git prints `--git-common-dir` relative to `cwd` (not `root`).
            let common_dir = rev_lines
                .next()
                .map(|s| s.trim_end_matches(['\r', '\n']))
                .filter(|s| !s.is_empty())
                .map(|raw| {
                    let p = Path::new(raw);
                    let abs = if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        cwd.join(p)
                    };
                    std::fs::canonicalize(&abs).unwrap_or(abs)
                });
            let mut repo_dirs = None;
            // Cache only worktrees with an index path. Plain folders can become repos.
            if let Some(root) = root_path.as_ref()
                && !index_rel.is_empty()
            {
                let index = Path::new(&index_rel);
                let index = if index.is_absolute() {
                    index.to_path_buf()
                } else {
                    cwd.join(index)
                };
                let git_dir = index.parent().map(Path::to_path_buf);
                if let Ok(physical_root) = std::fs::canonicalize(root)
                    && let Some(dot_git) = dot_git(&physical_root)
                {
                    repo_dirs = Some(RepoDirs {
                        physical_root: physical_root.clone(),
                        git_dir: git_dir.clone(),
                        common_dir: common_dir.clone(),
                    });
                    remember_repo_paths(
                        cwd,
                        RepoPaths {
                            index_rel: index_rel.clone(),
                            root_path: root.clone(),
                            physical_root,
                            dot_git,
                            git_dir,
                            common_dir,
                            looked_up: Instant::now(),
                        },
                    );
                }
            }
            (index_rel, root_path, repo_dirs)
        }
    };
    let index_rel = index_rel.as_str();
    if !index_rel.is_empty() {
        let index_path = if Path::new(index_rel).is_absolute() {
            PathBuf::from(index_rel)
        } else {
            cwd.join(index_rel)
        };
        let mut lock_os = index_path.into_os_string();
        lock_os.push(".lock");
        if PathBuf::from(lock_os).exists() {
            return Err(GitActionError::Precondition(
                "Git index is locked. Status will resume when the index lock is removed."
                    .to_owned(),
            ));
        }
    }

    let root = root_path.as_deref().map(Path::new).unwrap_or(cwd);
    let index = (!index_rel.is_empty()).then(|| {
        let index = if Path::new(index_rel).is_absolute() {
            PathBuf::from(index_rel)
        } else {
            cwd.join(index_rel)
        };
        // One copy per index, whichever alias or subfolder the caller named.
        std::fs::canonicalize(&index).unwrap_or(index)
    });
    let slot = slot_for(root);
    let snapshot = slot
        .read(
            git,
            root,
            ScanTarget {
                root_path: root_path.clone(),
                index,
                repo_dirs,
            },
            requested,
            fresh,
        )
        .await?;
    let mut result = snapshot.status.clone();
    if options.include_branch_changes && result.is_repo {
        result.branch_changes = snapshot
            .branch_changes
            .get_or_init(|| {
                branch_changes::read_branch_change_totals(
                    git,
                    branch_changes::BranchChangesInput {
                        cwd: root,
                        root_path: root_path.as_deref(),
                        branch: result.ref_name.as_deref(),
                        is_default_ref: result.is_default_ref,
                        primary_remote: snapshot.primary_remote.as_deref(),
                        default_branch: snapshot.default_branch.as_deref(),
                        has_untracked: snapshot.has_untracked,
                    },
                )
            })
            .await
            .clone();
    }
    Ok((result, snapshot.withheld_count))
}

/// `non_interactive_env` reading `copy` as the index when there is one.
fn index_env(copy: Option<&Path>) -> Vec<(String, String)> {
    let mut env = non_interactive_env();
    if let Some(copy) = copy {
        env.push(("GIT_INDEX_FILE".to_owned(), copy.display().to_string()));
    }
    env
}

async fn porcelain(
    git: &Git,
    cwd: &Path,
    copy: Option<&Path>,
    permit: &Arc<ReadPermit>,
) -> Result<crate::worktree::git::GitOutput, GitActionError> {
    // Across the WSL bridge every stat is a round trip: read the index in parallel, and start no
    // monitor there. The full status is never cut short here: commits are admitted by it.
    let mut args = Vec::with_capacity(9);
    if goat2_host_kit::wsl::slow_git_path(cwd) {
        args.extend(["-c", "core.fsmonitor=false", "-c", "core.preloadIndex=true"]);
    }
    args.extend([
        "status",
        "--porcelain=2",
        "--branch",
        "-z",
        "--untracked-files=normal",
    ]);
    git.run(
        "git_actions.status.porcelain",
        cwd,
        &args,
        GitOptions {
            hold_until_exit: Some(Arc::clone(permit) as Arc<dyn std::any::Any + Send + Sync>),
            allow_non_zero_exit: true,
            env: index_env(copy),
            timeout: Some(QUICK_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .map_err(map_git_error)
}

/// Numstat of the index against HEAD, scoped to the changed tracked paths when they are few.
async fn diff_index(
    git: &Git,
    cwd: &Path,
    root_path: Option<&str>,
    tracked_paths: &BTreeSet<String>,
    copy: Option<&Path>,
) -> Result<crate::worktree::git::GitOutput, GitActionError> {
    let options = || GitOptions {
        allow_non_zero_exit: true,
        env: index_env(copy),
        timeout: Some(QUICK_TIMEOUT),
        ..Default::default()
    };
    if should_scope_diff_index(tracked_paths)
        && let Some(root) = root_path
    {
        let mut args: Vec<&str> = Vec::with_capacity(7 + tracked_paths.len());
        args.extend([
            "--literal-pathspecs",
            "diff-index",
            "-M",
            "--numstat",
            "-z",
            "HEAD",
            "--",
        ]);
        args.extend(tracked_paths.iter().map(String::as_str));
        git.run(
            "git_actions.status.numstat",
            Path::new(root),
            &args,
            options(),
        )
        .await
        .map_err(map_git_error)
    } else {
        git.run(
            "git_actions.status.numstat",
            cwd,
            &["diff-index", "-M", "--numstat", "-z", "HEAD", "--"],
            options(),
        )
        .await
        .map_err(map_git_error)
    }
}

async fn scan(
    git: &Git,
    cwd: &Path,
    root_path: Option<String>,
    index: Option<&Path>,
    repo_dirs: Option<&RepoDirs>,
    permit: Arc<ReadPermit>,
    slow_without_copy: &mut Option<Duration>,
) -> Result<Snapshot, GitActionError> {
    // A refreshed copy of the index while the real one is unchanged (restat_index.rs).
    let copy = index.and_then(restat_index::current_copy);
    // Parallel local reads (v1 GitVcsDriverCore.ts:1535-1580). Override
    // status.showUntrackedFiles=all to avoid recursive walks.
    let ((status_res, copy, elapsed), meta_res) = tokio::join!(
        async {
            let started = Instant::now();
            let first = porcelain(git, cwd, copy.as_ref().map(|c| c.path()), &permit).await;
            match (copy, index) {
                // A copy git could not read, or that changed under the read (git takes a missing
                // index for an empty one), is dropped and the real index read instead.
                (Some(copy), Some(index))
                    if !copy.intact()
                        || first.as_ref().is_err()
                        || first.as_ref().is_ok_and(|o| !o.success()) =>
                {
                    restat_index::forget(index);
                    let started = Instant::now();
                    (
                        porcelain(git, cwd, None, &permit).await,
                        None,
                        started.elapsed(),
                    )
                }
                (copy, _) => (first, copy, started.elapsed()),
            }
        },
        resolve_repo_meta(git, cwd, repo_dirs),
    );
    drop(permit);
    let status_out = status_res?;
    if copy.is_none() && status_out.success() {
        *slow_without_copy = Some(elapsed);
    }
    if !status_out.success() {
        if is_non_repository_stderr(&status_out.stderr) {
            return Ok(Snapshot {
                status: non_repo_status(),
                withheld_count: 0,
                branch_changes: Default::default(),
                default_branch: None,
                primary_remote: None,
                has_untracked: false,
            });
        }
        if status_out
            .stderr
            .to_ascii_lowercase()
            .contains("index.lock")
        {
            return Err(GitActionError::Precondition(
                "Git index is locked. Status will resume when the index lock is removed."
                    .to_owned(),
            ));
        }
        return Err(GitActionError::GitFailed("Git status failed.".to_owned()));
    }

    let mut ref_name: Option<String> = None;
    let mut upstream_ref: Option<String> = None;
    let mut ahead_count: u32 = 0;
    let mut behind_count: u32 = 0;
    let mut upstream_live = false;
    let mut has_working_tree_changes = false;
    let filter_root = root_path.as_deref().map(Path::new).unwrap_or(cwd);
    let mut withheld_paths: BTreeSet<String> = BTreeSet::new();
    let mut collapsed_untracked_dirs: Vec<String> = Vec::new();
    let mut status_paths: BTreeSet<String> = BTreeSet::new();
    let mut tracked_paths: BTreeSet<String> = BTreeSet::new();

    let records: Vec<&str> = status_out.stdout.split('\0').collect();
    let mut idx = 0;
    while idx < records.len() {
        let line = records[idx];
        idx += 1;
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            let trimmed = rest.trim();
            ref_name =
                (!trimmed.is_empty() && !trimmed.starts_with('(')).then(|| trimmed.to_owned());
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            let trimmed = rest.trim();
            upstream_ref = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.ab ") {
            upstream_live = true;
            let (a, b) = parse_branch_ab(rest.trim());
            ahead_count = a;
            behind_count = b;
            continue;
        }
        if line == "# branch.oid (initial)" {
            upstream_live = true;
        }
        if !line.is_empty() && !line.starts_with('#') {
            has_working_tree_changes = true;
            let is_tracked = !line.starts_with("? ");
            let path = parse_porcelain_path(line);
            let orig = if line.starts_with("2 ") {
                let o = records.get(idx).copied().filter(|s| !s.is_empty());
                idx += usize::from(records.get(idx).is_some());
                o
            } else {
                None
            };
            let is_collapsed_dir = !is_tracked && path.is_some_and(|p| p.ends_with('/'));
            if is_collapsed_dir && let Some(dir) = path {
                collapsed_untracked_dirs.push(dir.to_owned());
            } else {
                let denied = path
                    .is_some_and(|p| branch_changes::is_denied_local_diff_path(filter_root, p))
                    || orig
                        .is_some_and(|o| branch_changes::is_denied_local_diff_path(filter_root, o));
                if denied {
                    if let Some(p) = path {
                        withheld_paths.insert(p.to_owned());
                    } else if let Some(o) = orig {
                        withheld_paths.insert(o.to_owned());
                    }
                }
            }
            if let Some(path) = path {
                status_paths.insert(path.to_owned());
                if is_tracked {
                    tracked_paths.insert(path.to_owned());
                }
            }
            if let Some(orig) = orig {
                status_paths.insert(orig.to_owned());
                tracked_paths.insert(orig.to_owned());
            }
        }
    }

    if !collapsed_untracked_dirs.is_empty() {
        let expanded = branch_changes::list_untracked_files_in_dirs(
            git,
            filter_root,
            &collapsed_untracked_dirs,
        )
        .await;
        let mut matched_any_dir: BTreeSet<&str> = BTreeSet::new();
        for file in expanded {
            if branch_changes::is_denied_local_diff_path(filter_root, &file) {
                for dir in &collapsed_untracked_dirs {
                    if file.starts_with(dir.as_str()) {
                        matched_any_dir.insert(dir.as_str());
                    }
                }
                withheld_paths.insert(file);
            }
        }
        for dir in &collapsed_untracked_dirs {
            if !matched_any_dir.contains(dir.as_str())
                && branch_changes::is_denied_local_diff_path(filter_root, dir)
            {
                withheld_paths.insert(dir.clone());
            }
        }
    }

    // Skip diff-index without tracked changes. Literal repo-root paths on small sets avoid
    // rehashing unchanged files. Compare against HEAD with unborn fallback (v1
    // GitVcsDriverCore.ts:2108-2137).
    let mut numstat = BTreeMap::new();
    let mut record_numstat = |stdout: &str| {
        for entry in parse_numstat_z_entries(stdout) {
            let denied = branch_changes::is_denied_local_diff_path(filter_root, &entry.to_path)
                || entry.from_path.as_deref().is_some_and(|from| {
                    branch_changes::is_denied_local_diff_path(filter_root, from)
                });
            if denied {
                withheld_paths.insert(entry.to_path);
                continue;
            }
            let slot = numstat.entry(entry.to_path).or_insert((0u32, 0u32));
            slot.0 = slot.0.saturating_add(entry.insertions);
            slot.1 = slot.1.saturating_add(entry.deletions);
        }
    };
    if !tracked_paths.is_empty() {
        let first = diff_index(
            git,
            cwd,
            root_path.as_deref(),
            &tracked_paths,
            copy.as_ref().map(|c| c.path()),
        )
        .await;
        let diff_out = match (&copy, index) {
            (Some(copy), Some(index))
                if !copy.intact()
                    || first.as_ref().is_ok_and(|o| !o.success())
                    || first.is_err() =>
            {
                restat_index::forget(index);
                diff_index(git, cwd, root_path.as_deref(), &tracked_paths, None).await?
            }
            _ => first?,
        };
        drop(copy);
        if diff_out.success() {
            record_numstat(&diff_out.stdout);
        } else if is_unborn_head_stderr(&diff_out.stderr) {
            for args in [
                &["diff", "--cached", "--numstat", "-z"][..],
                &["diff-files", "--numstat", "-z"][..],
            ] {
                if let Ok(out) = git
                    .run(
                        "git_actions.status.numstat_unborn",
                        cwd,
                        args,
                        GitOptions {
                            allow_non_zero_exit: true,
                            env: non_interactive_env(),
                            timeout: Some(QUICK_TIMEOUT),
                            ..Default::default()
                        },
                    )
                    .await
                    && out.success()
                {
                    record_numstat(&out.stdout);
                }
            }
        }
    }

    let has_untracked = branch_changes::has_untracked_entries(&status_paths, &tracked_paths);
    for path in status_paths {
        numstat.entry(path).or_insert((0, 0));
    }
    let mut total_ins: u32 = 0;
    let mut total_del: u32 = 0;
    let files: Vec<GitStatusFile> = numstat
        .into_iter()
        .map(|(path, (insertions, deletions))| {
            total_ins = total_ins.saturating_add(insertions);
            total_del = total_del.saturating_add(deletions);
            GitStatusFile {
                path,
                insertions,
                deletions,
            }
        })
        .collect();

    let (remotes, default_branch, source_control_provider) = meta_res?;
    let has_primary_remote = !remotes.is_empty();
    let primary_remote = crate::worktree::default_branch::resolve_primary_remote(&remotes);
    // v1 gitPushDestinationChecks.ts:50-56 and GitVcsDriverCore.ts:1678-1710 @ 064e2b2814d.
    if !upstream_live {
        upstream_ref = None;
    }
    let is_default_ref = ref_name.as_deref().is_some_and(|b| {
        default_branch.as_deref() == Some(b)
            || (default_branch.is_none() && matches!(b, "main" | "master"))
    });
    let base_ahead = if let Some(branch) = ref_name
        .as_deref()
        .filter(|_| !is_default_ref || upstream_ref.is_none())
    {
        let resolved_base = if let Some(dirs) = repo_dirs
            && let Some(hit) =
                cached_base_ref(dirs, branch, primary_remote, default_branch.as_deref())
        {
            hit
        } else {
            let (base, probed) = upstream::resolve_base_with_probes(
                git,
                cwd,
                branch,
                primary_remote,
                default_branch.as_deref(),
            )
            .await;
            if let Some(dirs) = repo_dirs {
                remember_base_ref(
                    dirs,
                    branch,
                    primary_remote,
                    default_branch.as_deref(),
                    base.clone(),
                    probed,
                );
            }
            base
        };
        upstream::ahead_against_resolved_base(git, cwd, resolved_base.as_deref()).await
    } else {
        0
    };
    if upstream_ref.is_none() && ref_name.is_some() {
        ahead_count = base_ahead;
        behind_count = 0;
    }
    let ahead_of_default_count = if is_default_ref { 0 } else { base_ahead };

    let status = GitStatusResult {
        is_repo: true,
        source_control_provider,
        has_primary_remote,
        repository_parent: None,
        repository_parent_remote: None,
        publish_pending: None,
        is_default_ref,
        ref_name,
        has_upstream: upstream_ref.is_some(),
        upstream_ref,
        ahead_count,
        behind_count,
        ahead_of_default_count,
        has_working_tree_changes,
        working_tree: GitWorkingTreeStatus {
            root_path,
            files,
            insertions: total_ins,
            deletions: total_del,
        },
        pr_templates: None,
        branch_changes: None,
        pr: None,
    };
    Ok(Snapshot {
        status,
        withheld_count: withheld_paths.len(),
        branch_changes: Default::default(),
        primary_remote: primary_remote.map(str::to_owned),
        default_branch,
        has_untracked,
    })
}
