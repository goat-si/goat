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
            if usage.files.is_multiple_of(512)
                && limits.deadline.is_some_and(|d| Instant::now() >= d)
            {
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
mod tests {
    use super::*;

    fn big() -> Limits {
        Limits {
            max_entries: 1_000_000,
            deadline: None,
        }
    }

    /// Writes `bytes` and flushes them, so APFS has allocated the blocks before a test measures
    /// them (a write still in delayed allocation reports 0 private bytes).
    fn write_synced(path: &Path, bytes: &[u8]) {
        use std::io::Write;
        let mut file = std::fs::File::create(path).unwrap();
        file.write_all(bytes).unwrap();
        file.sync_all().unwrap();
    }

    #[test]
    fn counts_real_bytes_and_never_follows_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("wt");
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        write_synced(&root.join("src/deep/a.bin"), &vec![7u8; 256 * 1024]);
        write_synced(&root.join("b.txt"), b"hello");
        // A link to a large folder outside, and one to a large file: neither may count.
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        write_synced(&outside.join("huge.bin"), &vec![1u8; 4 * 1024 * 1024]);
        std::os::unix::fs::symlink(&outside, root.join("node_modules")).unwrap();
        std::os::unix::fs::symlink(outside.join("huge.bin"), root.join("huge-link")).unwrap();
        // A loop must not hang the walk.
        std::os::unix::fs::symlink(&root, root.join("src/loop")).unwrap();

        let usage = measure(&root, &big()).unwrap();
        assert!(usage.bytes >= 256 * 1024, "{usage:?}");
        assert!(usage.bytes < 4 * 1024 * 1024, "followed a link: {usage:?}");
        // src, deep, a.bin, b.txt, node_modules, huge-link, loop.
        assert_eq!(usage.files, 7, "{usage:?}");
    }

    #[test]
    fn a_hard_linked_file_counts_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        write_synced(&root.join("a.bin"), &vec![3u8; 1024 * 1024]);
        let one = measure(&root, &big()).unwrap();
        assert!(one.bytes >= 1024 * 1024, "{one:?}");
        std::fs::hard_link(root.join("a.bin"), root.join("b.bin")).unwrap();
        let two = measure(&root, &big()).unwrap();
        assert_eq!(two.files, 2, "{two:?}");
        assert!(
            two.bytes >= one.bytes && two.bytes < one.bytes + 512 * 1024,
            "{one:?} {two:?}"
        );
    }

    #[test]
    fn a_link_root_or_a_bound_gives_no_number() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        for i in 0..20 {
            std::fs::write(root.join(format!("f{i}")), b"x").unwrap();
        }
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert_eq!(measure(&link, &big()), Err(Incomplete::NotAFolder));
        assert_eq!(
            measure(&dir.path().join("missing"), &big()),
            Err(Incomplete::NotAFolder)
        );
        let few = Limits {
            max_entries: 5,
            deadline: None,
        };
        assert_eq!(measure(&root, &few), Err(Incomplete::TooManyEntries));
    }

    #[test]
    fn remembered_sizes_are_reused_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a"), vec![0u8; 8192]).unwrap();
        assert_eq!(cached(&root), None);
        let usage = measure_and_remember(&root, &big()).unwrap();
        assert_eq!(cached(&root), Some(usage));
        forget(&root);
        assert_eq!(cached(&root), None);
    }

    #[test]
    fn an_out_of_time_measurement_is_not_rewalked_during_the_cooldown() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        for index in 0..600 {
            std::fs::write(root.join(format!("f{index}")), b"x").unwrap();
        }

        let limits = Limits {
            max_entries: 1_000_000,
            deadline: Some(Instant::now()),
        };
        assert_eq!(
            measure_and_remember(&root, &limits),
            Err(Incomplete::OutOfTime)
        );
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            measure_and_remember(&root, &limits),
            Err(Incomplete::OutOfTime),
            "the cached bound result avoids a second walk"
        );

        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("small"), b"x").unwrap();
        assert!(
            measure_and_remember(&root, &big()).is_ok(),
            "a larger report budget may upgrade the short inventory result"
        );
    }

    #[test]
    fn a_too_many_entries_measurement_is_reused_until_a_larger_limit_is_requested() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        for index in 0..20 {
            std::fs::write(root.join(format!("f{index}")), b"x").unwrap();
        }

        let small = Limits {
            max_entries: 5,
            deadline: None,
        };
        assert_eq!(
            measure_and_remember(&root, &small),
            Err(Incomplete::TooManyEntries)
        );
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            measure_and_remember(&root, &small),
            Err(Incomplete::TooManyEntries),
            "the cached entry bound avoids a second walk"
        );

        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("small"), b"x").unwrap();
        assert!(measure_and_remember(&root, &big()).is_ok());
    }

    #[test]
    fn disk_usage_cpu_spin_harness_reports_repeat_calls_and_thread_cpu() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        for index in 0..600 {
            std::fs::write(root.join(format!("f{index}")), b"x").unwrap();
        }
        let limits = Limits {
            max_entries: 1_000_000,
            deadline: Some(Instant::now()),
        };
        assert_eq!(
            measure_and_remember(&root, &limits),
            Err(Incomplete::OutOfTime)
        );

        let started = {
            let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
            // SAFETY: clock_gettime initializes the supplied timespec on success.
            let result =
                unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, time.as_mut_ptr()) };
            assert_eq!(result, 0);
            let time = unsafe { time.assume_init() };
            Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
        };
        let mut calls = 0;
        for _ in 0..100 {
            assert_eq!(
                measure_and_remember(&root, &limits),
                Err(Incomplete::OutOfTime)
            );
            calls += 1;
        }
        let ended = {
            let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
            // SAFETY: clock_gettime initializes the supplied timespec on success.
            let result =
                unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, time.as_mut_ptr()) };
            assert_eq!(result, 0);
            let time = unsafe { time.assume_init() };
            Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
        };
        println!(
            "disk_usage_harness repeat_calls={calls} thread_cpu_us={}",
            (ended - started).as_micros()
        );
    }
}
