//! How many bytes a worktree folder holds on disk (P5-07: the cleanup report's `bytes` /
//! `bytesFreed` and the inventory's `sizeBytes`, null until measured).
//!
//! The walk is bounded (entries and an optional deadline) and safe on any tree a thread left behind:
//! it never follows a symbolic link (or a Windows junction / mount point, which std reports as one),
//! never crosses into another file system (a mount point inside the worktree is skipped whole), and
//! counts a hard-linked file once. A file's bytes are the blocks it occupies; on macOS, the bytes only
//! it owns (APFS `ATTR_CMNEXT_PRIVATESIZE`), so a pnpm or kache clone that shares its blocks with
//! a store counts only what removing it would free, as the contract's `sizeBytes` says. A walk that
//! hits a bound or an unreadable folder answers [Incomplete]: callers show "not measured", never a
//! partial number.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// What a finished walk found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Bytes on disk (allocated blocks; on macOS the blocks only these files own).
    pub bytes: u64,
    /// Entries counted (files, folders and links, the root excluded).
    pub files: u64,
}

/// Why a walk gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incomplete {
    /// The root is missing, a symbolic link, or not a folder.
    NotAFolder,
    /// A folder inside could not be listed.
    Unreadable,
    /// More entries than [Limits::max_entries].
    TooManyEntries,
    /// Past [Limits::deadline].
    OutOfTime,
}

/// Bounds of one walk.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_entries: u64,
    pub deadline: Option<Instant>,
}

impl Limits {
    /// A walk that may take `for_at_most` from now and visit `max_entries` entries.
    pub fn within(max_entries: u64, for_at_most: Duration) -> Self {
        Self {
            max_entries,
            deadline: Some(Instant::now() + for_at_most),
        }
    }
}

/// Measures `root` (blocking; call it from `spawn_blocking`).
pub fn measure(root: &Path, limits: &Limits) -> Result<Usage, Incomplete> {
    #[cfg(test)]
    test_hooks::walked(root);
    let meta = std::fs::symlink_metadata(root).map_err(|_| Incomplete::NotAFolder)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(Incomplete::NotAFolder);
    }
    let device = device_of(&meta);
    let mut seen_links: HashSet<(u64, u64)> = HashSet::new();
    let mut usage = Usage { bytes: 0, files: 0 };
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|_| Incomplete::Unreadable)?;
        for entry in entries {
            let entry = entry.map_err(|_| Incomplete::Unreadable)?;
            usage.files += 1;
            if usage.files > limits.max_entries {
                return Err(Incomplete::TooManyEntries);
            }
            if usage.files.is_multiple_of(512) && past(root, limits.deadline) {
                return Err(Incomplete::OutOfTime);
            }
            // DirEntry::metadata never follows a symbolic link.
            let Ok(meta) = entry.metadata() else {
                return Err(Incomplete::Unreadable);
            };
            if device_of(&meta) != device {
                // Another file system mounted inside the worktree: not part of it.
                continue;
            }
            let path = entry.path();
            if meta.is_dir() && !meta.file_type().is_symlink() && !is_reparse_point(&meta) {
                usage.bytes = usage.bytes.saturating_add(allocated(&meta));
                stack.push(path);
                continue;
            }
            if let Some(key) = link_key(&meta)
                && !seen_links.insert(key)
            {
                continue;
            }
            let bytes = if meta.is_file() {
                private_size(&path).unwrap_or_else(|| allocated(&meta))
            } else {
                allocated(&meta)
            };
            usage.bytes = usage.bytes.saturating_add(bytes);
        }
    }
    Ok(usage)
}

/// Whether a walk of `root` is past `deadline` (never without one).
fn past(root: &Path, deadline: Option<Instant>) -> bool {
    let Some(deadline) = deadline else {
        return false;
    };
    #[cfg(test)]
    if test_hooks::forced_out_of_time(root) {
        return true;
    }
    let _ = root;
    Instant::now() >= deadline
}

/// Test hooks: how many walks of each root started, and roots whose walk is past its deadline at
/// the first check (a tree too large for any budget, without depending on the machine's speed).
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex};

    static WALKS: LazyLock<Mutex<HashMap<PathBuf, u32>>> = LazyLock::new(Default::default);
    static OUT_OF_TIME: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

    pub(crate) fn walks(root: &Path) -> u32 {
        WALKS.lock().unwrap().get(root).copied().unwrap_or(0)
    }

    pub(crate) fn force_out_of_time(root: &Path) {
        OUT_OF_TIME.lock().unwrap().insert(root.to_path_buf());
    }

    pub(super) fn walked(root: &Path) {
        *WALKS.lock().unwrap().entry(root.to_path_buf()).or_default() += 1;
    }

    pub(super) fn forced_out_of_time(root: &Path) -> bool {
        OUT_OF_TIME.lock().unwrap().contains(root)
    }
}

#[cfg(unix)]
fn device_of(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.dev()
}

#[cfg(not(unix))]
fn device_of(_meta: &std::fs::Metadata) -> u64 {
    // Windows: a mount point or junction is a reparse point, which the walk never enters
    // ([is_reparse_point]).
    0
}

/// A Windows reparse point (junction, mount point, symlink): never entered, as std may report a
/// junction as a plain folder.
#[cfg(windows)]
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_meta: &std::fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    if meta.is_file() { meta.len() } else { 0 }
}

/// (device, inode) of a file with more than one name, so it counts once.
#[cfg(unix)]
fn link_key(meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    (meta.nlink() > 1).then(|| (meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn link_key(_meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// The bytes only this file owns (APFS clones share the rest), never through a link; `None` where
/// the volume does not report it.
///
/// A write whose blocks APFS has not allocated yet (delayed allocation, seconds at most) reports 0
/// here with its blocks reserved, the same shape as a clone whose blocks are all shared; no reliable
/// attribute tells the two apart, so such a file counts 0 until its data reaches the disk.
#[cfg(target_os = "macos")]
fn private_size(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    #[repr(C, packed(4))]
    struct Reply {
        length: u32,
        returned: libc::attribute_set_t,
        private_size: libc::off_t,
    }
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: plain C structs of integers; all-zero is a valid value for both.
    let mut request: libc::attrlist = unsafe { std::mem::zeroed() };
    request.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    request.commonattr = libc::ATTR_CMN_RETURNED_ATTRS;
    request.forkattr = libc::ATTR_CMNEXT_PRIVATESIZE;
    let mut reply: Reply = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path, a valid request and a reply buffer of the size passed.
    let rc = unsafe {
        libc::getattrlist(
            c_path.as_ptr(),
            (&mut request as *mut libc::attrlist).cast(),
            (&mut reply as *mut Reply).cast(),
            std::mem::size_of::<Reply>(),
            libc::FSOPT_NOFOLLOW | libc::FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    let returned = reply.returned;
    let length = reply.length;
    if rc != 0
        || (length as usize) < std::mem::size_of::<Reply>()
        || returned.forkattr & libc::ATTR_CMNEXT_PRIVATESIZE == 0
    {
        return None;
    }
    let size = reply.private_size;
    u64::try_from(size).ok()
}

#[cfg(not(target_os = "macos"))]
fn private_size(_path: &Path) -> Option<u64> {
    None
}

/// How long a measured size is reused (the inventory asks often; a cleanup run measures again).
const CACHE_FOR: Duration = Duration::from_secs(10 * 60);
const CACHE_MAX: usize = 4096;

#[derive(Debug, Clone, Copy)]
enum CachedResult {
    Complete(Usage),
    Incomplete {
        reason: Incomplete,
        max_entries: u64,
        budget: Option<Duration>,
    },
}

#[derive(Default)]
struct CacheState {
    entries: HashMap<PathBuf, (Instant, CachedResult)>,
    in_flight: HashSet<PathBuf>,
    invalidated: HashSet<PathBuf>,
}

static CACHE: std::sync::LazyLock<(Mutex<CacheState>, Condvar)> =
    std::sync::LazyLock::new(|| (Mutex::new(CacheState::default()), Condvar::new()));

fn cache_state() -> std::sync::MutexGuard<'static, CacheState> {
    CACHE
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn incomplete_is_sufficient(
    cached: CachedResult,
    limits: &Limits,
    now: Instant,
) -> Option<Incomplete> {
    let CachedResult::Incomplete {
        reason,
        max_entries,
        budget,
    } = cached
    else {
        return None;
    };
    match reason {
        Incomplete::TooManyEntries if limits.max_entries <= max_entries => Some(reason),
        Incomplete::OutOfTime
            if budget.is_some_and(|budget| {
                limits
                    .deadline
                    .is_some_and(|deadline| deadline.saturating_duration_since(now) <= budget)
            }) =>
        {
            Some(reason)
        }
        _ => None,
    }
}

/// A size measured in the last ten minutes, if any.
pub fn cached(root: &Path) -> Option<Usage> {
    let cache = cache_state();
    cache
        .entries
        .get(root)
        .filter(|(at, _)| at.elapsed() < CACHE_FOR)
        .and_then(|(_, result)| match result {
            CachedResult::Complete(usage) => Some(*usage),
            CachedResult::Incomplete { .. } => None,
        })
}

/// [measure], remembering a finished answer for [cached].
pub fn measure_and_remember(root: &Path, limits: &Limits) -> Result<Usage, Incomplete> {
    let mut waited_for_another_walk = false;
    loop {
        let mut cache = cache_state();
        cache.entries.retain(|_, (at, _)| at.elapsed() < CACHE_FOR);
        if let Some((at, result)) = cache.entries.get(root).copied()
            && at.elapsed() < CACHE_FOR
        {
            if waited_for_another_walk && let CachedResult::Complete(usage) = result {
                return if usage.files <= limits.max_entries {
                    Ok(usage)
                } else {
                    Err(Incomplete::TooManyEntries)
                };
            }
            if at.elapsed() < CACHE_FOR
                && let Some(reason) = incomplete_is_sufficient(result, limits, Instant::now())
            {
                return Err(reason);
            }
        }
        if cache.in_flight.insert(root.to_path_buf()) {
            cache.invalidated.remove(root);
            break;
        }

        if let Some(deadline) = limits.deadline {
            let (next_cache, timed_out) = CACHE
                .1
                .wait_timeout(cache, deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache = next_cache;
            drop(cache);
            if timed_out.timed_out() {
                return Err(Incomplete::OutOfTime);
            }
        } else {
            cache = CACHE
                .1
                .wait(cache)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            drop(cache);
        }
        waited_for_another_walk = true;
    }

    let walk_started = Instant::now();
    let result = measure(root, limits);
    let cached_result = match result {
        Ok(usage) => Some(CachedResult::Complete(usage)),
        Err(Incomplete::TooManyEntries) => Some(CachedResult::Incomplete {
            reason: Incomplete::TooManyEntries,
            max_entries: limits.max_entries,
            budget: None,
        }),
        Err(Incomplete::OutOfTime) => Some(CachedResult::Incomplete {
            reason: Incomplete::OutOfTime,
            max_entries: limits.max_entries,
            budget: limits
                .deadline
                .map(|deadline| deadline.saturating_duration_since(walk_started)),
        }),
        Err(Incomplete::NotAFolder | Incomplete::Unreadable) => None,
    };
    let mut cache = cache_state();
    cache.in_flight.remove(root);
    if !cache.invalidated.remove(root)
        && let Some(cached_result) = cached_result
    {
        if cache.entries.len() >= CACHE_MAX {
            cache.entries.retain(|_, (at, _)| at.elapsed() < CACHE_FOR);
            if cache.entries.len() >= CACHE_MAX {
                cache.entries.clear();
            }
        }
        cache
            .entries
            .insert(root.to_path_buf(), (Instant::now(), cached_result));
    }
    CACHE.1.notify_all();
    result
}

/// Forgets `root` (it was removed).
pub fn forget(root: &Path) {
    let mut cache = cache_state();
    cache.entries.remove(root);
    if cache.in_flight.contains(root) {
        cache.invalidated.insert(root.to_path_buf());
    }
}

/// One worktree measured for a cleanup report (a removal or a planned one), off the async runtime:
/// up to a million entries and 15 seconds, remembered for the inventory; `None` when not measured.
pub async fn measure_for_report(root: PathBuf) -> Option<Usage> {
    tokio::task::spawn_blocking(move || {
        measure_and_remember(&root, &Limits::within(1_000_000, Duration::from_secs(15))).ok()
    })
    .await
    .ok()
    .flatten()
}

/// The sizes of `roots` an inventory can show at once: every remembered one, then the others
/// measured one by one until `budget` is spent (a later inventory picks up where this one stopped,
/// and a cleanup run measures with a larger bound). Missing ones were not measured.
pub async fn sizes_within(roots: Vec<PathBuf>, budget: Duration) -> HashMap<PathBuf, Usage> {
    tokio::task::spawn_blocking(move || {
        let deadline = Instant::now() + budget;
        let mut out = HashMap::new();
        let mut unknown = Vec::new();
        for root in roots {
            match cached(&root) {
                Some(usage) => {
                    out.insert(root, usage);
                }
                None => unknown.push(root),
            }
        }
        for root in unknown {
            if Instant::now() >= deadline {
                break;
            }
            let limits = Limits {
                max_entries: 1_000_000,
                deadline: Some(deadline),
            };
            if let Ok(usage) = measure_and_remember(&root, &limits) {
                out.insert(root, usage);
            }
        }
        out
    })
    .await
    .unwrap_or_default()
}

#[cfg(all(test, unix))]
#[path = "disk_usage_tests.rs"]
mod tests;
