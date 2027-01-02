//! Which external volume a path leads to, and whether background work may read it.
//!
//! macOS asks a person before a program reads a removable or network volume, and the program waits until they answer.
//! With worktrees on a USB disk, one unanswered prompt and a check of every worktree each minute filled the system's queue
//! and stopped every read of that disk (docs/design/macos-tcc-external-volumes.md, 2026-12-29). So folder checks are
//! limited per volume ([crate::fs_gate]), and work nobody asked for reads such a volume only when macOS already allows it.
//!
//! Nothing here touches the volume itself: the mount table is read without asking the file systems, and a path is
//! followed only as far as the mount point.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, mpsc};
use std::time::{Duration, Instant};

/// Links followed on the way to a mount point (the system's own limit is 32).
const MAX_LINKS: usize = 40;
/// How long an answer about a permission is used again.
const ANSWER_FRESH: Duration = Duration::from_secs(10);
/// How long a caller waits for macOS to say whether access is allowed. A later answer counts for the next caller.
const ANSWER_WAIT: Duration = Duration::from_millis(250);
/// How long the OS mount table snapshot and confirmed startup-disk path lookups stay cached.
const MOUNTS_CACHE_TTL: Duration = Duration::from_secs(5);
/// Upper bound on cached full-path verdicts per mount generation.
const PATH_CACHE_MAX_ENTRIES: usize = 512;
/// Upper bound on cached confirmed non-symlink path prefixes per mount generation.
const NON_SYMLINK_CACHE_MAX_ENTRIES: usize = 2048;

/// Monotonic generation bumped whenever the effective external mount set changes (OS mount refresh
/// with a different mount table, or test mount registration/drop).
static MOUNT_GENERATION: AtomicU64 = AtomicU64::new(1);

#[cfg(any(target_os = "macos", test, feature = "test-support"))]
fn bump(generation: &AtomicU64) -> u64 {
    generation.fetch_add(1, Ordering::AcqRel) + 1
}

/// The permission macOS asks for before a program reads the volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VolumeKind {
    Removable,
    Network,
    /// None: a second internal disk or partition.
    Internal,
}

/// A mounted volume outside the startup disk. With another id after a remount, it is not judged by reads that still hang
/// from before.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Volume {
    mount: PathBuf,
    id: [i32; 2],
    kind: VolumeKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MountEntry {
    volume: Volume,
    folded_mount: PathBuf,
    components: usize,
}

#[cfg(any(target_os = "macos", test, feature = "test-support"))]
impl MountEntry {
    fn new(volume: Volume) -> Self {
        let folded_mount = folded(&volume.mount);
        let components = volume.mount.components().count();
        Self {
            volume,
            folded_mount,
            components,
        }
    }
}

struct MountSnapshot {
    generation: u64,
    entries: Arc<[MountEntry]>,
}

enum LinkProbe {
    Symlink(PathBuf),
    /// Confirmed existing non-symlink (`readlink` returned `EINVAL`).
    ConfirmedNotSymlink,
    /// Missing or unreadable (`ENOENT`, `EACCES`, etc.): never cached as non-symlink.
    Unconfirmed,
}

struct PathCache {
    generation: u64,
    cached_at: Instant,
    paths: HashMap<PathBuf, Option<Volume>>,
    non_symlinks: HashSet<PathBuf>,
}

impl Default for PathCache {
    fn default() -> Self {
        Self {
            generation: 0,
            cached_at: Instant::now(),
            paths: HashMap::new(),
            non_symlinks: HashSet::new(),
        }
    }
}

impl PathCache {
    fn is_fresh(&self, generation: u64) -> bool {
        self.generation == generation && self.cached_at.elapsed() < MOUNTS_CACHE_TTL
    }

    fn reset(&mut self, generation: u64) {
        self.generation = generation;
        self.cached_at = Instant::now();
        self.paths.clear();
        self.non_symlinks.clear();
    }
}

fn path_cache() -> &'static RwLock<PathCache> {
    static CACHE: OnceLock<RwLock<PathCache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The external volume `path` lies on, links included (`<data>/worktrees` can lead to `/Volumes/SSD`). None on the startup
/// disk, for a relative path, for a volume that is not mounted, and on Linux and Windows.
pub fn volume_of(path: &Path) -> Option<Volume> {
    if !path.is_absolute() {
        return None;
    }
    let snapshot = external_mounts_snapshot();
    if snapshot.entries.is_empty() {
        return None;
    }
    volume_of_with_snapshot(path, &snapshot, path_cache(), real_read_link)
}

fn real_read_link(at: &Path) -> LinkProbe {
    match std::fs::read_link(at) {
        Ok(target) => LinkProbe::Symlink(target),
        Err(err) if err.kind() == io::ErrorKind::InvalidInput => LinkProbe::ConfirmedNotSymlink,
        Err(_) => LinkProbe::Unconfirmed,
    }
}

fn volume_of_with_snapshot(
    path: &Path,
    snapshot: &MountSnapshot,
    cached: &RwLock<PathCache>,
    probe: impl Fn(&Path) -> LinkProbe,
) -> Option<Volume> {
    {
        let cache = cached.read().unwrap_or_else(|e| e.into_inner());
        if cache.is_fresh(snapshot.generation)
            && let Some(cached) = cache.paths.get(path)
        {
            return cached.clone();
        }
    }

    let mut confirmed_non_symlinks: Vec<PathBuf> = Vec::new();
    let mut saw_unconfirmed = false;
    let mut hit_max_links = false;

    let result = locate_entries(
        path,
        &snapshot.entries,
        |at| {
            {
                let cache = cached.read().unwrap_or_else(|e| e.into_inner());
                if cache.is_fresh(snapshot.generation) && cache.non_symlinks.contains(at) {
                    return None;
                }
            }
            match probe(at) {
                LinkProbe::Symlink(target) => Some(target),
                LinkProbe::ConfirmedNotSymlink => {
                    confirmed_non_symlinks.push(at.to_path_buf());
                    None
                }
                LinkProbe::Unconfirmed => {
                    saw_unconfirmed = true;
                    None
                }
            }
        },
        &mut hit_max_links,
    );

    let cacheable_path = result.is_some() || (!saw_unconfirmed && !hit_max_links);
    if !confirmed_non_symlinks.is_empty() || cacheable_path {
        let mut cache = cached.write().unwrap_or_else(|e| e.into_inner());
        if snapshot.generation < cache.generation {
            return result;
        }
        if !cache.is_fresh(snapshot.generation) {
            cache.reset(snapshot.generation);
        }
        for prefix in confirmed_non_symlinks {
            if cache.non_symlinks.len() >= NON_SYMLINK_CACHE_MAX_ENTRIES {
                break;
            }
            cache.non_symlinks.insert(prefix);
        }
        if cacheable_path && cache.paths.len() < PATH_CACHE_MAX_ENTRIES {
            cache.paths.insert(path.to_path_buf(), result.clone());
        }
    }

    result
}

/// Follows `path` from the root and stops at the first external mount point, before `link` is asked about it.
#[cfg(all(test, unix))]
fn locate(
    path: &Path,
    mounts: &[Volume],
    link: impl Fn(&Path) -> Option<PathBuf>,
) -> Option<Volume> {
    let entries: Vec<MountEntry> = mounts.iter().cloned().map(MountEntry::new).collect();
    let mut hit_max_links = false;
    locate_entries(path, &entries, link, &mut hit_max_links)
}

fn locate_entries(
    path: &Path,
    mounts: &[MountEntry],
    mut link: impl FnMut(&Path) -> Option<PathBuf>,
    hit_max_links: &mut bool,
) -> Option<Volume> {
    let mut rest = parts(path);
    let mut at = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = rest.pop() {
        if part == ".." {
            at.pop();
            continue;
        }
        at.push(&part);
        let folded_at = folded(&at);
        if let Some(found) = mounts.iter().find(|entry| entry.folded_mount == folded_at) {
            // Nothing below the mount point may be asked, so a volume mounted inside this one is found by name.
            at.extend(rest.iter().rev());
            let folded_full = folded(&at);
            let inner = mounts
                .iter()
                .filter(|entry| folded_full.starts_with(&entry.folded_mount))
                .max_by_key(|entry| entry.components);
            return Some(inner.unwrap_or(found).volume.clone());
        }
        if let Some(target) = link(&at) {
            links += 1;
            if links > MAX_LINKS {
                *hit_max_links = true;
                return None;
            }
            if target.is_absolute() {
                at = PathBuf::from("/");
            } else {
                at.pop();
            }
            rest.extend(parts(&target));
        }
    }
    None
}

/// The names in `path`, last one first.
fn parts(path: &Path) -> Vec<OsString> {
    path.components()
        .rev()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_owned()),
            Component::ParentDir => Some("..".into()),
            _ => None,
        })
        .collect()
}

/// The startup disk's own files have two names on macOS, with and without this prefix.
fn plain(path: &Path) -> PathBuf {
    match path.strip_prefix("/System/Volumes/Data") {
        Ok(rest) if !rest.as_os_str().is_empty() => Path::new("/").join(rest),
        _ => path.to_path_buf(),
    }
}

/// [plain] without case: a link to "/volumes/ssd" leads to the same volume, because macOS disks ignore case by default.
fn folded(path: &Path) -> PathBuf {
    plain(path).to_string_lossy().to_lowercase().into()
}

fn empty_entries() -> Arc<[MountEntry]> {
    static EMPTY: OnceLock<Arc<[MountEntry]>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from([])))
}

fn external_mounts_snapshot() -> MountSnapshot {
    let base = system_mounts_cached();
    #[cfg(any(test, feature = "test-support"))]
    {
        let (extra, generation) = test_hooks::mounts_with_generation();
        if !extra.is_empty() {
            let mut combined = Vec::with_capacity(base.entries.len() + extra.len());
            combined.extend(base.entries.iter().cloned());
            combined.extend(extra.into_iter().map(MountEntry::new));
            return MountSnapshot {
                generation,
                entries: Arc::from(combined),
            };
        }
        MountSnapshot {
            generation,
            entries: base.entries,
        }
    }
    #[cfg(not(any(test, feature = "test-support")))]
    base
}

#[cfg(not(target_os = "macos"))]
fn system_mounts_cached() -> MountSnapshot {
    MountSnapshot {
        generation: MOUNT_GENERATION.load(Ordering::Acquire),
        entries: empty_entries(),
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
struct MountCache {
    generation: &'static AtomicU64,
    fetched_at: Option<Instant>,
    entries: Arc<[MountEntry]>,
    #[cfg(target_os = "macos")]
    scratch: Vec<std::mem::MaybeUninit<libc::statfs>>,
}

#[cfg(any(target_os = "macos", all(test, unix)))]
impl MountCache {
    fn new(generation: &'static AtomicU64) -> Self {
        Self {
            generation,
            fetched_at: None,
            entries: empty_entries(),
            #[cfg(target_os = "macos")]
            scratch: Vec::new(),
        }
    }

    #[cfg(target_os = "macos")]
    fn snapshot_with_ttl(
        &mut self,
        ttl: Duration,
        fetch: impl FnOnce(&mut Vec<std::mem::MaybeUninit<libc::statfs>>) -> Option<Vec<Volume>>,
    ) -> MountSnapshot {
        if self.fetched_at.is_some_and(|at| at.elapsed() < ttl) {
            return MountSnapshot {
                generation: self.generation.load(Ordering::Acquire),
                entries: Arc::clone(&self.entries),
            };
        }
        match fetch(&mut self.scratch) {
            Some(fresh) => self.store_fresh(fresh),
            None => MountSnapshot {
                generation: self.generation.load(Ordering::Acquire),
                entries: Arc::clone(&self.entries),
            },
        }
    }

    #[cfg(all(test, unix, not(target_os = "macos")))]
    fn snapshot_with_ttl(
        &mut self,
        ttl: Duration,
        fetch: impl FnOnce() -> Option<Vec<Volume>>,
    ) -> MountSnapshot {
        if self.fetched_at.is_some_and(|at| at.elapsed() < ttl) {
            return MountSnapshot {
                generation: self.generation.load(Ordering::Acquire),
                entries: Arc::clone(&self.entries),
            };
        }
        match fetch() {
            Some(fresh) => self.store_fresh(fresh),
            None => MountSnapshot {
                generation: self.generation.load(Ordering::Acquire),
                entries: Arc::clone(&self.entries),
            },
        }
    }

    fn store_fresh(&mut self, fresh: Vec<Volume>) -> MountSnapshot {
        let fresh: Vec<MountEntry> = fresh.into_iter().map(MountEntry::new).collect();
        let generation = if fresh.as_slice() != self.entries.as_ref() {
            self.entries = Arc::from(fresh);
            bump(self.generation)
        } else {
            self.generation.load(Ordering::Acquire)
        };
        self.fetched_at = Some(Instant::now());
        MountSnapshot {
            generation,
            entries: Arc::clone(&self.entries),
        }
    }
}

#[cfg(target_os = "macos")]
fn system_mounts_cached() -> MountSnapshot {
    static CACHE: OnceLock<Mutex<MountCache>> = OnceLock::new();
    let mut cache = lock(CACHE.get_or_init(|| Mutex::new(MountCache::new(&MOUNT_GENERATION))));
    cache.snapshot_with_ttl(MOUNTS_CACHE_TTL, query_system_mounts)
}

/// Every mounted volume that is not part of the startup disk. MNT_NOWAIT: the kernel answers from what it knows and never
/// asks a file system that may hang. Reuses `scratch` with `MaybeUninit` to avoid zeroing ~120 KB per call.
/// Returns `None` on transient `getfsstat` error so the cache retains its prior entries (fail-closed)
/// instead of caching an empty mount table.
#[cfg(target_os = "macos")]
fn query_system_mounts(
    scratch: &mut Vec<std::mem::MaybeUninit<libc::statfs>>,
) -> Option<Vec<Volume>> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: a null buffer asks only for the number of mounts.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    // Room for a few mounted in between.
    let room = usize::try_from(count).ok()?.saturating_add(8);
    if scratch.len() < room {
        scratch.resize_with(room, std::mem::MaybeUninit::uninit);
    } else if scratch.capacity() > 256 && room <= 128 {
        scratch.truncate(room);
        scratch.shrink_to(128);
    }
    let slice = &mut scratch[..room];
    let bytes = libc::c_int::try_from(std::mem::size_of_val(slice)).ok()?;
    // SAFETY: the buffer holds `bytes` bytes of writable `statfs` storage for the kernel to fill.
    let filled = unsafe {
        libc::getfsstat(
            slice.as_mut_ptr().cast::<libc::statfs>(),
            bytes,
            libc::MNT_NOWAIT,
        )
    };
    let filled = usize::try_from(filled).ok()?.min(slice.len());
    Some(
        slice[..filled]
            .iter()
            .filter_map(|slot| {
                // SAFETY: the kernel initialized the first `filled` `statfs` entries.
                let entry = unsafe { slot.assume_init_ref() };
                // SAFETY: `f_mntonname` is a fixed-size C char array initialized by the kernel.
                let raw_name = unsafe {
                    std::slice::from_raw_parts(
                        entry.f_mntonname.as_ptr().cast::<u8>(),
                        entry.f_mntonname.len(),
                    )
                };
                let name = std::ffi::CStr::from_bytes_until_nul(raw_name).ok()?;
                let mount = Path::new(std::ffi::OsStr::from_bytes(name.to_bytes()));
                let local = entry.f_flags & libc::MNT_LOCAL as u32 != 0;
                let removable = entry.f_flags & MNT_REMOVABLE != 0;
                // SAFETY: fsid_t is two i32 values, whose names libc keeps private.
                let id = unsafe { std::mem::transmute::<libc::fsid_t, [i32; 2]>(entry.f_fsid) };
                external(mount, local, removable).map(|kind| Volume {
                    mount: plain(mount),
                    id,
                    kind,
                })
            })
            .collect(),
    )
}

#[cfg(all(target_os = "macos", test))]
fn system_mounts() -> Vec<Volume> {
    let mut scratch = Vec::new();
    query_system_mounts(&mut scratch).unwrap_or_default()
}

/// sys/mount.h; libc does not name it. Set for a USB disk and a disk image, and not for internal volumes (measured
/// 2026-12-29 on two Macs).
#[cfg(target_os = "macos")]
const MNT_REMOVABLE: u32 = 0x200;

/// The kind of volume mounted at `mount`; None for the system's own.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn external(mount: &Path, local: bool, removable: bool) -> Option<VolumeKind> {
    const SYSTEM: [&str; 4] = [
        "/System",
        "/dev",
        "/private/var/run",
        "/Library/Developer/CoreSimulator",
    ];
    if mount == Path::new("/") {
        None
    } else if !local {
        Some(VolumeKind::Network)
    } else if SYSTEM.iter().any(|own| mount.starts_with(own)) {
        None
    } else if removable {
        Some(VolumeKind::Removable)
    } else {
        Some(VolumeKind::Internal)
    }
}

/// Whether work that nobody asked for (a sweep, a timer, a start-up scan) may read `path`. Always true on the startup disk.
/// On an external volume only when macOS allows it already: reading it anyway would make macOS ask a person who did nothing.
/// Waits at most 250 ms, once in ten seconds and kind, and never causes a prompt.
pub fn background_may_read(path: &Path) -> bool {
    let Some(volume) = volume_of(path) else {
        return true;
    };
    if volume.kind == VolumeKind::Internal {
        return true;
    }
    let answer = ask(&volume);
    decide(answer, lock(read_by_people()).contains(&volume))
}

/// A folder of `volume` was read for a person, so macOS lets this process read the volume.
pub(crate) fn note_read(volume: &Volume) {
    lock(read_by_people()).insert(volume.clone());
}

/// Volumes a person's work has read since this process started. When macOS has no answer (its check is missing or late),
/// such a read is the only sign that the volume may be read.
fn read_by_people() -> &'static Mutex<HashSet<Volume>> {
    static READ: OnceLock<Mutex<HashSet<Volume>>> = OnceLock::new();
    READ.get_or_init(Default::default)
}

/// What macOS says about a permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Allowed,
    Denied,
    /// Never asked, or macOS did not say.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Answer {
    volumes: Access,
    /// Full Disk Access, which covers every volume.
    full_disk: Access,
}

impl Answer {
    const NONE: Self = Self {
        volumes: Access::Unknown,
        full_disk: Access::Unknown,
    };
}

fn decide(answer: Answer, read_before: bool) -> bool {
    match answer {
        Answer {
            volumes: Access::Allowed,
            ..
        }
        | Answer {
            full_disk: Access::Allowed,
            ..
        } => true,
        Answer {
            volumes: Access::Denied,
            ..
        } => false,
        _ => read_before,
    }
}

fn ask(volume: &Volume) -> Answer {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(volumes) = test_hooks::access(volume) {
        return Answer {
            volumes,
            ..Answer::NONE
        };
    }
    static ASKED: OnceLock<Asked> = OnceLock::new();
    let kind = volume.kind;
    ASKED
        .get_or_init(Asked::default)
        .ask(kind, move || preflight(kind))
}

/// The last answer for each kind of volume.
#[derive(Default)]
struct Asked(std::sync::Arc<Mutex<HashMap<VolumeKind, Known>>>);

struct Known {
    answer: Answer,
    at: Instant,
    /// A thread is asking now.
    asking: bool,
}

impl Asked {
    /// The answer of `question`, asked on a thread of its own because the system service can be busy. While it is late the
    /// earlier answer counts, and nobody waits for it a second time.
    fn ask(&self, kind: VolumeKind, question: impl FnOnce() -> Answer + Send + 'static) -> Answer {
        let before = {
            let mut known = lock(&self.0);
            let before = known.get(&kind).map(|k| (k.answer, k.at, k.asking));
            if let Some((answer, at, asking)) = before
                && (asking || at.elapsed() < ANSWER_FRESH)
            {
                return answer;
            }
            let answer = before.map_or(Answer::NONE, |(answer, ..)| answer);
            let now = Known {
                answer,
                at: Instant::now(),
                asking: true,
            };
            known.insert(kind, now);
            answer
        };
        let (tell, told) = mpsc::sync_channel(1);
        let known = self.0.clone();
        let asker = std::thread::Builder::new()
            .name("goat2-privacy-check".into())
            .spawn(move || {
                let _asking = Asking {
                    known: known.clone(),
                    kind,
                };
                let answer = question();
                let now = Known {
                    answer,
                    at: Instant::now(),
                    asking: false,
                };
                lock(&known).insert(kind, now);
                let _ = tell.send(answer);
            });
        if asker.is_err() {
            lock(&self.0).remove(&kind);
            return before;
        }
        told.recv_timeout(ANSWER_WAIT).unwrap_or(before)
    }
}

/// Ends a question, also one that panicked: the earlier answer then counts until the next one.
struct Asking {
    known: std::sync::Arc<Mutex<HashMap<VolumeKind, Known>>>,
    kind: VolumeKind,
}

impl Drop for Asking {
    fn drop(&mut self) {
        if let Some(known) = lock(&self.known).get_mut(&self.kind) {
            known.asking = false;
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn preflight(_kind: VolumeKind) -> Answer {
    Answer::NONE
}

/// Asks macOS whether this process is allowed, without asking the person: TCCAccessPreflight only reads the saved answer
/// (measured 2026-12-29). It is not in the public SDK, so a system without it means "not known".
#[cfg(target_os = "macos")]
fn preflight(kind: VolumeKind) -> Answer {
    type Preflight = unsafe extern "C" fn(*const libc::c_void, *const libc::c_void) -> libc::c_int;
    let framework = c"/System/Library/PrivateFrameworks/TCC.framework/TCC";
    // SAFETY: a system library that is never closed; a null handle is handled.
    let tcc = unsafe { libc::dlopen(framework.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if tcc.is_null() {
        return Answer::NONE;
    }
    let symbol = |name: &std::ffi::CStr| {
        // SAFETY: tcc is a live handle and the name ends with NUL; null means the symbol is missing.
        let found = unsafe { libc::dlsym(tcc, name.as_ptr()) };
        (!found.is_null()).then_some(found)
    };
    let Some(check) = symbol(c"TCCAccessPreflight") else {
        return Answer::NONE;
    };
    // SAFETY: the function takes a CFString and an optional CFDictionary and returns an int.
    let check = unsafe { std::mem::transmute::<*mut libc::c_void, Preflight>(check) };
    let access = |service: &std::ffi::CStr| {
        // The library exports each service name as a CFString constant, so no string has to be made and released.
        let Some(service) = symbol(service) else {
            return Access::Unknown;
        };
        // SAFETY: the symbol is a CFStringRef variable, and a null options argument is allowed.
        match unsafe { check(*service.cast::<*const libc::c_void>(), std::ptr::null()) } {
            0 => Access::Allowed,
            1 => Access::Denied,
            _ => Access::Unknown,
        }
    };
    let volumes = access(match kind {
        VolumeKind::Removable => c"kTCCServiceSystemPolicyRemovableVolumes",
        VolumeKind::Network => c"kTCCServiceSystemPolicyNetworkVolumes",
        VolumeKind::Internal => return Answer::NONE,
    });
    let full_disk = if volumes == Access::Allowed {
        Access::Unknown
    } else {
        access(c"kTCCServiceSystemPolicyAllFiles")
    };
    Answer { volumes, full_disk }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tests: folders that count as external volumes.
#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    pub use super::Access;
    use super::*;
    use std::sync::atomic::{AtomicI32, Ordering};

    fn registry() -> &'static Mutex<Vec<(Volume, Access)>> {
        static MOUNTS: Mutex<Vec<(Volume, Access)>> = Mutex::new(Vec::new());
        &MOUNTS
    }

    /// Counts as mounted until dropped.
    pub struct Mounted(Volume);

    /// Makes the existing folder `at` a removable volume for which macOS answers `access`.
    pub fn mount(at: &Path, access: Access) -> Mounted {
        mount_kind(at, access, VolumeKind::Removable)
    }

    pub(crate) fn mount_kind(at: &Path, access: Access, kind: VolumeKind) -> Mounted {
        static NEXT: AtomicI32 = AtomicI32::new(1);
        let volume = Volume {
            mount: plain(&std::fs::canonicalize(at).unwrap_or_else(|_| at.to_path_buf())),
            id: [-1, NEXT.fetch_add(1, Ordering::Relaxed)],
            kind,
        };
        let mut reg = lock(registry());
        reg.push((volume.clone(), access));
        bump(&MOUNT_GENERATION);
        Mounted(volume)
    }

    impl Drop for Mounted {
        fn drop(&mut self) {
            let mut reg = lock(registry());
            reg.retain(|(volume, _)| volume != &self.0);
            bump(&MOUNT_GENERATION);
        }
    }

    pub(super) fn mounts_with_generation() -> (Vec<Volume>, u64) {
        let reg = lock(registry());
        let mounts = reg.iter().map(|(v, _)| v.clone()).collect();
        let generation = MOUNT_GENERATION.load(Ordering::Acquire);
        (mounts, generation)
    }

    pub(super) fn access(of: &Volume) -> Option<Access> {
        lock(registry())
            .iter()
            .find(|(v, _)| v == of)
            .map(|(_, a)| *a)
    }
}

#[cfg(all(test, unix))]
mod tests;
