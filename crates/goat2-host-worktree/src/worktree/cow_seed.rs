//! Whole-working-tree Copy-on-Write (CoW) template seeding for fresh git worktrees.
//!
//! Clean-room acceleration for `git worktree add` on large non-sparse repositories:
//! - macOS (APFS): `clonefile(..., CLONE_NOFOLLOW)` per top-level entry (pure clean templates)
//!   or per tracked file (clean templates that contain ignored build/env dirs).
//! - Linux (Btrfs / XFS / compatible): `FICLONE` ioctl (`0x4004_9409`) with `O_NOFOLLOW | O_EXCL`.
//! - Unsupported filesystems (`EOPNOTSUPP` / `ENOTSUP` / `EXDEV` / `EINVAL` / `ENOSYS`),
//!   non-Unix platforms, sparse checkouts, dirty templates, submodules, bare repos, commit
//!   mismatches, custom `post-checkout` hooks, or lock contention transparently fall back to
//!   standard git checkout with zero corruption risk.
//!
//! Integrity & TOCTOU safety:
//! 1. Holds a non-blocking advisory lock (`flock(LOCK_SH | LOCK_NB)`) on
//!    `<git_common_dir>/goat2-cow-template.lock` across eligibility check, seeding, and
//!    post-seed template re-verification.
//! 2. Verifies the seeded worktree itself with `git read-tree HEAD`,
//!    `git update-index -q --refresh` (exit 0), and an empty
//!    `git status --porcelain=v1 --untracked-files=all --ignored=matching`.
//! 3. On any failure or race, purges every entry in the new worktree except `.git` and runs
//!    `git checkout --force HEAD` so no partial or leaked file can ever remain.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::blocking::{self, Hold, Stop};
use super::git::{Git, GitCommandError, GitOptions, LineSink, WORKTREE_ADD_STALL};

const OP: &str = "worktree.cow_seed";
#[cfg(unix)]
const TEMPLATE_LOCK_FILE: &str = "goat2-cow-template.lock";

/// Checkout options forwarded into fallback `git checkout --force HEAD` so non-CoW filesystems
/// and rollback paths preserve `create.rs`'s exact `checkout.workers`, env, stall budget, and log.
pub struct CowFallbackCheckoutConfig<'a> {
    pub workers: &'a str,
    pub env: &'a [(String, String)],
    pub on_line: Option<LineSink<'a>>,
    /// What keeps others out of the new worktree; the clone and the purge hold it until they end.
    pub hold: Option<Hold>,
}

impl Default for CowFallbackCheckoutConfig<'_> {
    fn default() -> Self {
        Self {
            workers: "0",
            env: &[],
            on_line: None,
            hold: None,
        }
    }
}

/// Linux `<linux/fs.h>` `_IOW(0x94, 9, int)` ioctl number for reflink cloning.
#[cfg(target_os = "linux")]
const FICLONE: libc::c_ulong = 0x4004_9409;

/// Why CoW template seeding bypassed or fell back to standard git checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CowFallbackReason {
    UnsupportedPlatform,
    UnsupportedFilesystem,
    BareRepository,
    SparseCheckout,
    HasSubmodules,
    PostCheckoutHook,
    CommitMismatch,
    DirtyTemplate,
    TemplateLocked,
    ToctouTemplateChanged,
    IntegrityCheckFailed,
    CloneIoError,
}

/// Outcome of attempting CoW template seeding on a fresh worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CowSeedOutcome {
    /// Whole working tree seeded via CoW and verified clean against `HEAD`.
    Seeded { cloned_entries: usize },
    /// Transparently fell back to standard git checkout.
    Fallback(CowFallbackReason),
}

/// Classification of a clean template working tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateCleanliness {
    /// Zero dirty, untracked, or ignored files — safe for top-level directory `clonefile`.
    PureClean,
    /// Zero dirty or untracked files, but ignored files exist (`target/`, `node_modules/`, `.env`)
    /// — must seed strictly tracked paths from `git ls-files -z`.
    CleanWithIgnored,
}

/// Errors returned by a [`CowCloner`] implementation.
#[derive(Debug)]
pub enum CowCloneError {
    UnsupportedFilesystem,
    Io(std::io::Error),
}

/// Platform copy-on-write cloning seam (injectable in unit tests so CoW success and fallback
/// paths are both deterministically exercised regardless of the test host's filesystem).
pub trait CowCloner: Send + Sync {
    /// Clones a single regular file at `src` into a new path `dst` (which must not exist).
    fn clone_file(&self, src: &Path, dst: &Path) -> Result<(), CowCloneError>;

    /// Clones a clean directory entry `src` (never `.git`) into a new path `dst`.
    /// On macOS APFS this performs an O(1) `clonefile` subtree clone; on Linux it walks the
    /// directory tree cloning regular files via `FICLONE` and recreating symlinks/dirs, and ends at
    /// the next file once `stop` is set.
    fn clone_dir_entry(&self, src: &Path, dst: &Path, stop: &Stop) -> Result<usize, CowCloneError> {
        clone_dir_walk(self, src, dst, stop)
    }
}

/// Production OS copy-on-write cloner (APFS `clonefile` on macOS, `FICLONE` on Linux).
#[derive(Debug, Default, Clone, Copy)]
pub struct OsCowCloner;

impl CowCloner for OsCowCloner {
    fn clone_file(&self, src: &Path, dst: &Path) -> Result<(), CowCloneError> {
        os_clone_file(src, dst)
    }

    fn clone_dir_entry(&self, src: &Path, dst: &Path, stop: &Stop) -> Result<usize, CowCloneError> {
        #[cfg(target_os = "macos")]
        {
            let _ = stop;
            os_macos_clonefile(src, dst)?;
            Ok(1)
        }
        #[cfg(not(target_os = "macos"))]
        {
            clone_dir_walk(self, src, dst, stop)
        }
    }
}

#[cfg(target_os = "macos")]
fn is_unsupported_cow_errno(raw: Option<i32>) -> bool {
    matches!(
        raw,
        Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EXDEV | libc::EINVAL | libc::ENOSYS)
    )
}

/// macOS `<sys/clonefile.h>` flag: do not follow a symlink at `src` or `dst`.
#[cfg(target_os = "macos")]
const CLONE_NOFOLLOW: u32 = 0x0001;

#[cfg(target_os = "macos")]
fn os_macos_clonefile(src: &Path, dst: &Path) -> Result<(), CowCloneError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let src_c = CString::new(src.as_os_str().as_bytes())
        .map_err(|e| CowCloneError::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, e)))?;
    let dst_c = CString::new(dst.as_os_str().as_bytes())
        .map_err(|e| CowCloneError::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, e)))?;
    // SAFETY: both paths are valid NUL-terminated C strings; CLONE_NOFOLLOW prevents symlink follow.
    let rc = unsafe { libc::clonefile(src_c.as_ptr(), dst_c.as_ptr(), CLONE_NOFOLLOW) };
    if rc == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    if is_unsupported_cow_errno(err.raw_os_error()) {
        Err(CowCloneError::UnsupportedFilesystem)
    } else {
        Err(CowCloneError::Io(err))
    }
}

#[cfg(target_os = "macos")]
fn os_clone_file(src: &Path, dst: &Path) -> Result<(), CowCloneError> {
    os_macos_clonefile(src, dst)
}

#[cfg(target_os = "linux")]
fn os_clone_file(src: &Path, dst: &Path) -> Result<(), CowCloneError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let src_c = CString::new(src.as_os_str().as_bytes())
        .map_err(|e| CowCloneError::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, e)))?;
    let dst_c = CString::new(dst.as_os_str().as_bytes())
        .map_err(|e| CowCloneError::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, e)))?;

    // SAFETY: valid NUL-terminated path with O_NOFOLLOW | O_CLOEXEC.
    let src_raw = unsafe {
        libc::open(
            src_c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if src_raw < 0 {
        return Err(CowCloneError::Io(std::io::Error::last_os_error()));
    }
    // SAFETY: `src_raw` is a fresh open descriptor owned by this scope.
    let src_fd = unsafe { OwnedFd::from_raw_fd(src_raw) };

    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid open fd and mutable stat buffer.
    if unsafe { libc::fstat(src_fd.as_raw_fd(), &mut st) } != 0 {
        return Err(CowCloneError::Io(std::io::Error::last_os_error()));
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(CowCloneError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "CoW source is not a regular file",
        )));
    }
    let mode = (st.st_mode & 0o777) as libc::mode_t;

    // SAFETY: valid NUL-terminated path, O_CREAT | O_EXCL | O_NOFOLLOW never replaces existing files.
    let dst_raw = unsafe {
        libc::open(
            dst_c.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if dst_raw < 0 {
        return Err(CowCloneError::Io(std::io::Error::last_os_error()));
    }
    // SAFETY: `dst_raw` is a fresh open descriptor owned by this scope.
    let dst_fd = unsafe { OwnedFd::from_raw_fd(dst_raw) };

    // SAFETY: standard Linux FICLONE ioctl taking source fd as integer argument.
    let rc = unsafe { libc::ioctl(dst_fd.as_raw_fd(), FICLONE as _, src_fd.as_raw_fd()) };
    if rc == 0 {
        // Ensure exact mode bits (ignoring process umask).
        // SAFETY: valid open fd.
        let _ = unsafe { libc::fchmod(dst_fd.as_raw_fd(), mode) };
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    drop(dst_fd);
    let _ = fs::remove_file(dst);
    if matches!(
        err.raw_os_error(),
        Some(libc::EOPNOTSUPP | libc::EXDEV | libc::EINVAL | libc::ENOSYS | libc::EBADF)
    ) {
        Err(CowCloneError::UnsupportedFilesystem)
    } else {
        Err(CowCloneError::Io(err))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn os_clone_file(_src: &Path, _dst: &Path) -> Result<(), CowCloneError> {
    Err(CowCloneError::UnsupportedFilesystem)
}

fn clone_symlink(src: &Path, dst: &Path) -> Result<(), CowCloneError> {
    let target = fs::read_link(src).map_err(CowCloneError::Io)?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, dst).map_err(CowCloneError::Io)
    }
    #[cfg(not(unix))]
    {
        let _ = (target, dst);
        Err(CowCloneError::UnsupportedFilesystem)
    }
}

fn clone_dir_walk<C: CowCloner + ?Sized>(
    cloner: &C,
    src_dir: &Path,
    dst_dir: &Path,
    stop: &Stop,
) -> Result<usize, CowCloneError> {
    #[cfg(unix)]
    let meta = fs::symlink_metadata(src_dir).map_err(CowCloneError::Io)?;
    #[cfg(not(unix))]
    let _ = fs::symlink_metadata(src_dir).map_err(CowCloneError::Io)?;
    fs::create_dir(dst_dir).map_err(CowCloneError::Io)?;
    let mut count = 0usize;
    let entries = fs::read_dir(src_dir).map_err(CowCloneError::Io)?;
    for entry in entries {
        let entry = entry.map_err(CowCloneError::Io)?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        stop.check().map_err(CowCloneError::Io)?;
        let child_src = entry.path();
        let child_dst = dst_dir.join(&name);
        let child_meta = fs::symlink_metadata(&child_src).map_err(CowCloneError::Io)?;
        if child_meta.file_type().is_symlink() {
            clone_symlink(&child_src, &child_dst)?;
            count += 1;
        } else if child_meta.file_type().is_dir() {
            count += clone_dir_walk(cloner, &child_src, &child_dst, stop)?;
        } else if child_meta.file_type().is_file() {
            cloner.clone_file(&child_src, &child_dst)?;
            count += 1;
        }
    }
    // Apply final directory permissions AFTER populating children so read-only (0o555)
    // directories never fail child creation with EACCES.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(
            dst_dir,
            fs::Permissions::from_mode(meta.permissions().mode() & 0o777),
        );
    }
    Ok(count)
}

/// Advisory lock guard held across template eligibility inspection, CoW seeding, and TOCTOU
/// re-verification. Released automatically on drop.
pub struct TemplateLockGuard {
    #[cfg(unix)]
    _file: fs::File,
}

impl std::fmt::Debug for TemplateLockGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TemplateLockGuard").finish()
    }
}

#[cfg(unix)]
fn try_flock(git_common_dir: &Path, exclusive: bool) -> Option<TemplateLockGuard> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    let lock_path = git_common_dir.join(TEMPLATE_LOCK_FILE);
    let file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(lock_path)
        .ok()?;
    let flags = if exclusive {
        libc::LOCK_EX | libc::LOCK_NB
    } else {
        libc::LOCK_SH | libc::LOCK_NB
    };
    // SAFETY: valid open descriptor with standard flock flags.
    let rc = unsafe { libc::flock(file.as_raw_fd(), flags) };
    if rc == 0 {
        Some(TemplateLockGuard { _file: file })
    } else {
        None
    }
}

/// Acquires a non-blocking shared template lock (`LOCK_SH | LOCK_NB`), returning `None` if an
/// exclusive writer holds the template lock.
pub fn try_acquire_shared_template_lock(git_common_dir: &Path) -> Option<TemplateLockGuard> {
    #[cfg(unix)]
    {
        try_flock(git_common_dir, false)
    }
    #[cfg(not(unix))]
    {
        let _ = git_common_dir;
        None
    }
}

/// Acquires a non-blocking exclusive template lock (`LOCK_EX | LOCK_NB`) so writers or tests can
/// fence CoW seeding cleanly.
pub fn try_acquire_exclusive_template_lock(git_common_dir: &Path) -> Option<TemplateLockGuard> {
    #[cfg(unix)]
    {
        try_flock(git_common_dir, true)
    }
    #[cfg(not(unix))]
    {
        let _ = git_common_dir;
        None
    }
}

/// Verified, lock-held CoW template seeding plan ready to seed a `--no-checkout` worktree.
#[derive(Debug)]
pub struct CowSeedPlan {
    pub template_root: PathBuf,
    pub target_commit: String,
    pub cleanliness: TemplateCleanliness,
    /// Shared with the clone step, which can outlive a dropped caller by one file.
    lock: Arc<TemplateLockGuard>,
}

/// Inspects `template_root` against `start_ref`, acquires the advisory template lock, and returns
/// either a ready [`CowSeedPlan`] or the exact [`CowFallbackReason`].
pub async fn plan_cow_seed(
    git: &Git,
    template_cwd: &Path,
    start_ref: &str,
    is_managed_bare: bool,
    has_post_checkout_hook: bool,
) -> Result<CowSeedPlan, CowFallbackReason> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return Err(CowFallbackReason::UnsupportedPlatform);
    }
    if is_managed_bare {
        return Err(CowFallbackReason::BareRepository);
    }
    if has_post_checkout_hook {
        return Err(CowFallbackReason::PostCheckoutHook);
    }

    let bare = git
        .lenient(OP, template_cwd, &["rev-parse", "--is-bare-repository"])
        .await
        .map_err(|_| CowFallbackReason::BareRepository)?;
    if bare.trim() != "false" {
        return Err(CowFallbackReason::BareRepository);
    }

    // Always resolve the repository top-level directory so subdirectory `cwd` invocations never
    // miss root `.gitmodules` / relative `core.hooksPath` or seed a subdirectory as worktree root.
    let toplevel_raw = git
        .lenient(OP, template_cwd, &["rev-parse", "--show-toplevel"])
        .await
        .map_err(|_| CowFallbackReason::BareRepository)?;
    let toplevel_trimmed = toplevel_raw.trim();
    if toplevel_trimmed.is_empty() {
        return Err(CowFallbackReason::BareRepository);
    }
    let template_root = PathBuf::from(toplevel_trimmed);

    if template_root.join(".gitmodules").exists() {
        return Err(CowFallbackReason::HasSubmodules);
    }

    let common_raw = git
        .lenient(OP, &template_root, &["rev-parse", "--git-common-dir"])
        .await
        .map_err(|_| CowFallbackReason::BareRepository)?;
    let common_dir = resolve_git_path(&template_root, common_raw.trim());
    let Some(lock) = try_acquire_shared_template_lock(&common_dir) else {
        return Err(CowFallbackReason::TemplateLocked);
    };

    let git_dir_raw = git
        .lenient(OP, &template_root, &["rev-parse", "--git-dir"])
        .await
        .map_err(|_| CowFallbackReason::BareRepository)?;
    let git_dir = resolve_git_path(&template_root, git_dir_raw.trim());

    if has_repo_post_checkout_hook(git, &template_root, &common_dir).await {
        return Err(CowFallbackReason::PostCheckoutHook);
    }

    if is_sparse_checkout(git, &template_root, &git_dir, &common_dir).await {
        return Err(CowFallbackReason::SparseCheckout);
    }

    let head_commit = git
        .lenient(
            OP,
            &template_root,
            &["rev-parse", "--verify", "HEAD^{commit}"],
        )
        .await
        .map_err(|_| CowFallbackReason::CommitMismatch)?;
    let target_spec = format!("{start_ref}^{{commit}}");
    let target_commit = git
        .lenient(OP, &template_root, &["rev-parse", "--verify", &target_spec])
        .await
        .map_err(|_| CowFallbackReason::CommitMismatch)?;
    let head_commit = head_commit.trim();
    let target_commit = target_commit.trim();
    if head_commit.is_empty() || head_commit != target_commit {
        return Err(CowFallbackReason::CommitMismatch);
    }

    let cleanliness = classify_template_cleanliness(git, &template_root).await?;
    Ok(CowSeedPlan {
        template_root,
        target_commit: target_commit.to_owned(),
        cleanliness,
        lock: Arc::new(lock),
    })
}

fn resolve_git_path(base: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

async fn has_repo_post_checkout_hook(git: &Git, template_root: &Path, common_dir: &Path) -> bool {
    let hooks_dir = match git
        .run(
            OP,
            template_root,
            &["config", "--path", "--get", "core.hooksPath"],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) if out.exit_code == Some(0) && !out.stdout.trim().is_empty() => {
            resolve_git_path(template_root, out.stdout.trim())
        }
        _ => common_dir.join("hooks"),
    };
    hooks_dir.join("post-checkout").exists()
}

async fn is_sparse_checkout(
    git: &Git,
    template_root: &Path,
    git_dir: &Path,
    common_dir: &Path,
) -> bool {
    if git_dir.join("info/sparse-checkout").exists()
        || common_dir.join("info/sparse-checkout").exists()
    {
        return true;
    }
    let configured = git
        .run(
            OP,
            template_root,
            &["config", "--bool", "--get", "core.sparseCheckout"],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await;
    matches!(configured, Ok(out) if out.exit_code == Some(0) && out.stdout.trim() == "true")
}

async fn classify_template_cleanliness(
    git: &Git,
    template_root: &Path,
) -> Result<TemplateCleanliness, CowFallbackReason> {
    let out = git
        .run(
            OP,
            template_root,
            &[
                "status",
                "--porcelain=v1",
                "--untracked-files=normal",
                "--ignored=matching",
            ],
            GitOptions::default(),
        )
        .await
        .map_err(|_| CowFallbackReason::DirtyTemplate)?;
    let mut saw_ignored = false;
    for line in out.stdout.lines() {
        if line.is_empty() {
            continue;
        }
        if line.starts_with("!! ") {
            saw_ignored = true;
        } else {
            return Err(CowFallbackReason::DirtyTemplate);
        }
    }
    Ok(if saw_ignored {
        TemplateCleanliness::CleanWithIgnored
    } else {
        TemplateCleanliness::PureClean
    })
}

fn is_safe_relative_tracked_path(rel: &Path) -> bool {
    let mut has_component = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                if seg == ".git" {
                    return false;
                }
                has_component = true;
            }
            _ => return false,
        }
    }
    has_component
}

fn seed_pure_clean<C: CowCloner + ?Sized>(
    template_root: &Path,
    worktree: &Path,
    cloner: &C,
    stop: &Stop,
) -> Result<usize, CowCloneError> {
    let mut count = 0usize;
    let entries = fs::read_dir(template_root).map_err(CowCloneError::Io)?;
    for entry in entries {
        let entry = entry.map_err(CowCloneError::Io)?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        stop.check().map_err(CowCloneError::Io)?;
        let src = entry.path();
        let dst = worktree.join(&name);
        let meta = fs::symlink_metadata(&src).map_err(CowCloneError::Io)?;
        if meta.file_type().is_symlink() {
            clone_symlink(&src, &dst)?;
            count += 1;
        } else if meta.file_type().is_dir() {
            count += cloner.clone_dir_entry(&src, &dst, stop)?;
        } else if meta.file_type().is_file() {
            cloner.clone_file(&src, &dst)?;
            count += 1;
        }
    }
    Ok(count)
}

/// The tracked paths of the template (`git ls-files -z`).
async fn tracked_paths(git: &Git, template_root: &Path) -> Result<String, CowCloneError> {
    let out = git
        .run(
            OP,
            template_root,
            &["ls-files", "-z"],
            GitOptions {
                stall: Some(WORKTREE_ADD_STALL),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| CowCloneError::Io(std::io::Error::other(e.detail)))?;
    if out.stdout_truncated || out.stdout_unfinished {
        return Err(CowCloneError::Io(std::io::Error::other(
            "git ls-files output was truncated; falling back to standard checkout",
        )));
    }
    Ok(out.stdout)
}

fn seed_tracked_only<C: CowCloner + ?Sized>(
    listing: &str,
    template_root: &Path,
    worktree: &Path,
    cloner: &C,
    stop: &Stop,
) -> Result<usize, CowCloneError> {
    let mut count = 0usize;
    for raw in listing.split('\0').filter(|s| !s.is_empty()) {
        stop.check().map_err(CowCloneError::Io)?;
        let rel = Path::new(raw);
        if !is_safe_relative_tracked_path(rel) {
            return Err(CowCloneError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "unsafe tracked path",
            )));
        }
        let src = template_root.join(rel);
        let dst = worktree.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(CowCloneError::Io)?;
        }
        let meta = fs::symlink_metadata(&src).map_err(CowCloneError::Io)?;
        if meta.file_type().is_symlink() {
            clone_symlink(&src, &dst)?;
            count += 1;
        } else if meta.file_type().is_file() {
            cloner.clone_file(&src, &dst)?;
            count += 1;
        }
    }
    Ok(count)
}

/// Recursively adds owner `rwx` bits (`0o700`) to directories (never following symlinks) so
/// `fs::remove_dir_all` can purge cloned read-only (`0o555`) directories cleanly during rollback.
#[cfg(unix)]
fn make_dir_tree_removable(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() {
        return Ok(());
    }
    let mode = meta.permissions().mode() & 0o777;
    if (mode & 0o700) != 0o700 {
        fs::set_permissions(dir, fs::Permissions::from_mode(mode | 0o700))?;
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if fs::symlink_metadata(&path)?.file_type().is_dir() {
            make_dir_tree_removable(&path)?;
        }
    }
    Ok(())
}

/// Removes every file, symlink, and directory inside `worktree` EXCEPT `.git` so a fallback
/// `git checkout --force HEAD` starts from a guaranteed clean slate with zero leaked files.
pub fn purge_worktree_except_git(worktree: &Path) -> std::io::Result<()> {
    purge_until(worktree, &Stop::default())
}

fn purge_until(worktree: &Path, stop: &Stop) -> std::io::Result<()> {
    #[cfg(test)]
    blocking::step_probe::hit("purge", worktree);
    for entry in fs::read_dir(worktree)? {
        stop.check()?;
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_dir() {
            #[cfg(unix)]
            make_dir_tree_removable(&path)?;
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

async fn fallback_checkout(
    git: &Git,
    worktree: &Path,
    reason: CowFallbackReason,
    fallback_cfg: CowFallbackCheckoutConfig<'_>,
) -> Result<CowSeedOutcome, GitCommandError> {
    let purged = {
        let (worktree, hold) = (worktree.to_path_buf(), fallback_cfg.hold.clone());
        blocking::bulk(move |stop| {
            let _hold = hold;
            purge_until(&worktree, stop)
        })
        .await
    };
    if let Err(err) = purged.and_then(std::convert::identity) {
        return Err(GitCommandError::new(
            OP,
            worktree,
            super::git::GitFailureReason::Spawn,
            format!("CoW fallback purge failed: {err}"),
        ));
    }
    let workers_arg = format!("checkout.workers={}", fallback_cfg.workers);
    git.run(
        OP,
        worktree,
        &["-c", &workers_arg, "checkout", "--force", "HEAD"],
        GitOptions {
            env: fallback_cfg.env.to_vec(),
            stall: Some(WORKTREE_ADD_STALL),
            on_line: fallback_cfg.on_line,
            fallback_detail: Some("git checkout --force HEAD fallback failed"),
            ..Default::default()
        },
    )
    .await?;
    Ok(CowSeedOutcome::Fallback(reason))
}

/// Clones the template into `worktree` on the blocking pool. The step holds the template lock until it ends.
async fn clone_template<C: CowCloner + ?Sized + 'static>(
    git: &Git,
    plan: &CowSeedPlan,
    worktree: &Path,
    cloner: Arc<C>,
    hold: Option<Hold>,
) -> Result<usize, CowCloneError> {
    let listing = match plan.cleanliness {
        TemplateCleanliness::PureClean => None,
        TemplateCleanliness::CleanWithIgnored => {
            Some(tracked_paths(git, &plan.template_root).await?)
        }
    };
    let template_root = plan.template_root.clone();
    let worktree = worktree.to_path_buf();
    let lock = Arc::clone(&plan.lock);
    blocking::bulk(move |stop| {
        let (_lock, _hold) = (lock, hold);
        match listing {
            None => seed_pure_clean(&template_root, &worktree, &*cloner, stop),
            Some(listing) => seed_tracked_only(&listing, &template_root, &worktree, &*cloner, stop),
        }
    })
    .await
    .map_err(CowCloneError::Io)?
}

/// Seeds a freshly created `--no-checkout` worktree using `cloner`, re-verifies the locked
/// template for TOCTOU stability, populates & refreshes the new worktree's index, and verifies
/// zero status drift. Any error, unsupported filesystem, or TOCTOU mismatch transparently purges
/// non-`.git` files and runs `git checkout --force HEAD` with `fallback_cfg`.
pub async fn execute_cow_seed_or_fallback<C: CowCloner + ?Sized + 'static>(
    git: &Git,
    plan: &CowSeedPlan,
    worktree: &Path,
    cloner: Arc<C>,
    fallback_cfg: CowFallbackCheckoutConfig<'_>,
) -> Result<CowSeedOutcome, GitCommandError> {
    let cloned_entries =
        match clone_template(git, plan, worktree, cloner, fallback_cfg.hold.clone()).await {
            Ok(n) => n,
            Err(CowCloneError::UnsupportedFilesystem) => {
                return fallback_checkout(
                    git,
                    worktree,
                    CowFallbackReason::UnsupportedFilesystem,
                    fallback_cfg,
                )
                .await;
            }
            Err(CowCloneError::Io(_)) => {
                return fallback_checkout(
                    git,
                    worktree,
                    CowFallbackReason::CloneIoError,
                    fallback_cfg,
                )
                .await;
            }
        };

    // TOCTOU re-check while holding `plan.lock`: verify template HEAD and cleanliness never moved.
    let head_now = git
        .lenient(
            OP,
            &plan.template_root,
            &["rev-parse", "--verify", "HEAD^{commit}"],
        )
        .await
        .unwrap_or_default();
    let still_clean = matches!(
        classify_template_cleanliness(git, &plan.template_root).await,
        Ok(c) if c == plan.cleanliness
    );
    if head_now.trim() != plan.target_commit || !still_clean {
        return fallback_checkout(
            git,
            worktree,
            CowFallbackReason::ToctouTemplateChanged,
            fallback_cfg,
        )
        .await;
    }

    // Build index for the seeded worktree and verify every file matches HEAD with zero extras.
    if git
        .run(
            OP,
            worktree,
            &["read-tree", "HEAD"],
            GitOptions {
                stall: Some(WORKTREE_ADD_STALL),
                ..Default::default()
            },
        )
        .await
        .is_err()
    {
        return fallback_checkout(
            git,
            worktree,
            CowFallbackReason::IntegrityCheckFailed,
            fallback_cfg,
        )
        .await;
    }
    let refresh = git
        .run(
            OP,
            worktree,
            &["update-index", "-q", "--refresh"],
            GitOptions {
                allow_non_zero_exit: true,
                stall: Some(WORKTREE_ADD_STALL),
                ..Default::default()
            },
        )
        .await;
    if !matches!(refresh, Ok(out) if out.exit_code == Some(0)) {
        return fallback_checkout(
            git,
            worktree,
            CowFallbackReason::IntegrityCheckFailed,
            fallback_cfg,
        )
        .await;
    }
    let status = git
        .run(
            OP,
            worktree,
            &[
                "status",
                "--porcelain=v1",
                "--untracked-files=all",
                "--ignored=matching",
            ],
            GitOptions {
                stall: Some(WORKTREE_ADD_STALL),
                ..Default::default()
            },
        )
        .await;
    if !matches!(status, Ok(out) if out.stdout.trim().is_empty()) {
        return fallback_checkout(
            git,
            worktree,
            CowFallbackReason::IntegrityCheckFailed,
            fallback_cfg,
        )
        .await;
    }

    Ok(CowSeedOutcome::Seeded { cloned_entries })
}
