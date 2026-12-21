//! Zero-registration managed bare-repository bootstrapper for remote worktree launches (Phase A).
//!
//! Layout: `<data_dir>/repos/<host_lower>/<owner_lower>/<repo_lower>--<sha256_12>.git` (`0700`
//! directory permissions; collision-resistant on case-insensitive macOS/Windows volumes).
//!
//! Security invariants:
//! - Only validated, canonical HTTPS URLs (`goat2_contracts::HttpsRepoUrl`) are accepted.
//! - Connection-time destination & transport hardening (`transport.rs`): isolated Git config
//!   (`GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, clean `GIT_CONFIG_COUNT`, stripped
//!   `GIT_CONFIG_PARAMETERS`/`GIT_CONFIG`), `protocol.allow=never` + `protocol.https.allow=always`,
//!   `http.followRedirects=false`, and per-call authenticated loopback `CONNECT` tunnel enforcing
//!   public-IP DNS resolution without DNS rebinding.
//! - Uses a standard bare repo with explicit `remote.origin.fetch = +refs/heads/*:refs/remotes/origin/*`
//!   (never `git clone --mirror`, which collides with local worktree branch refs).
//! - Always sets `core.hooksPath=/dev/null` (Windows: `NUL`) before any fetch and enforces
//!   fail-closed `repository_actions_enabled = false` and `submodules = none` for every managed
//!   bare repository root AND every linked worktree checked out from it (P0-2, P0-3).
//! - Pinned-root TOCTOU guards (`pin.rs`) + descriptor-bound `posix_spawn` `fchdir` execution
//!   (`pin_spawn.rs`) bind every Git command to the verified directory descriptor (`GIT_DIR=.`),
//!   verify published leaf `(dev, ino)` after `renameat`, and clean up staging directories
//!   descriptor-relatively (`unlinkat`, P0-4).
//! - Per-repository async mutex + cross-platform nonblocking `File::try_lock` (bounded &
//!   cancellable) serializes concurrent launches.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;

use goat2_contracts::HttpsRepoUrl;
use sha2::{Digest, Sha256};
use tokio::sync::OwnedMutexGuard;

use super::directory::ensure_unindexed;
use super::git::{Git, GitCommandError, GitFailureReason, GitOptions, LineSink};
use super::space::{DiskSpace, SpaceLevel};

mod config_identity;
mod git_ops;
mod pin;
mod pin_spawn;
mod transport;

use git_ops::{
    enforce_bare_repo_config, init_pinned_bare_repo, probe_pinned_bare_repo,
    run_hardened_origin_fetch, sync_default_head, verify_existing_repo_identity,
};
#[cfg(not(unix))]
use pin::pin_parent_dir;
#[cfg(unix)]
use pin::unix_pin;
use pin::{LOCK_WAIT_TIMEOUT, StagingDirGuard, acquire_file_lock_cancellable};
use pin_spawn::PinnedGitTarget;
use transport::{HttpsConnectGuard, hardened_network_env};

/// Subdirectory under `<data_dir>` holding GOAT-managed bare repositories.
pub const MANAGED_REPOS_DIR: &str = "repos";

/// Explicit fetch refspec for standard bare repositories (never `--mirror`).
pub const MANAGED_REPO_FETCH_REFSPEC: &str = "+refs/heads/*:refs/remotes/origin/*";

/// Local Git config key recording the exact canonical HTTPS URL that owns a managed bare repo.
const MANAGED_CANONICAL_URL_KEY: &str = "goat2.managedCanonicalUrl";

/// Stall timeout (silence without stderr bytes) for bootstrap fetch.
pub const MANAGED_REPO_FETCH_STALL: Duration = Duration::from_secs(120);

/// Total wall-clock ceiling for bootstrap fetch.
pub const MANAGED_REPO_FETCH_TOTAL: Duration = Duration::from_secs(300);

const OP: &str = "worktree.managed_repo";

/// Platform null path used to disable all Git hooks on auto-bootstrapped repositories.
pub fn null_hooks_path() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// `<data_dir>/repos`.
pub fn managed_repos_root(data_dir: &Path) -> PathBuf {
    data_dir.join(MANAGED_REPOS_DIR)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManagedRepoError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    UnsafePath(String),
    #[error("{0}")]
    DiskSpace(String),
    #[error("{0}")]
    Stopped(String),
    #[error("{0}")]
    Fetch(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedRepoReady {
    pub repo_path: PathBuf,
    pub default_branch: Option<String>,
    pub created: bool,
}

fn canonical_url_hash12(url: &HttpsRepoUrl) -> String {
    let digest = Sha256::digest(url.as_str().as_bytes());
    let mut hex = String::with_capacity(12);
    for byte in &digest[..6] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Collision-resistant relative path segments beneath `<data_dir>/repos`:
/// `[<host_lower>, <parents_lower...>, <repo_lower>--<sha256_12>.git]` (P1-3).
fn relative_repo_segments(url: &HttpsRepoUrl) -> Result<Vec<String>, ManagedRepoError> {
    let (host, port, parents, repo_stem) = url
        .components()
        .ok_or_else(|| ManagedRepoError::InvalidInput("Invalid HTTPS repository URL.".into()))?;
    let host_dir = match port {
        Some(p) => format!("{host}__{p}"),
        None => host,
    };
    let hash12 = canonical_url_hash12(url);
    let mut segments = Vec::with_capacity(parents.len() + 2);
    segments.push(host_dir.to_ascii_lowercase());
    for parent in parents {
        segments.push(parent.to_ascii_lowercase());
    }
    segments.push(format!("{}--{hash12}.git", repo_stem.to_ascii_lowercase()));
    for seg in &segments {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.contains('/')
            || seg.contains('\\')
            || seg.contains('\0')
        {
            return Err(ManagedRepoError::InvalidInput(
                "Repository URL maps to an unsafe path segment.".into(),
            ));
        }
    }
    Ok(segments)
}

/// Deterministic, collision-resistant bare repository path under `<data_dir>/repos`.
pub fn managed_repo_path(data_dir: &Path, url: &HttpsRepoUrl) -> Result<PathBuf, ManagedRepoError> {
    let mut path = managed_repos_root(data_dir);
    for seg in relative_repo_segments(url)? {
        path.push(seg);
    }
    Ok(path)
}

/// Strips GOAT's internal bare-repository cache suffix (`<repo>--<sha256_12>.git` or
/// `<repo>--<sha256_12>`) for display labels only. Never alters actual paths or project IDs.
pub fn strip_managed_bare_repo_suffix(segment: &str) -> &str {
    let bytes = segment.as_bytes();
    let without_git = if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".git")
    {
        &segment[..segment.len() - 4]
    } else {
        segment
    };
    let Some((stem, hash)) = without_git.rsplit_once("--") else {
        return segment;
    };
    if !stem.is_empty() && hash.len() == 12 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        stem
    } else {
        segment
    }
}

/// Canonicalize the nearest existing ancestor plus any non-existent normal tail segments.
fn normalize_for_containment(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return None;
    }
    let mut ancestor = path;
    let mut tail = Vec::new();
    loop {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => {
                let mut real = std::fs::canonicalize(ancestor).ok()?;
                for seg in tail.iter().rev() {
                    real.push(seg);
                }
                return Some(real);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tail.push(ancestor.file_name()?.to_os_string());
                ancestor = ancestor.parent()?;
            }
            Err(_) => return None,
        }
    }
}

fn component_eq(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
    if cfg!(any(target_os = "macos", windows)) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

fn path_strictly_within(root: &Path, candidate: &Path) -> bool {
    let root_comps: Vec<_> = root.components().collect();
    let cand_comps: Vec<_> = candidate.components().collect();
    cand_comps.len() > root_comps.len()
        && root_comps
            .iter()
            .zip(cand_comps.iter())
            .all(|(r, p)| component_eq(r.as_os_str(), p.as_os_str()))
}

/// Whether `path` falls strictly inside `<data_dir>/repos` (used to enforce fail-closed
/// `repository_actions_enabled = false`, hook suppression, and `submodules = none`).
///
/// Fail-closed (P0-4): returns `true` when either the canonical path OR the lexical path lies
/// inside `<data_dir>/repos`, or when containment resolution fails while `<data_dir>/repos`
/// exists (preventing a resolution error from bypassing the prohibition).
pub fn is_managed_bare_repo_root(data_dir: &Path, path: &Path) -> bool {
    let repos_root = managed_repos_root(data_dir);
    if path_strictly_within(&repos_root, path) {
        return true;
    }
    match (
        normalize_for_containment(&repos_root),
        normalize_for_containment(path),
    ) {
        (Some(root_norm), Some(path_norm)) => path_strictly_within(&root_norm, &path_norm),
        _ => repos_root.exists(),
    }
}

#[derive(Debug)]
enum AncestorRepo {
    /// Ancestor `.git` regular file pointing via `gitdir:`/`commondir` to a common Git dir.
    LinkedCommon(PathBuf),
    /// Ancestor `.git` directory or symlink (normal non-linked checkout).
    NormalRepo,
    /// No enclosing `.git` entry found.
    None,
}

/// Walks ancestors of `start` (matching Git's upward discovery) to classify the enclosing repo.
fn discover_ancestor_repo(start: &Path) -> AncestorRepo {
    for dir in start.ancestors() {
        let dot_git = dir.join(".git");
        match std::fs::symlink_metadata(&dot_git) {
            Ok(meta) => {
                if !meta.is_file() || meta.file_type().is_symlink() {
                    return AncestorRepo::NormalRepo;
                }
                let Ok(text) = std::fs::read_to_string(&dot_git) else {
                    return AncestorRepo::NormalRepo;
                };
                let Some(raw_gitdir) = text.trim().strip_prefix("gitdir:").map(str::trim) else {
                    return AncestorRepo::NormalRepo;
                };
                if raw_gitdir.is_empty() {
                    return AncestorRepo::NormalRepo;
                }
                let gitdir_path = Path::new(raw_gitdir);
                let resolved_gitdir = if gitdir_path.is_absolute() {
                    gitdir_path.to_path_buf()
                } else {
                    dir.join(gitdir_path)
                };
                let commondir_file = resolved_gitdir.join("commondir");
                if let Ok(common_text) = std::fs::read_to_string(&commondir_file) {
                    let trimmed = common_text.trim();
                    if !trimmed.is_empty() {
                        let p = Path::new(trimmed);
                        let joined = if p.is_absolute() {
                            p.to_path_buf()
                        } else {
                            resolved_gitdir.join(p)
                        };
                        return AncestorRepo::LinkedCommon(
                            std::fs::canonicalize(&joined).unwrap_or(joined),
                        );
                    }
                }
                return AncestorRepo::LinkedCommon(
                    std::fs::canonicalize(&resolved_gitdir).unwrap_or(resolved_gitdir),
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return AncestorRepo::None,
        }
    }
    AncestorRepo::None
}

/// Fail-closed check whether `path` (physically OR lexically) is a managed bare repository OR a
/// linked worktree whose common Git directory lies inside `<data_dir>/repos` (R4 P0-1 / P0-3).
pub fn is_managed_repo_or_linked_worktree(data_dir: &Path, path: &Path) -> bool {
    if is_managed_bare_repo_root(data_dir, path) {
        return true;
    }
    if let Ok(real) = std::fs::canonicalize(path) {
        if is_managed_bare_repo_root(data_dir, &real) {
            return true;
        }
        if let AncestorRepo::LinkedCommon(common) = discover_ancestor_repo(&real)
            && is_managed_bare_repo_root(data_dir, &common)
        {
            return true;
        }
    }
    if let AncestorRepo::LinkedCommon(common) = discover_ancestor_repo(path)
        && is_managed_bare_repo_root(data_dir, &common)
    {
        return true;
    }
    false
}

/// If `path` resolves physically to a verified managed bare repository OR a linked checkout
/// belonging to one — and does NOT cross checkout boundaries through a directory alias that
/// disagrees with its lexical enclosing repository — returns the verified bare repo root (R4 P0-1).
pub fn managed_common_bare_root(data_dir: &Path, path: &Path) -> Option<PathBuf> {
    if is_verified_managed_bare_repo(data_dir, path) {
        return Some(path.to_path_buf());
    }
    let real = std::fs::canonicalize(path).ok()?;
    let AncestorRepo::LinkedCommon(phys_common) = discover_ancestor_repo(&real) else {
        return None;
    };
    if !is_verified_managed_bare_repo(data_dir, &phys_common) {
        return None;
    }
    // Reject cross-checkout directory aliases whose lexical enclosing repository disagrees with
    // the physical managed repository Git would actually operate on (R4 P0-1).
    match discover_ancestor_repo(path) {
        AncestorRepo::None => Some(phys_common),
        AncestorRepo::NormalRepo => None,
        AncestorRepo::LinkedCommon(lex_common) => {
            let same = match (
                std::fs::canonicalize(&lex_common),
                std::fs::canonicalize(&phys_common),
            ) {
                (Ok(a), Ok(b)) => a == b,
                _ => lex_common == phys_common,
            };
            same.then_some(phys_common)
        }
    }
}

use config_identity::read_persisted_canonical_url_from_config;

/// Strict positive verification (used before granting explicit `GIT_DIR` access, P0-3 / P1-1 / P1-4):
/// walks the **original** path components below `repos_root` (NEVER canonicalizing `path` before
/// checking symlinks), requires valid bare repo files AND a persisted `goat2.managedCanonicalUrl`
/// whose deterministic relative path matches the exact original path segments!
pub fn is_verified_managed_bare_repo_under_repos_root(repos_root: &Path, path: &Path) -> bool {
    if !repos_root.is_absolute()
        || !path.is_absolute()
        || repos_root
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    let Ok(root_meta) = std::fs::symlink_metadata(repos_root) else {
        return false;
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return false;
    }
    // Extract original relative tail below `repos_root` without canonicalizing `path` first.
    let (walk_base, rel_path) = if let Ok(rel) = path.strip_prefix(repos_root) {
        (repos_root.to_path_buf(), rel.to_path_buf())
    } else if let Ok(real_root) = std::fs::canonicalize(repos_root)
        && let Ok(rel) = path.strip_prefix(&real_root)
    {
        (real_root, rel.to_path_buf())
    } else {
        return false;
    };

    let mut original_segments: Vec<String> = Vec::new();
    let mut cur = walk_base;
    for comp in rel_path.components() {
        let Component::Normal(seg) = comp else {
            return false;
        };
        cur.push(seg);
        let Ok(meta) = std::fs::symlink_metadata(&cur) else {
            return false;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return false;
        }
        let Some(seg_str) = seg.to_str() else {
            return false;
        };
        original_segments.push(seg_str.to_owned());
    }
    if original_segments.len() < 3 || !looks_like_bare_repo_dir(&cur) {
        return false;
    }
    // P1-1: verify persisted canonical identity AND exact deterministic segment equality.
    let Some(canonical_url) = read_persisted_canonical_url_from_config(&cur) else {
        return false;
    };
    let Ok(expected_segments) = relative_repo_segments(&canonical_url) else {
        return false;
    };
    expected_segments.len() == original_segments.len()
        && expected_segments
            .iter()
            .zip(original_segments.iter())
            .all(|(exp, got)| component_eq(exp.as_ref(), got.as_ref()))
}

/// Strict positive verification under `<data_dir>/repos` (P0-3 / P1-1 / P1-4).
pub fn is_verified_managed_bare_repo(data_dir: &Path, path: &Path) -> bool {
    is_verified_managed_bare_repo_under_repos_root(&managed_repos_root(data_dir), path)
}

/// Returns `base.for_bare_repo(root)` ONLY when `root` is a verified managed bare repository under
/// `<data_dir>/repos`; otherwise returns `base.clone()` so arbitrary directories never receive
/// implicit `GIT_DIR` (P0-3, P1-4).
pub fn git_for_verified_root(base: &Git, data_dir: &Path, root: &Path) -> Git {
    if is_verified_managed_bare_repo(data_dir, root) {
        base.for_bare_repo(root)
    } else {
        base.clone()
    }
}

/// Same as [`git_for_verified_root`] when the caller holds `repos_root` (`<data_dir>/repos`).
pub fn git_for_verified_repos_root(base: &Git, repos_root: Option<&Path>, root: &Path) -> Git {
    if repos_root.is_some_and(|rr| is_verified_managed_bare_repo_under_repos_root(rr, root)) {
        base.for_bare_repo(root)
    } else {
        base.clone()
    }
}

/// Fast structural check before probing an explicitly authorized bare repository.
pub fn looks_like_bare_repo_dir(path: &Path) -> bool {
    let head = path.join("HEAD");
    let objects = path.join("objects");
    let dot_git = path.join(".git");
    std::fs::symlink_metadata(&head).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
        && std::fs::symlink_metadata(&objects)
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        && std::fs::symlink_metadata(&dot_git).is_err()
}

/// Probes `cwd` as an explicit bare repository using `GIT_DIR=<cwd>` ONLY when `git` explicitly
/// authorizes `cwd` as a bare root (`git.allows_explicit_bare_root(cwd)`). Never grants `GIT_DIR`
/// to arbitrary unverified directories (P0-3).
pub async fn probe_bare_repo(git: &Git, cwd: &Path) -> Result<Option<PathBuf>, GitCommandError> {
    if !git.allows_explicit_bare_root(cwd) || !looks_like_bare_repo_dir(cwd) {
        return Ok(None);
    }
    let out = git
        .run(
            OP,
            cwd,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--is-bare-repository",
                "--git-common-dir",
            ],
            GitOptions {
                allow_non_zero_exit: true,
                env: vec![("LC_ALL".to_owned(), "C".to_owned())],
                ..Default::default()
            },
        )
        .await?;
    if !out.success() || super::git::complete(OP, cwd, &out).is_err() {
        return Ok(None);
    }
    let mut lines = out.stdout.lines().map(str::trim);
    let is_bare = lines.next() == Some("true");
    let common = lines.next().filter(|s| !s.is_empty());
    Ok(is_bare.then(|| common.map(PathBuf::from)).flatten())
}

/// Reads the persisted canonical HTTPS URL recorded on a verified managed bare repository.
pub use git_ops::read_managed_canonical_url;

// ------------------------------------------------------------------ Per-repo concurrency locks

type RepoAsyncMutex = tokio::sync::Mutex<()>;

static REPO_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Weak<RepoAsyncMutex>>>> =
    LazyLock::new(Default::default);

fn repo_async_mutex(key: PathBuf) -> Arc<RepoAsyncMutex> {
    let mut active = REPO_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    active.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = active.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(RepoAsyncMutex::new(()));
    active.insert(key, Arc::downgrade(&lock));
    lock
}

struct RepoLockGuard {
    _async_guard: OwnedMutexGuard<()>,
    _file_lock: Option<std::fs::File>,
}

pub(super) async fn stop_signal(cancel: Option<tokio::sync::watch::Receiver<bool>>) {
    if let Some(mut rx) = cancel
        && rx.wait_for(|stop| *stop).await.is_ok()
    {
        return;
    }
    std::future::pending::<()>().await;
}

fn is_cancelled(cancel: &Option<tokio::sync::watch::Receiver<bool>>) -> bool {
    cancel.as_ref().is_some_and(|rx| *rx.borrow())
}

fn check_disk_space(
    repos_root: &Path,
    url: &HttpsRepoUrl,
    on_line: Option<LineSink<'_>>,
) -> Result<(), ManagedRepoError> {
    let space = disk_space_for(repos_root, url);
    match space.map(super::space::level) {
        Some(SpaceLevel::Critical(detail)) => Err(ManagedRepoError::DiskSpace(format!(
            "Not enough free disk space to bootstrap repository: {detail}. Free up space or run on another machine."
        ))),
        Some(SpaceLevel::Low(detail)) => {
            if let Some(sink) = on_line {
                sink(&format!("Disk space is low: {detail}."));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn disk_space_for(repos_root: &Path, url: &HttpsRepoUrl) -> Option<DiskSpace> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(space) = test_hooks::DISK_SPACE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(url.as_str())
        .copied()
    {
        return Some(space);
    }
    let _ = url;
    super::space::disk_space(repos_root)
}

/// Resolves the actual transport URL for `git fetch` and whether `protocol.file.allow=always` is
/// needed (ONLY in `test` / `test-support` builds when a local test fixture is registered).
fn resolve_fetch_transport(url: &HttpsRepoUrl) -> (String, bool) {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(fixture) = test_hooks::TRANSPORT_OVERRIDES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(url.as_str())
        .cloned()
    {
        return (fixture.to_string_lossy().into_owned(), true);
    }
    (url.as_str().to_owned(), false)
}

/// Ensures the managed bare repository for `url` exists beneath `<data_dir>/repos`, is hardened
/// (`0700`, `core.hooksPath=/dev/null`, explicit `remote.origin.fetch`), and has fetched fresh
/// `refs/remotes/origin/*` refs over connection-time validated HTTPS with descriptor-bound Git.
pub async fn ensure_managed_bare_repo(
    git: &Git,
    data_dir: &Path,
    url: &HttpsRepoUrl,
    on_line: Option<LineSink<'_>>,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<ManagedRepoReady, ManagedRepoError> {
    if is_cancelled(&cancel) {
        return Err(ManagedRepoError::Stopped(
            "Managed repository bootstrap stopped.".into(),
        ));
    }
    let segments = relative_repo_segments(url)?;
    #[cfg(unix)]
    let pinned = unix_pin::pin_parent_dir(data_dir, &segments)?;
    #[cfg(not(unix))]
    let pinned = pin_parent_dir(data_dir, &segments)?;

    let repos_root = managed_repos_root(data_dir);
    ensure_unindexed(&repos_root).await;

    let repo_path = pinned.parent_path.join(&pinned.leaf_name);
    let lock_key = normalize_for_containment(&repo_path).unwrap_or_else(|| repo_path.clone());
    let async_mutex = repo_async_mutex(lock_key);
    let async_guard = match async_mutex.clone().try_lock_owned() {
        Ok(guard) => guard,
        Err(_) => {
            if let Some(sink) = on_line {
                sink("Waiting for another bootstrap on this managed repository.");
            }
            tokio::select! {
                biased;
                () = stop_signal(cancel.clone()) => {
                    return Err(ManagedRepoError::Stopped("Managed repository bootstrap stopped.".into()));
                }
                guard = async_mutex.lock_owned() => guard,
            }
        }
    };
    let lock_name = format!(".{}.lock", pinned.leaf_name);
    let file_lock = acquire_file_lock_cancellable(
        &pinned,
        &lock_name,
        url.as_str(),
        LOCK_WAIT_TIMEOUT,
        cancel.clone(),
    )
    .await?;
    let repo_lock: Arc<RepoLockGuard> = Arc::new(RepoLockGuard {
        _async_guard: async_guard,
        _file_lock: Some(file_lock),
    });

    #[cfg(any(test, feature = "test-support"))]
    test_hooks::maybe_pause_under_lock(url.as_str()).await;

    if is_cancelled(&cancel) {
        return Err(ManagedRepoError::Stopped(
            "Managed repository bootstrap stopped.".into(),
        ));
    }

    // P2-1: enforce disk-space precheck ahead of BOTH refresh and fresh bootstrap paths.
    check_disk_space(&repos_root, url, on_line)?;

    let leaf_exists_as_dir = {
        #[cfg(unix)]
        {
            match unix_pin::stat_leaf_nofollow(&pinned.parent_fd, &pinned.leaf_name)? {
                Some(st) if unix_pin::is_symlink_stat(&st) => {
                    return Err(ManagedRepoError::UnsafePath(
                        "Managed repository target is a symlink (refused).".into(),
                    ));
                }
                Some(st) if !unix_pin::is_dir_stat(&st) => {
                    return Err(ManagedRepoError::UnsafePath(
                        "Managed repository target exists and is not a directory.".into(),
                    ));
                }
                Some(_) => true,
                None => false,
            }
        }
        #[cfg(not(unix))]
        {
            match std::fs::symlink_metadata(&repo_path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(ManagedRepoError::UnsafePath(
                        "Managed repository target is a symlink (refused).".into(),
                    ));
                }
                Ok(meta) if !meta.is_dir() => {
                    return Err(ManagedRepoError::UnsafePath(
                        "Managed repository target exists and is not a directory.".into(),
                    ));
                }
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => {
                    return Err(ManagedRepoError::UnsafePath(format!(
                        "Could not inspect managed repository target: {e}"
                    )));
                }
            }
        }
    };

    let (fetch_url, allow_file_for_test) = resolve_fetch_transport(url);
    let connect_guard = if allow_file_for_test {
        None
    } else {
        Some(HttpsConnectGuard::start(url).await?)
    };
    let net_env = hardened_network_env(connect_guard.as_ref(), allow_file_for_test);

    if leaf_exists_as_dir {
        #[cfg(unix)]
        let (existing_fd, existing_id) = {
            let fd = unix_pin::open_dir_at(&pinned.parent_fd, &pinned.leaf_name).map_err(|e| {
                ManagedRepoError::UnsafePath(format!(
                    "Could not open existing managed repository directory: {e}"
                ))
            })?;
            unix_pin::enforce_dir_mode_0700(&fd)?;
            let id = unix_pin::fstat_id(&fd)?;
            unix_pin::verify_child_identity(&pinned, &pinned.leaf_name, id, &repo_path)?;
            (fd, id)
        };
        let target = PinnedGitTarget {
            git,
            #[cfg(unix)]
            dir_fd: &existing_fd,
            display_path: &repo_path,
            set_git_dir_dot: true,
            hold_until_exit: Some(repo_lock.clone()),
        };
        if probe_pinned_bare_repo(&target).await? {
            verify_existing_repo_identity(&target, url, &fetch_url, allow_file_for_test).await?;
            enforce_bare_repo_config(&target, url, &fetch_url, false).await?;
            if let Some(sink) = on_line {
                sink(&format!("Refreshing managed repository {}.", url.as_str()));
            }
            run_hardened_origin_fetch(&target, &net_env, connect_guard.as_ref(), on_line, cancel)
                .await?;
            let default_branch =
                sync_default_head(&target, url, &net_env, connect_guard.as_ref()).await?;
            #[cfg(unix)]
            unix_pin::verify_child_identity(&pinned, &pinned.leaf_name, existing_id, &repo_path)?;
            return Ok(ManagedRepoReady {
                repo_path,
                default_branch,
                created: false,
            });
        }
        let non_empty = std::fs::read_dir(&repo_path)
            .map_err(|e| {
                ManagedRepoError::UnsafePath(format!(
                    "Could not inspect managed repository folder: {e}"
                ))
            })?
            .next()
            .is_some();
        if non_empty {
            return Err(ManagedRepoError::UnsafePath(format!(
                "Managed repository path {} exists and is not a valid bare repository.",
                repo_path.display()
            )));
        }
    }

    let staging_name = format!(
        ".staging-{}-{}",
        pinned.leaf_name,
        uuid::Uuid::new_v4().simple()
    );
    let staging_path = pinned.parent_path.join(&staging_name);
    #[cfg(unix)]
    let (staging_fd, staging_id, staging_guard) = {
        unix_pin::mkdir_at_0700(&pinned.parent_fd, &staging_name).map_err(|e| {
            ManagedRepoError::UnsafePath(format!("Could not create staging directory: {e}"))
        })?;
        let fd = unix_pin::open_dir_at(&pinned.parent_fd, &staging_name).map_err(|e| {
            ManagedRepoError::UnsafePath(format!("Could not open staging directory: {e}"))
        })?;
        unix_pin::enforce_dir_mode_0700(&fd)?;
        let id = unix_pin::fstat_id(&fd)?;
        let cleanup_parent = pinned
            .parent_fd
            .try_clone()
            .map_err(|e| ManagedRepoError::UnsafePath(format!("Could not clone parent fd: {e}")))?;
        let guard = Arc::new(StagingDirGuard::new_unix(
            cleanup_parent,
            staging_name.clone(),
            id,
        ));
        unix_pin::verify_child_identity(&pinned, &staging_name, id, &staging_path)?;
        (fd, id, guard)
    };
    #[cfg(not(unix))]
    let staging_guard = {
        std::fs::create_dir(&staging_path).map_err(|e| {
            ManagedRepoError::UnsafePath(format!("Could not create staging directory: {e}"))
        })?;
        Arc::new(StagingDirGuard::new_non_unix(staging_path.clone()))
    };
    let staging_lease: Arc<dyn std::any::Any + Send + Sync> =
        Arc::new((repo_lock.clone(), staging_guard.clone()));

    if let Some(sink) = on_line {
        sink(&format!(
            "Bootstrapping managed repository {}.",
            url.as_str()
        ));
    }
    let init_target = PinnedGitTarget {
        git,
        #[cfg(unix)]
        dir_fd: &staging_fd,
        display_path: &staging_path,
        set_git_dir_dot: false,
        hold_until_exit: Some(staging_lease.clone()),
    };
    init_pinned_bare_repo(&init_target).await?;

    let bare_target = PinnedGitTarget {
        git,
        #[cfg(unix)]
        dir_fd: &staging_fd,
        display_path: &staging_path,
        set_git_dir_dot: true,
        hold_until_exit: Some(staging_lease),
    };
    enforce_bare_repo_config(&bare_target, url, &fetch_url, true).await?;
    run_hardened_origin_fetch(
        &bare_target,
        &net_env,
        connect_guard.as_ref(),
        on_line,
        cancel,
    )
    .await?;
    let default_branch =
        sync_default_head(&bare_target, url, &net_env, connect_guard.as_ref()).await?;

    #[cfg(unix)]
    {
        unix_pin::enforce_dir_mode_0700(&staging_fd)?;
        unix_pin::verify_child_identity(&pinned, &staging_name, staging_id, &staging_path)?;
    }

    if leaf_exists_as_dir {
        #[cfg(unix)]
        let _ = unix_pin::unlink_dir_at(&pinned.parent_fd, &pinned.leaf_name);
        #[cfg(not(unix))]
        let _ = std::fs::remove_dir(&repo_path);
    }
    #[cfg(unix)]
    unix_pin::rename_at(&pinned.parent_fd, &staging_name, &pinned.leaf_name).map_err(|e| {
        ManagedRepoError::Fetch(format!("Could not publish managed bare repository: {e}"))
    })?;
    #[cfg(not(unix))]
    std::fs::rename(&staging_path, &repo_path).map_err(|e| {
        ManagedRepoError::Fetch(format!("Could not publish managed bare repository: {e}"))
    })?;
    staging_guard.disarm();
    #[cfg(unix)]
    {
        // P0-4: verify the published leaf holds the exact staged `(dev, ino)` inside `repos_root`.
        unix_pin::verify_child_identity(&pinned, &pinned.leaf_name, staging_id, &repo_path)?;
        unix_pin::fsync_fd(&pinned.parent_fd);
    }

    Ok(ManagedRepoReady {
        repo_path,
        default_branch,
        created: true,
    })
}

/// Maps [`ManagedRepoError`] into [`GitCommandError`] for callers that speak git errors.
pub fn into_git_error(cwd: &Path, err: ManagedRepoError) -> GitCommandError {
    let reason = match &err {
        ManagedRepoError::DiskSpace(_) => GitFailureReason::DiskSpace,
        ManagedRepoError::InvalidInput(_) | ManagedRepoError::UnsafePath(_) => {
            GitFailureReason::InvalidInput
        }
        ManagedRepoError::Stopped(_) | ManagedRepoError::Fetch(_) => GitFailureReason::NonZeroExit,
    };
    GitCommandError::new(OP, cwd, reason, err.to_string())
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::collections::{HashMap, HashSet};
    use std::net::IpAddr;
    use std::path::PathBuf;
    use std::sync::{Arc, LazyLock, Mutex};

    use super::DiskSpace;

    pub struct LockPause {
        pub entered: tokio::sync::Notify,
        pub release: tokio::sync::Notify,
    }

    /// Maps canonical HTTPS repo URL -> local bare fixture path (tests only, zero network).
    pub static TRANSPORT_OVERRIDES: LazyLock<Mutex<HashMap<String, PathBuf>>> =
        LazyLock::new(Default::default);

    /// Maps lowercased hostname -> synthetic resolved IPs for SSRF / DNS-rebinding unit tests.
    pub static DNS_OVERRIDES: LazyLock<Mutex<HashMap<String, Vec<IpAddr>>>> =
        LazyLock::new(Default::default);

    /// Overrides disk space seen for a canonical HTTPS repo URL (tests only).
    pub static DISK_SPACE: LazyLock<Mutex<HashMap<String, DiskSpace>>> =
        LazyLock::new(Default::default);

    /// Optional one-shot pause inside the per-repo lock to deterministically test concurrency.
    pub static LOCK_PAUSES: LazyLock<Mutex<HashMap<String, Arc<LockPause>>>> =
        LazyLock::new(Default::default);

    /// Optional one-shot signal fired when `acquire_file_lock_cancellable` observes `WouldBlock`
    /// on the given canonical URL, enabling deterministic cancellation tests (P2-2).
    pub static LOCK_WAIT_ENTERED: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Notify>>>> =
        LazyLock::new(Default::default);

    /// URL-scoped one-shot failure injection for `sync_default_head` (P2-2: never global).
    pub static FAIL_HEAD_SYNC: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

    pub(super) fn should_fail_head_sync(url: &str) -> bool {
        FAIL_HEAD_SYNC
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(url)
    }

    pub(super) fn notify_lock_wait_entered(url: &str) {
        if let Some(notify) = LOCK_WAIT_ENTERED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(url)
        {
            notify.notify_one();
        }
    }

    pub async fn maybe_pause_under_lock(url: &str) {
        let pause = LOCK_PAUSES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(url);
        if let Some(pause) = pause {
            pause.entered.notify_one();
            pause.release.notified().await;
        }
    }
}
