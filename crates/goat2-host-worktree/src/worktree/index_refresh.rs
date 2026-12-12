//! One index refresh for a worktree GOAT has just checked out.
//!
//! Ported from v1 `apps/server/src/vcs/worktreeIndexRefresh.ts` (`refreshNewWorktreeIndex`) and its call
//! in `GitVcsDriverCore.ts:4193` @ `916b5ccc1b2`. Every git the host runs has `GIT_OPTIONAL_LOCKS=0`
//! ([`super::git`]), so a status read never writes back the stat data it checked: a file git still
//! has to compare by content (written in the second the index was written, or with stat data that
//! no longer matches) is hashed again on every read until something writes the index. Right after
//! `git worktree add` that can be every file (a Windows probe: all 401 files, on every read).
//!
//! What it does, as v1: `git update-index -q --refresh --force-write-index` on the new worktree's
//! real index while GOAT still holds the checkout (no thread runs in it yet). When that write fell
//! in the second the checkout wrote the index, the entries stay racily clean, so once that second is
//! over (at most 2 s away) a background pass refreshes a copy whose timestamp is set back to the
//! checkout's second and installs it through git's own `index.lock`, only if the real index is still
//! the one it copied. The pass holds the repository's admin lock ([`super::admin::lock`]), so GOAT's
//! own `git worktree remove` never meets its copy in the worktree's admin folder. A failure is logged
//! and never fails the creation.
//!
//! Accuracy: `update-index --refresh` only records new stat data for an entry whose contents it read
//! and found equal to the index; a changed file keeps its old stat data and stays reported. An entry
//! in the index's own second is compared by content, and one changed in that second is smudged when
//! the index is written (git's racy-git rule), so it is reported on the next read too. Afterwards the
//! index trusts stat data the way any index git refreshed does (the first ordinary `git status` in
//! the worktree writes the same): an equal-size edit that also puts the old mtime back is not seen
//! without hashing, exactly as for every entry `git worktree add` recorded. Only checkouts this
//! host has just made are refreshed.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::git::{Git, GitOptions};

const OP: &str = "worktree.indexRefresh";
/// v1's bound on one refresh (five minutes).
pub const REFRESH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The background pass waits until the checkout's second is over, plus this much.
const SECOND_SLACK_MS: i64 = 50;
/// A checkout second further away than this (a clock that went back) is not waited for.
const MAX_WAIT_MS: i64 = 2_000;
const REFRESH_ARGS: [&str; 4] = ["update-index", "-q", "--refresh", "--force-write-index"];

/// What [`refresh_new_worktree_index`] did.
#[derive(Debug)]
pub enum IndexRefresh {
    /// The real index was refreshed, after the second its checkout was written in.
    Done,
    /// Refreshed within the checkout's second: [`deferred_refresh`] runs once that second is over.
    Deferred(tokio::task::JoinHandle<DeferredOutcome>),
    /// Nothing more to do here: the reason.
    Skipped(String),
}

/// How the background pass ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeferredOutcome {
    /// The refreshed copy replaced the real index.
    Installed,
    /// The real index changed after it was copied (an agent's git wrote it): left as it is.
    IndexChanged,
    /// `index.lock` was held by someone else: left alone.
    Locked,
    Failed(String),
}

/// Refreshes the index of the worktree at `worktree`, which `git worktree add` has just written.
pub async fn refresh_new_worktree_index(git: &Git, worktree: &Path) -> IndexRefresh {
    let index = match index_path(git, worktree).await {
        Ok(index) => index,
        Err(reason) => return IndexRefresh::Skipped(reason),
    };
    let checkout_second = mtime_second(&index);
    if let Err(reason) = refresh(git, worktree, None).await {
        return IndexRefresh::Skipped(reason);
    }
    let (Some(checkout), Some(refreshed)) = (checkout_second, mtime_second(&index)) else {
        return IndexRefresh::Skipped("the index has no readable modification time".into());
    };
    if refreshed > checkout {
        return IndexRefresh::Done;
    }
    let wait_ms = (checkout as i64 + 1) * 1000 + SECOND_SLACK_MS - now_ms();
    if wait_ms >= MAX_WAIT_MS {
        return IndexRefresh::Skipped(format!("the checkout's second is {wait_ms} ms away"));
    }
    if wait_ms <= 0 {
        return match refresh(git, worktree, None).await {
            Ok(()) => IndexRefresh::Done,
            Err(reason) => IndexRefresh::Skipped(reason),
        };
    }
    let (git, worktree) = (git.clone(), worktree.to_path_buf());
    IndexRefresh::Deferred(tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(wait_ms as u64)).await;
        let outcome = deferred_refresh(&git, &worktree, &index, checkout).await;
        if outcome != DeferredOutcome::Installed {
            tracing::debug!(worktree = %worktree.display(), ?outcome, "worktree index refresh not installed");
        }
        outcome
    }))
}

/// The background pass: refreshes a private copy of `index` whose timestamp is `checkout_second` (so
/// git compares every entry of that second by content and smudges a changed one), then installs it
/// with [`install_refreshed_copy`], all under the repository's admin lock (a worktree removed
/// meanwhile ends it before anything is written).
pub async fn deferred_refresh(
    git: &Git,
    worktree: &Path,
    index: &Path,
    checkout_second: u64,
) -> DeferredOutcome {
    let _admin = match super::admin::lock(git, worktree).await {
        Ok(guard) => guard,
        Err(error) => return DeferredOutcome::Failed(format!("admin lock: {error}")),
    };
    let copied = match IndexStamp::read(index) {
        Ok(stamp) => stamp,
        Err(error) => return DeferredOutcome::Failed(format!("index unreadable: {error}")),
    };
    let copy = match PrivateCopy::of(index, checkout_second) {
        Ok(copy) => copy,
        Err(error) => return DeferredOutcome::Failed(format!("index copy failed: {error}")),
    };
    if let Err(reason) = refresh(git, worktree, Some(&copy.path)).await {
        return DeferredOutcome::Failed(reason);
    }
    install_refreshed_copy(index, &copy.path, &copied)
}

/// Takes `index.lock` the way git does (created only if absent), then renames it over `index` when
/// `index` still has the stamp `copied`; otherwise the lock is dropped. A lock that was already
/// there belongs to someone else and is never touched.
pub fn install_refreshed_copy(index: &Path, copy: &Path, copied: &IndexStamp) -> DeferredOutcome {
    let lock = lock_path(index);
    match take_lock(copy, &lock) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return DeferredOutcome::Locked;
        }
        Err(error) => return DeferredOutcome::Failed(format!("index.lock: {error}")),
    }
    // The lock is ours from here: every path below renames or removes it.
    match IndexStamp::read(index) {
        Ok(current) if current == *copied => match std::fs::rename(&lock, index) {
            Ok(()) => DeferredOutcome::Installed,
            Err(error) => {
                let _ = std::fs::remove_file(&lock);
                DeferredOutcome::Failed(format!("index rename: {error}"))
            }
        },
        _ => {
            let _ = std::fs::remove_file(&lock);
            DeferredOutcome::IndexChanged
        }
    }
}

/// Creates `lock` holding the contents of `copy`: a hard link (instant), else an exclusive new file
/// written from the copy (file systems without hard links).
fn take_lock(copy: &Path, lock: &Path) -> io::Result<()> {
    match std::fs::hard_link(copy, lock) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
        Err(_) => {}
    }
    // The source is opened first, so a failure to open it never leaves a lock behind.
    let mut source = File::open(copy)?;
    let mut out = OpenOptions::new().write(true).create_new(true).open(lock)?;
    let written = io::copy(&mut source, &mut out).and_then(|_| out.sync_all());
    if let Err(error) = written {
        drop(out);
        let _ = std::fs::remove_file(lock);
        return Err(error);
    }
    Ok(())
}

fn lock_path(index: &Path) -> PathBuf {
    let mut name = index.as_os_str().to_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

/// What identifies one version of the index file: git replaces it by renaming a new file over it,
/// so any write changes the identity (Unix: device and inode; Windows: creation and write times).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexStamp {
    len: u64,
    modified: Option<SystemTime>,
    identity: (u64, u64),
}

impl IndexStamp {
    pub fn read(path: &Path) -> io::Result<Self> {
        let meta = std::fs::metadata(path)?;
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        };
        #[cfg(windows)]
        let identity = {
            use std::os::windows::fs::MetadataExt;
            (meta.creation_time(), meta.last_write_time())
        };
        #[cfg(not(any(unix, windows)))]
        let identity = (0, 0);
        Ok(Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            identity,
        })
    }
}

/// A uniquely named copy of the index beside it, removed when dropped.
struct PrivateCopy {
    path: PathBuf,
}

impl PrivateCopy {
    fn of(index: &Path, mtime_second: u64) -> io::Result<Self> {
        let mut name = index.as_os_str().to_os_string();
        name.push(format!(".goat2-refresh-{}", uuid::Uuid::new_v4().simple()));
        let copy = Self {
            path: PathBuf::from(name),
        };
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&copy.path)?;
        io::copy(&mut File::open(index)?, &mut out)?;
        out.set_modified(UNIX_EPOCH + Duration::from_secs(mtime_second))?;
        Ok(copy)
    }
}

impl Drop for PrivateCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

async fn index_path(git: &Git, worktree: &Path) -> Result<PathBuf, String> {
    let out = git
        .stdout(OP, worktree, &["rev-parse", "--git-path", "index"])
        .await
        .map_err(|error| format!("index path: {error}"))?;
    if out.is_empty() {
        return Err("index path: git named none".into());
    }
    Ok(worktree.join(out))
}

async fn refresh(git: &Git, worktree: &Path, index_file: Option<&Path>) -> Result<(), String> {
    let env = index_file
        .map(|path| {
            vec![(
                "GIT_INDEX_FILE".to_string(),
                path.to_string_lossy().into_owned(),
            )]
        })
        .unwrap_or_default();
    let out = git
        .run(
            OP,
            worktree,
            &REFRESH_ARGS,
            GitOptions {
                env,
                timeout: Some(REFRESH_TIMEOUT),
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|error| format!("index refresh: {error}"))?;
    // 1: an entry needs a merge; the index is still written (--force-write-index).
    match out.exit_code {
        Some(0 | 1) => Ok(()),
        code => Err(format!(
            "index refresh exited {code:?}: {}",
            out.stderr.trim()
        )),
    }
}

fn mtime_second(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
