//! How many bytes a worktree folder holds on disk (P5-07: the cleanup report's `bytes` /
//! `bytesFreed` and the inventory's `sizeBytes`, null until measured).
//!
//! The walk is bounded (entries and an optional deadline) and safe on any tree a thread left behind:
//! it never follows a symbolic link (or a Windows junction / mount point, which std reports as one),
//! never crosses into another file system (a mount point inside the worktree is skipped whole), and
//! counts a hard-linked file once, and only when every name of it is in the tree: a file a package store
//! or a compiler cache also has stays on disk when the tree goes. A file's bytes are the blocks it occupies; on macOS, the bytes only
//! it owns (APFS `ATTR_CMNEXT_PRIVATESIZE`), so a pnpm or kache clone that shares its blocks with
//! a store counts only what removing it would free, as the contract's `sizeBytes` says. A walk that
//! hits a bound or an unreadable folder answers [Incomplete]: callers show "not measured", never a
//! partial number.
//!
//! P0-1 (a host thread spent 80% of its samples walking pnpm worktrees): on macOS one
//! `getattrlistbulk` call reads a batch of a folder's entries (`disk_usage_macos.rs`) and the walk
//! runs at background QoS; a walk that gave no answer is remembered for [CACHE_FOR] whatever the
//! next caller's bounds, so no inventory restarts it; and every walk logs one line with its caller,
//! entries, time and result.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[cfg(target_os = "macos")]
#[path = "disk_usage_macos.rs"]
mod macos;

/// What a finished walk found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Bytes removing the tree frees (allocated blocks of files that have no name outside it; on macOS
    /// the blocks only these files own).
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

impl Incomplete {
    fn tag(self) -> &'static str {
        match self {
            Self::NotAFolder => "not_a_folder",
            Self::Unreadable => "unreadable",
            Self::TooManyEntries => "too_many_entries",
            Self::OutOfTime => "out_of_time",
        }
    }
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

/// One walk's answer and the entries it visited on the way.
struct Walk {
    result: Result<Usage, Incomplete>,
    entries: u64,
}

/// Measures `root` (blocking; call it from `spawn_blocking`) without the cache; `caller` names the
/// walk in the log.
pub fn measure(root: &Path, limits: &Limits, caller: &'static str) -> Result<Usage, Incomplete> {
    let started = Instant::now();
    let walk = walk(root, limits);
    log_walk(root, caller, walk.entries, started, walk.result, false);
    walk.result
}

fn walk(root: &Path, limits: &Limits) -> Walk {
    #[cfg(test)]
    test_hooks::walked(root);
    let meta = match std::fs::symlink_metadata(root) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() => meta,
        _ => {
            return Walk {
                result: Err(Incomplete::NotAFolder),
                entries: 0,
            };
        }
    };
    let _background = qos::Background::enter();
    #[cfg(target_os = "macos")]
    if let Some(walk) = macos::walk(root, device_of(&meta), limits) {
        return walk;
    }
    portable_walk(root, device_of(&meta), limits)
}

/// Heavy walks yield and briefly pause so scanning large trees (e.g. `node_modules` or `target`)
/// never pins a host CPU core continuously.
const PACE_EVERY_ENTRIES: u64 = 2048;
const PACE_WORK_SLICE: Duration = Duration::from_millis(8);
const PACE_SLEEP: Duration = Duration::from_millis(2);

pub(super) struct Pacer {
    last_pause: Instant,
}

impl Pacer {
    pub(super) fn new() -> Self {
        Self {
            last_pause: Instant::now(),
        }
    }

    pub(super) fn tick(&mut self, root: &Path, entries: u64, deadline: Option<Instant>) {
        if !entries.is_multiple_of(PACE_EVERY_ENTRIES) {
            return;
        }
        #[cfg(test)]
        test_hooks::paced(root);
        let _ = root;
        std::thread::yield_now();
        if self.last_pause.elapsed() >= PACE_WORK_SLICE {
            let sleep = match deadline {
                Some(limit) => PACE_SLEEP.min(limit.saturating_duration_since(Instant::now())),
                None => PACE_SLEEP,
            };
            if sleep >= Duration::from_millis(1) {
                std::thread::sleep(sleep);
            }
            self.last_pause = Instant::now();
        }
    }
}

/// The walk on any platform: `read_dir`, then an lstat per entry (and on macOS a getattrlist per
/// file). macOS uses it only where the volume does not support `getattrlistbulk`.
fn portable_walk(root: &Path, device: u64, limits: &Limits) -> Walk {
    let mut links = Links::default();
    let mut usage = Usage { bytes: 0, files: 0 };
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    let mut pacer = Pacer::new();
    let stop = |reason: Incomplete, usage: &Usage| Walk {
        result: Err(reason),
        entries: usage.files,
    };
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return stop(Incomplete::Unreadable, &usage);
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return stop(Incomplete::Unreadable, &usage);
            };
            usage.files += 1;
            if usage.files > limits.max_entries {
                return stop(Incomplete::TooManyEntries, &usage);
            }
            if usage.files.is_multiple_of(512) && past(root, limits.deadline) {
                return stop(Incomplete::OutOfTime, &usage);
            }
            pacer.tick(root, usage.files, limits.deadline);
            // DirEntry::metadata never follows a symbolic link.
            let Ok(meta) = entry.metadata() else {
                return stop(Incomplete::Unreadable, &usage);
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
            if let Some((key, names)) = link_key(&meta)
                && !links.complete(key, names)
            {
                continue;
            }
            usage.bytes = usage.bytes.saturating_add(file_bytes(&path, &meta));
        }
    }
    Walk {
        result: Ok(usage),
        entries: usage.files,
    }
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

/// One line per walk, or per remembered answer that stood in for one, so host.jsonl always says
/// who asked for a walk, how far it got and how it ended.
fn log_walk(
    root: &Path,
    caller: &'static str,
    entries: u64,
    started: Instant,
    result: Result<Usage, Incomplete>,
    cache_hit: bool,
) {
    let outcome = match result {
        Ok(_) => "complete",
        Err(reason) => reason.tag(),
    };
    tracing::info!(
        root = %root.display(),
        caller,
        entries,
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        result = if cache_hit { "cache_hit" } else { outcome },
        cached = cache_hit.then_some(outcome),
        bytes = result.ok().map(|usage| usage.bytes),
        "worktree disk usage walk"
    );
}

/// macOS: the calling thread runs at QoS background while a walk lasts and gets its own class back
/// when the walk ends, before the thread returns to tokio's blocking pool (the host runs its
/// threads at user-initiated). Elsewhere nothing changes.
mod qos {
    #[cfg(target_os = "macos")]
    pub(super) struct Background {
        class: libc::qos_class_t,
        relative: libc::c_int,
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) struct Background;

    impl Background {
        #[cfg(target_os = "macos")]
        pub(super) fn enter() -> Option<Self> {
            let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
            let mut relative: libc::c_int = 0;
            // SAFETY: reads the calling thread's own QoS into two locals.
            let read = unsafe {
                libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative)
            };
            if read != 0 {
                return None;
            }
            // SAFETY: changes the QoS class of the calling thread only; no memory is touched.
            let set = unsafe {
                libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0)
            };
            (set == 0).then_some(Self { class, relative })
        }

        #[cfg(not(target_os = "macos"))]
        pub(super) fn enter() -> Option<Self> {
            None
        }
    }

    #[cfg(target_os = "macos")]
    impl Drop for Background {
        fn drop(&mut self) {
            // A thread that had no class set gets the default one (unspecified cannot be set).
            let class = match self.class {
                libc::qos_class_t::QOS_CLASS_UNSPECIFIED => libc::qos_class_t::QOS_CLASS_DEFAULT,
                class => class,
            };
            // SAFETY: changes the QoS class of the calling thread only; no memory is touched.
            let restored = unsafe { libc::pthread_set_qos_class_self_np(class, self.relative) };
            if restored != 0 {
                tracing::warn!(
                    restored,
                    "disk usage walk could not restore the thread's QoS"
                );
            }
        }
    }
}

/// Test hooks: how many walks of each root started, and roots whose walk is past its deadline at
/// the first check (a tree too large for any budget, without depending on the machine's speed).
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex};

    static WALKS: LazyLock<Mutex<HashMap<PathBuf, u32>>> = LazyLock::new(Default::default);
    static PACES: LazyLock<Mutex<HashMap<PathBuf, u32>>> = LazyLock::new(Default::default);
    static OUT_OF_TIME: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

    // Read by the tests, which run on Unix only (Windows builds the test target without them).
    #[cfg(unix)]
    pub(crate) fn walks(root: &Path) -> u32 {
        WALKS.lock().unwrap().get(root).copied().unwrap_or(0)
    }

    #[cfg(unix)]
    pub(crate) fn paces(root: &Path) -> u32 {
        PACES.lock().unwrap().get(root).copied().unwrap_or(0)
    }

    #[cfg(unix)]
    pub(crate) fn force_out_of_time(root: &Path) {
        OUT_OF_TIME.lock().unwrap().insert(root.to_path_buf());
    }

    pub(super) fn walked(root: &Path) {
        *WALKS.lock().unwrap().entry(root.to_path_buf()).or_default() += 1;
    }

    pub(super) fn paced(root: &Path) {
        *PACES.lock().unwrap().entry(root.to_path_buf()).or_default() += 1;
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

/// (device, inode) of a file with more than one name, and how many it has.
#[cfg(unix)]
fn link_key(meta: &std::fs::Metadata) -> Option<((u64, u64), u64)> {
    use std::os::unix::fs::MetadataExt;
    (meta.nlink() > 1).then(|| ((meta.dev(), meta.ino()), meta.nlink()))
}

#[cfg(not(unix))]
fn link_key(_meta: &std::fs::Metadata) -> Option<((u64, u64), u64)> {
    None
}

/// Files with several names seen so far in one walk, and how many names of each are still missing.
#[derive(Default)]
struct Links(HashMap<(u64, u64), u64>);

impl Links {
    /// Takes one more name of the file "key" that has "names" in all: true for the last one, when the
    /// whole file is known to be in the tree and its bytes count.
    fn complete(&mut self, key: (u64, u64), names: u64) -> bool {
        let missing = self.0.entry(key).or_insert(names);
        *missing = missing.saturating_sub(1);
        *missing == 0
    }
}

/// The bytes of one file (or link) itself, whatever other names it has.
pub fn file_bytes(path: &Path, meta: &std::fs::Metadata) -> u64 {
    if meta.is_file() {
        private_size(path).unwrap_or_else(|| allocated(meta))
    } else {
        allocated(meta)
    }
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

/// How long a measured size is reused when its directory freshness stamp and reclaim state have
/// not changed. A walk that gave no answer (out of time, too many entries, an unreadable folder)
/// is also remembered for as long, whatever the bounds of the caller that asks next: P0-1, a
/// larger budget used to restart the whole walk from zero on every inventory.
const CACHE_FOR: Duration = Duration::from_secs(60 * 60);
const CACHE_MAX: usize = 4096;
const RECLAIM_WATCH_MAX: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MetaStamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl MetaStamp {
    fn read(path: &Path) -> Option<Self> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Some(Self {
                modified: meta.modified().ok(),
                len: meta.len(),
                dev: meta.dev(),
                ino: meta.ino(),
                ctime: meta.ctime(),
                ctime_nsec: meta.ctime_nsec(),
            })
        }
        #[cfg(not(unix))]
        {
            Some(Self {
                modified: meta.modified().ok(),
                len: meta.len(),
            })
        }
    }
}

/// Lightweight invalidation fingerprint checked before reusing a cached [`CachedResult::Complete`]
/// entry: `root` metadata + immediate entry count, common build subdirectories (`target`,
/// `node_modules`), and any scoped `build-output-reclaim.json` file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FreshnessStamp {
    root_meta: Option<MetaStamp>,
    root_entries: Option<usize>,
    target_meta: Option<MetaStamp>,
    node_modules_meta: Option<MetaStamp>,
    reclaim_meta: Vec<(PathBuf, Option<MetaStamp>)>,
}

#[derive(Debug, Clone)]
enum CachedResult {
    Complete {
        usage: Usage,
        stamp: Box<FreshnessStamp>,
    },
    Incomplete(Incomplete),
}

#[derive(Default)]
struct CacheState {
    entries: HashMap<PathBuf, (Instant, CachedResult)>,
    in_flight: HashSet<PathBuf>,
    invalidated: HashSet<PathBuf>,
    /// `(scope_root, reclaim_file)` pairs: when `reclaim_file` (`build-output-reclaim.json`)
    /// changes on disk, cached `Complete` entries under `scope_root` are invalidated.
    reclaim_files: Vec<(PathBuf, PathBuf)>,
}

static CACHE: std::sync::LazyLock<(Mutex<CacheState>, Condvar)> =
    std::sync::LazyLock::new(|| (Mutex::new(CacheState::default()), Condvar::new()));

fn cache_state() -> std::sync::MutexGuard<'static, CacheState> {
    CACHE
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Registers a `build-output-reclaim.json` state file for worktrees under `scope_root`. Changes to
/// `reclaim_file` invalidate cached `Complete` disk-usage entries under `scope_root`.
pub fn watch_reclaim_file(scope_root: PathBuf, reclaim_file: PathBuf) {
    let mut scopes = vec![scope_root.clone()];
    if let Ok(canonical) = std::fs::canonicalize(&scope_root)
        && canonical != scope_root
    {
        scopes.push(canonical);
    }
    let mut cache = cache_state();
    for scope in scopes {
        if let Some((_, existing)) = cache
            .reclaim_files
            .iter_mut()
            .find(|(existing_scope, _)| *existing_scope == scope)
        {
            *existing = reclaim_file.clone();
            continue;
        }
        if cache.reclaim_files.len() >= RECLAIM_WATCH_MAX {
            cache.reclaim_files.remove(0);
        }
        cache.reclaim_files.push((scope, reclaim_file.clone()));
    }
}

fn scoped_reclaim_files(root: &Path) -> Vec<PathBuf> {
    let cache = cache_state();
    let mut files: Vec<PathBuf> = cache
        .reclaim_files
        .iter()
        .filter(|(scope, _)| root.starts_with(scope))
        .map(|(_, file)| file.clone())
        .collect();
    files.sort();
    files.dedup();
    files
}

fn freshness_stamp(root: &Path) -> FreshnessStamp {
    let root_meta = MetaStamp::read(root);
    let root_entries = std::fs::read_dir(root).ok().map(|entries| entries.count());
    let target_meta = MetaStamp::read(&root.join("target"));
    let node_modules_meta = MetaStamp::read(&root.join("node_modules"));
    let reclaim_meta = scoped_reclaim_files(root)
        .into_iter()
        .map(|file| {
            let meta = MetaStamp::read(&file);
            (file, meta)
        })
        .collect();
    FreshnessStamp {
        root_meta,
        root_entries,
        target_meta,
        node_modules_meta,
        reclaim_meta,
    }
}

/// A size measured within [CACHE_FOR] whose directory metadata and reclaim state have not changed.
pub fn cached(root: &Path) -> Option<Usage> {
    let candidate = {
        let cache = cache_state();
        cache
            .entries
            .get(root)
            .filter(|(at, _)| at.elapsed() < CACHE_FOR)
            .and_then(|(_, result)| match result {
                CachedResult::Complete { usage, stamp } => Some((*usage, stamp.clone())),
                CachedResult::Incomplete(_) => None,
            })
    };
    let (usage, cached_stamp) = candidate?;
    (freshness_stamp(root) == *cached_stamp).then_some(usage)
}

/// [measure], remembering the answer: a finished one is reused within [CACHE_FOR] while the
/// directory's metadata/entry count and scoped `build-output-reclaim.json` have not changed, and
/// one that gave no answer (out of time, too many entries, unreadable) is returned to every caller
/// for [CACHE_FOR] without a new walk. Only one walk of a root runs at a time; a second caller
/// waits for its answer.
pub fn measure_and_remember(
    root: &Path,
    limits: &Limits,
    caller: &'static str,
) -> Result<Usage, Incomplete> {
    let started = Instant::now();
    let mut waited_for_another_walk = false;
    let stamp = loop {
        let current_stamp = freshness_stamp(root);
        let mut cache = cache_state();
        cache.entries.retain(|_, (at, _)| at.elapsed() < CACHE_FOR);
        let in_flight = cache.in_flight.contains(root);
        let remembered = if in_flight {
            None
        } else {
            match cache.entries.get(root) {
                Some((_, CachedResult::Incomplete(reason))) => Some(Err(*reason)),
                Some((
                    _,
                    CachedResult::Complete {
                        usage,
                        stamp: cached_stamp,
                    },
                )) if waited_for_another_walk || **cached_stamp == current_stamp => {
                    Some(if usage.files <= limits.max_entries {
                        Ok(*usage)
                    } else {
                        Err(Incomplete::TooManyEntries)
                    })
                }
                Some((_, CachedResult::Complete { .. })) | None => None,
            }
        };
        if let Some(result) = remembered {
            drop(cache);
            log_walk(root, caller, 0, started, result, true);
            return result;
        }
        if !in_flight && cache.in_flight.insert(root.to_path_buf()) {
            // Drop any stale entry immediately so a waiter woken by an unrelated root's
            // `notify_all()` can never observe an invalidated entry while this walk runs.
            cache.entries.remove(root);
            cache.invalidated.remove(root);
            break current_stamp;
        }

        if let Some(deadline) = limits.deadline {
            let (next_cache, timed_out) = CACHE
                .1
                .wait_timeout(cache, deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let still_in_flight = next_cache.in_flight.contains(root);
            drop(next_cache);
            if timed_out.timed_out() {
                return Err(Incomplete::OutOfTime);
            }
            if !still_in_flight {
                waited_for_another_walk = true;
            }
        } else {
            let next_cache = CACHE
                .1
                .wait(cache)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let still_in_flight = next_cache.in_flight.contains(root);
            drop(next_cache);
            if !still_in_flight {
                waited_for_another_walk = true;
            }
        }
    };

    let walk = walk(root, limits);
    log_walk(root, caller, walk.entries, started, walk.result, false);
    let cached_result = match walk.result {
        Ok(usage) => Some(CachedResult::Complete {
            usage,
            stamp: Box::new(stamp),
        }),
        Err(
            reason @ (Incomplete::TooManyEntries | Incomplete::OutOfTime | Incomplete::Unreadable),
        ) => Some(CachedResult::Incomplete(reason)),
        // One lstat: cheap to ask again, and the folder may appear.
        Err(Incomplete::NotAFolder) => None,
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
    walk.result
}

/// Forgets `root` and every folder measured inside it (a worktree's `node_modules` and `target`):
/// it was removed or its build output was cleaned.
pub fn forget(root: &Path) {
    let mut cache = cache_state();
    cache.entries.retain(|path, _| !path.starts_with(root));
    let walking: Vec<PathBuf> = cache
        .in_flight
        .iter()
        .filter(|path| path.starts_with(root))
        .cloned()
        .collect();
    cache.invalidated.extend(walking);
}

/// One worktree measured for a cleanup report (a removal or a planned one), off the async runtime:
/// up to a million entries and 15 seconds, remembered for the inventory. Reuses a cached
/// `Complete` measurement within [CACHE_FOR] when directory metadata and reclaim state have not
/// changed; a worktree whose walk gave no answer within [CACHE_FOR] is not walked again.
/// `None` when not measured.
pub async fn measure_for_report(root: PathBuf) -> Option<Usage> {
    tokio::task::spawn_blocking(move || {
        measure_and_remember(
            &root,
            &Limits::within(1_000_000, Duration::from_secs(15)),
            "cleanup.report",
        )
        .ok()
    })
    .await
    .ok()
    .flatten()
}

/// The size of a worktree that a cleanup report only plans to remove. Delegates to
/// [`measure_for_report`] on the blocking pool so freshness checks never block async workers and
/// fresh cached sizes within [CACHE_FOR] are reused in one pass.
pub async fn measure_for_preview(root: PathBuf) -> Option<Usage> {
    measure_for_report(root).await
}

/// The sizes of `roots` an inventory can show at once: every remembered one, then the others
/// measured one by one until `budget` is spent. A root whose walk gave no answer within [CACHE_FOR]
/// is skipped at once, so the budget goes to roots not tried yet and a later inventory picks up
/// the roots this one did not reach. Missing ones were not measured.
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
        for (idx, root) in unknown.into_iter().enumerate() {
            if Instant::now() >= deadline {
                break;
            }
            if idx > 0 {
                std::thread::yield_now();
            }
            let limits = Limits {
                max_entries: 1_000_000,
                deadline: Some(deadline),
            };
            if let Ok(usage) = measure_and_remember(&root, &limits, "inventory.size") {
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
