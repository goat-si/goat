//! The parsed-tag cache: in memory, keyed by absolute path and checked against the file's
//! (mtime, size) stamp, least recently used entries dropped past its capacity; and optionally a
//! bounded disk copy per workspace root, so a restarted host does not parse a warm tree again.
//!
//! A cached `None` is a file the map does not read (binary, minified, unreadable).

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::extract::FileTags;
use crate::walk::Stamp;

/// Bumped whenever extraction changes, so older disk caches are ignored.
pub(crate) const EXTRACTOR_VERSION: u32 = 1;
/// Largest uncompressed JSON payload accepted when reading or writing a cache entry.
const MAX_UNCOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
/// Largest compressed disk cache file written.
const MAX_DISK_BYTES: usize = 32 * 1024 * 1024;
/// Total disk cache budget across all roots (LRU-evicted oldest first).
const MAX_TOTAL_DISK_BYTES: u64 = 128 * 1024 * 1024;
/// Most disk cache files kept (one per root); the oldest go first.
const MAX_DISK_FILES: usize = 32;
/// Entries older than this expire and are pruned.
const DISK_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Minimum age before an abandoned temp file (`*.tmp.*`) is pruned.
const TMP_PRUNE_AGE: Duration = Duration::from_secs(5 * 60);
/// Zstd compression level for disk cache entries.
const ZSTD_LEVEL: i32 = 3;
/// Cap zstd decoder window to 8 MiB (matching `goat2-thread-store`).
const ZSTD_WINDOW_LOG_MAX: u32 = 23;
/// Maximum uncompressed prefix bytes scanned when peeking `"root"` during pruning.
const PEEK_ROOT_MAX_BYTES: u64 = 16 * 1024;

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

pub(crate) type Tags = Option<Arc<FileTags>>;

struct Entry {
    stamp: Stamp,
    tags: Tags,
    used: u64,
}

pub(crate) struct TagCache {
    entries: HashMap<PathBuf, Entry>,
    capacity: usize,
    tick: u64,
    /// Roots whose disk cache this process has read.
    loaded: HashSet<PathBuf>,
}

impl TagCache {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            capacity: capacity.max(1),
            tick: 0,
            loaded: HashSet::new(),
        }
    }

    /// The cached tags of `path` when its stamp still matches.
    pub(crate) fn get(&mut self, path: &Path, stamp: Stamp) -> Option<Tags> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(path)?;
        if entry.stamp != stamp {
            return None;
        }
        entry.used = tick;
        Some(entry.tags.clone())
    }

    pub(crate) fn insert(&mut self, path: PathBuf, stamp: Stamp, tags: Tags) {
        self.tick += 1;
        self.entries.insert(
            path,
            Entry {
                stamp,
                tags,
                used: self.tick,
            },
        );
        if self.entries.len() > self.capacity {
            self.evict();
        }
    }

    /// Drops the least recently used tenth past the capacity.
    fn evict(&mut self) {
        let keep = self.capacity - self.capacity / 10;
        let mut by_use: Vec<(u64, PathBuf)> = self
            .entries
            .iter()
            .map(|(path, entry)| (entry.used, path.clone()))
            .collect();
        by_use.sort();
        let excess = self.entries.len().saturating_sub(keep);
        for (_, path) in by_use.into_iter().take(excess) {
            self.entries.remove(&path);
        }
    }

    /// True the first time `root` is seen, so its disk cache is read once per process.
    pub(crate) fn first_visit(&mut self, root: &Path) -> bool {
        self.loaded.insert(root.to_path_buf())
    }

    /// Adds a disk entry unless memory already holds that file.
    pub(crate) fn seed(&mut self, path: PathBuf, stamp: Stamp, tags: Tags) {
        if !self.entries.contains_key(&path) {
            self.insert(path, stamp, tags);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Serialize, Deserialize)]
struct DiskFile {
    version: u32,
    root: String,
    entries: Vec<DiskEntry>,
}

#[derive(Serialize, Deserialize)]
struct DiskEntry {
    path: String,
    stamp: Stamp,
    tags: Option<FileTags>,
}

/// FNV-1a: a stable file name for a root.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn root_hash(root: &Path) -> u64 {
    fnv1a(root.to_string_lossy().as_bytes())
}

fn disk_path(dir: &Path, root: &Path) -> PathBuf {
    dir.join(format!("{:016x}.json.zst", root_hash(root)))
}

fn legacy_disk_path(dir: &Path, root: &Path) -> PathBuf {
    dir.join(format!("{:016x}.json", root_hash(root)))
}

fn temp_path(dir: &Path, root: &Path) -> PathBuf {
    let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(
        "{:016x}.tmp.{}.{}",
        root_hash(root),
        std::process::id(),
        seq
    ))
}

fn is_expired(modified: SystemTime, now: SystemTime, ttl: Duration) -> bool {
    now.duration_since(modified).is_ok_and(|age| age > ttl)
}

fn touch_mtime(path: &Path, now: SystemTime) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(now);
    }
}

fn read_bounded_json(path: &Path, is_zst: bool) -> Option<DiskFile> {
    let file = std::fs::File::open(path).ok()?;
    let limit = (MAX_UNCOMPRESSED_BYTES as u64).saturating_add(1);
    let mut buf = Vec::new();
    if is_zst {
        let mut decoder = zstd::stream::read::Decoder::new(file).ok()?;
        decoder.window_log_max(ZSTD_WINDOW_LOG_MAX).ok()?;
        decoder.take(limit).read_to_end(&mut buf).ok()?;
    } else {
        file.take(limit).read_to_end(&mut buf).ok()?;
    }
    if buf.len() > MAX_UNCOMPRESSED_BYTES {
        return None;
    }
    serde_json::from_slice::<DiskFile>(&buf).ok()
}

/// Decodes only the top-level `"root"` string from a bounded JSON prefix without touching
/// `"entries"`, preserving full JSON escape decoding (`\\`, `\"`, `\uXXXX`).
fn peek_root(path: &Path, is_zst: bool) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut prefix = Vec::new();
    if is_zst {
        let mut decoder = zstd::stream::read::Decoder::new(file).ok()?;
        decoder.window_log_max(ZSTD_WINDOW_LOG_MAX).ok()?;
        let _ = decoder.take(PEEK_ROOT_MAX_BYTES).read_to_end(&mut prefix);
    } else {
        let _ = file.take(PEEK_ROOT_MAX_BYTES).read_to_end(&mut prefix);
    }
    peek_root_from_prefix(&prefix)
}

fn peek_root_from_prefix(prefix: &[u8]) -> Option<String> {
    use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, Visitor};
    use std::fmt;

    struct RootSeed<'a>(&'a mut Option<String>);

    impl<'de> DeserializeSeed<'de> for RootSeed<'_> {
        type Value = ();
        fn deserialize<D: serde::Deserializer<'de>>(
            self,
            deserializer: D,
        ) -> Result<Self::Value, D::Error> {
            struct RootVisitor<'a>(&'a mut Option<String>);
            impl<'de> Visitor<'de> for RootVisitor<'_> {
                type Value = ();
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("a DiskFile JSON object")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                    while let Some(key) = map.next_key::<String>()? {
                        if key == "root" {
                            *self.0 = Some(map.next_value::<String>()?);
                            // Stop immediately before scanning `"entries"`.
                            return Err(de::Error::custom("found"));
                        }
                        let _ = map.next_value::<IgnoredAny>()?;
                    }
                    Ok(())
                }
            }
            deserializer.deserialize_map(RootVisitor(self.0))
        }
    }

    let mut found = None;
    let mut de = serde_json::Deserializer::from_slice(prefix);
    let _ = RootSeed(&mut found).deserialize(&mut de);
    found
}

fn root_is_dead(root: &Path) -> bool {
    match std::fs::metadata(root) {
        Ok(meta) => !meta.is_dir(),
        Err(err) => err.kind() == std::io::ErrorKind::NotFound,
    }
}

/// The saved file of `root` when it is fresh, readable, of this version and this root.
/// Prefers `.json.zst` and falls back to legacy uncompressed `.json` when `.json.zst` is absent.
fn read_file_at(dir: &Path, root: &Path, now: SystemTime, ttl: Duration) -> Option<DiskFile> {
    let zst = disk_path(dir, root);
    let legacy = legacy_disk_path(dir, root);
    if let Ok(meta) = std::fs::metadata(&zst) {
        let _ = std::fs::remove_file(&legacy);
        if meta
            .modified()
            .ok()
            .is_some_and(|m| is_expired(m, now, ttl))
        {
            let _ = std::fs::remove_file(&zst);
            return None;
        }
        let Some(file) = read_bounded_json(&zst, true) else {
            let _ = std::fs::remove_file(&zst);
            return None;
        };
        if file.version == EXTRACTOR_VERSION && file.root == root.to_string_lossy() {
            touch_mtime(&zst, now);
            return Some(file);
        }
        return None;
    }
    if let Ok(meta) = std::fs::metadata(&legacy) {
        if meta
            .modified()
            .ok()
            .is_some_and(|m| is_expired(m, now, ttl))
        {
            let _ = std::fs::remove_file(&legacy);
            return None;
        }
        let Some(file) = read_bounded_json(&legacy, false) else {
            let _ = std::fs::remove_file(&legacy);
            return None;
        };
        if file.version == EXTRACTOR_VERSION && file.root == root.to_string_lossy() {
            touch_mtime(&legacy, now);
            return Some(file);
        }
    }
    None
}

/// The disk entries saved for `root` (none when missing, expired, unreadable, of another version or
/// root). Also prunes stale/dead/oversized entries in `dir` so warm zero-miss hosts still reclaim
/// legacy bloat.
pub(crate) fn load(dir: &Path, root: &Path) -> Vec<(PathBuf, Stamp, Tags)> {
    let now = SystemTime::now();
    let loaded = read_file_at(dir, root, now, DISK_TTL);
    let zst = disk_path(dir, root);
    let legacy = legacy_disk_path(dir, root);
    let keep = if zst.exists() {
        Some(zst.as_path())
    } else if legacy.exists() {
        Some(legacy.as_path())
    } else {
        None
    };
    prune_with_policy(dir, now, MAX_TOTAL_DISK_BYTES, DISK_TTL, keep, root_is_dead);
    let Some(file) = loaded else {
        return Vec::new();
    };
    file.entries
        .into_iter()
        .filter(|e| {
            !e.path
                .split('/')
                .any(|c| c.is_empty() || c == ".." || c == ".")
        })
        .map(|e| (root.join(&e.path), e.stamp, e.tags.map(Arc::new)))
        .collect()
}

/// Saves `entries` (root-relative) as `root`'s zstd-compressed disk cache, privately and
/// atomically, removes any legacy uncompressed file for `root`, then prunes expired, dead-worktree
/// and LRU-excess files. A saved entry this walk did not see stays when `keep` says so (outside a
/// scoped walk's folder, or after a truncated walk). Best effort: a failed write only costs a
/// parse.
pub(crate) fn store(
    dir: &Path,
    root: &Path,
    entries: Vec<(String, Stamp, Tags)>,
    keep: &dyn Fn(&str) -> bool,
) {
    let now = SystemTime::now();
    let seen: HashSet<&str> = entries.iter().map(|(path, _, _)| path.as_str()).collect();
    let kept: Vec<DiskEntry> = read_file_at(dir, root, now, DISK_TTL)
        .map(|file| file.entries)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !seen.contains(e.path.as_str()) && keep(&e.path))
        .collect();
    let mut all: Vec<DiskEntry> = entries
        .into_iter()
        .map(|(path, stamp, tags)| DiskEntry {
            path,
            stamp,
            tags: tags.map(|t| (*t).clone()),
        })
        .collect();
    all.extend(kept);
    let file = DiskFile {
        version: EXTRACTOR_VERSION,
        root: root.to_string_lossy().into_owned(),
        entries: all,
    };
    let Ok(json_bytes) = serde_json::to_vec(&file) else {
        return;
    };
    if json_bytes.len() > MAX_UNCOMPRESSED_BYTES {
        return;
    }
    let Ok(compressed) = zstd::bulk::compress(&json_bytes, ZSTD_LEVEL) else {
        return;
    };
    if compressed.len() > MAX_DISK_BYTES || create_private_dir(dir).is_err() {
        return;
    }
    let target = disk_path(dir, root);
    let temp = temp_path(dir, root);
    if write_private(&temp, &compressed).is_err() || std::fs::rename(&temp, &target).is_err() {
        let _ = std::fs::remove_file(&temp);
        return;
    }
    let _ = std::fs::remove_file(legacy_disk_path(dir, root));
    prune(dir, Some(&target));
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)
}

fn prune(dir: &Path, keep_target: Option<&Path>) {
    prune_with_policy(
        dir,
        SystemTime::now(),
        MAX_TOTAL_DISK_BYTES,
        DISK_TTL,
        keep_target,
        root_is_dead,
    );
}

fn prune_with_policy(
    dir: &Path,
    now: SystemTime,
    max_total_bytes: u64,
    ttl: Duration,
    keep_target: Option<&Path>,
    is_dead_root: impl Fn(&Path) -> bool,
) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    struct Candidate {
        stem: String,
        is_zst: bool,
        path: PathBuf,
        modified: SystemTime,
        size: u64,
    }
    let mut zst_stems: HashSet<String> = HashSet::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    for entry in read.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if name.contains(".tmp.") {
            if is_expired(modified, now, TMP_PRUNE_AGE) {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }
        if let Some(stem) = name.strip_suffix(".json.zst") {
            zst_stems.insert(stem.to_owned());
            candidates.push(Candidate {
                stem: stem.to_owned(),
                is_zst: true,
                path,
                modified,
                size: meta.len(),
            });
        } else if let Some(stem) = name.strip_suffix(".json") {
            candidates.push(Candidate {
                stem: stem.to_owned(),
                is_zst: false,
                path,
                modified,
                size: meta.len(),
            });
        }
    }

    let mut live: Vec<Candidate> = Vec::new();
    for c in candidates {
        let is_kept = keep_target.is_some_and(|k| k == c.path);
        if !c.is_zst && zst_stems.contains(&c.stem) {
            let _ = std::fs::remove_file(&c.path);
            continue;
        }
        if !is_kept && is_expired(c.modified, now, ttl) {
            let _ = std::fs::remove_file(&c.path);
            continue;
        }
        if !is_kept {
            match peek_root(&c.path, c.is_zst) {
                Some(root) if !is_dead_root(Path::new(&root)) => {}
                _ => {
                    let _ = std::fs::remove_file(&c.path);
                    continue;
                }
            }
        }
        live.push(c);
    }

    let mut total_bytes: u64 = live.iter().map(|c| c.size).sum();
    if live.len() <= MAX_DISK_FILES && total_bytes <= max_total_bytes {
        return;
    }
    // Oldest first; always keep `keep_target` last so freshly written files win mtime ties.
    live.sort_by(|a, b| {
        let a_kept = keep_target.is_some_and(|k| k == a.path);
        let b_kept = keep_target.is_some_and(|k| k == b.path);
        a_kept
            .cmp(&b_kept)
            .then_with(|| a.modified.cmp(&b.modified))
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut remaining = live.len();
    for c in live {
        if remaining <= MAX_DISK_FILES && total_bytes <= max_total_bytes {
            break;
        }
        if remaining == 1 && keep_target.is_some_and(|k| k == c.path) && c.size <= max_total_bytes {
            break;
        }
        let _ = std::fs::remove_file(&c.path);
        remaining -= 1;
        total_bytes = total_bytes.saturating_sub(c.size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(n: u64) -> Stamp {
        Stamp {
            mtime_ns: n,
            size: n,
        }
    }

    #[test]
    fn a_changed_stamp_misses_and_the_least_recently_used_go_first() {
        let mut cache = TagCache::new(10);
        for i in 0..10 {
            cache.insert(PathBuf::from(format!("/r/{i}")), stamp(i), None);
        }
        assert!(cache.get(Path::new("/r/0"), stamp(0)).is_some());
        assert!(cache.get(Path::new("/r/1"), stamp(99)).is_none());
        cache.insert(PathBuf::from("/r/new"), stamp(1), None);
        assert_eq!(cache.len(), 9);
        assert!(
            cache.get(Path::new("/r/0"), stamp(0)).is_some(),
            "recently used stays"
        );
        assert!(
            cache.get(Path::new("/r/1"), stamp(1)).is_none(),
            "oldest went"
        );
    }

    #[test]
    fn disk_entries_round_trip_and_refuse_escaping_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = Path::new("/work/repo");
        let tags = Some(Arc::new(FileTags::default()));
        store(
            dir.path(),
            root,
            vec![
                ("src/a.rs".into(), stamp(1), tags.clone()),
                ("../escape.rs".into(), stamp(2), None),
            ],
            &|_| false,
        );
        let loaded = load(dir.path(), root);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].0, root.join("src/a.rs"));
        assert!(load(dir.path(), Path::new("/work/other")).is_empty());
        for i in 0..40 {
            store(
                dir.path(),
                Path::new(&format!("/r{i}")),
                Vec::new(),
                &|_| false,
            );
        }
        assert!(std::fs::read_dir(dir.path()).unwrap().count() <= MAX_DISK_FILES);
    }

    #[test]
    fn zstd_compression_ttl_and_dead_worktree_pruning() {
        let cache_dir = tempfile::tempdir().unwrap();
        let live_repo = tempfile::tempdir().unwrap();
        let dead_repo = tempfile::tempdir().unwrap();
        let dead_path = dead_repo.path().to_path_buf();

        let tags = Some(Arc::new(FileTags::default()));
        store(
            cache_dir.path(),
            live_repo.path(),
            vec![("src/lib.rs".into(), stamp(1), tags.clone())],
            &|_| false,
        );
        store(
            cache_dir.path(),
            &dead_path,
            vec![("src/dead.rs".into(), stamp(2), tags.clone())],
            &|_| false,
        );

        // New cache files must be zstd-compressed (.json.zst), not uncompressed .json.
        let zst_files: Vec<_> = std::fs::read_dir(cache_dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(".json.zst"))
            .collect();
        assert_eq!(zst_files.len(), 2, "expected 2 .json.zst cache files");
        let raw = std::fs::read(&zst_files[0]).unwrap();
        assert_eq!(
            &raw[..4],
            &[0x28, 0xB5, 0x2F, 0xFD],
            "expected zstd frame magic"
        );

        // Delete dead_repo from disk and trigger a store on live_repo -> dead worktree pruned.
        drop(dead_repo);
        assert!(!dead_path.exists());
        store(
            cache_dir.path(),
            live_repo.path(),
            vec![("src/lib.rs".into(), stamp(3), tags)],
            &|_| false,
        );
        let remaining: Vec<_> = std::fs::read_dir(cache_dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        assert_eq!(
            remaining.len(),
            1,
            "dead worktree cache must be pruned: {remaining:?}"
        );

        // Backdate the live cache file past 7-day TTL -> load must ignore and remove it.
        let old_time =
            std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 60 * 60);
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(&remaining[0])
            .unwrap();
        f.set_modified(old_time).unwrap();
        drop(f);
        assert!(
            load(cache_dir.path(), live_repo.path()).is_empty(),
            "entries older than 7 days must expire"
        );
        assert!(
            !remaining[0].exists(),
            "expired cache file must be removed on load"
        );
    }

    #[test]
    fn legacy_uncompressed_json_loads_and_migrates_to_zstd_on_store() {
        let cache_dir = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let legacy = legacy_disk_path(cache_dir.path(), repo.path());
        let file = DiskFile {
            version: EXTRACTOR_VERSION,
            root: repo.path().to_string_lossy().into_owned(),
            entries: vec![DiskEntry {
                path: "src/legacy.rs".into(),
                stamp: stamp(7),
                tags: Some(FileTags::default()),
            }],
        };
        std::fs::write(&legacy, serde_json::to_vec(&file).unwrap()).unwrap();

        let loaded = load(cache_dir.path(), repo.path());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].0, repo.path().join("src/legacy.rs"));

        // Next store compresses to .json.zst and removes the legacy .json file.
        store(
            cache_dir.path(),
            repo.path(),
            vec![(
                "src/new.rs".into(),
                stamp(8),
                Some(Arc::new(FileTags::default())),
            )],
            &|_| true,
        );
        assert!(!legacy.exists(), "legacy .json must be removed on store");
        assert!(disk_path(cache_dir.path(), repo.path()).exists());
        let after = load(cache_dir.path(), repo.path());
        assert_eq!(after.len(), 2);
    }

    #[test]
    fn lru_eviction_enforces_128mib_cap_and_7d_ttl_constants() {
        assert_eq!(MAX_TOTAL_DISK_BYTES, 128 * 1024 * 1024);
        assert_eq!(DISK_TTL, Duration::from_secs(7 * 24 * 60 * 60));

        let cache_dir = tempfile::tempdir().unwrap();
        let r1 = tempfile::tempdir().unwrap();
        let r2 = tempfile::tempdir().unwrap();
        let r3 = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let mut sizes = Vec::new();
        for (idx, repo) in [&r1, &r2, &r3].iter().enumerate() {
            let entries: Vec<_> = (0..64)
                .map(|j| {
                    (
                        format!("src/file_{idx}_{j}.rs"),
                        stamp((idx * 100 + j) as u64),
                        Some(Arc::new(FileTags::default())),
                    )
                })
                .collect();
            store(cache_dir.path(), repo.path(), entries, &|_| false);
            let p = disk_path(cache_dir.path(), repo.path());
            let mtime = now - Duration::from_secs(((3 - idx) * 60) as u64);
            let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
            f.set_modified(mtime).unwrap();
            sizes.push(std::fs::metadata(&p).unwrap().len());
        }
        // Cap to fit only r2 + r3, forcing r1 (oldest) to be evicted.
        let cap = sizes[1] + sizes[2];
        let keep = disk_path(cache_dir.path(), r3.path());
        prune_with_policy(
            cache_dir.path(),
            now,
            cap,
            DISK_TTL,
            Some(&keep),
            root_is_dead,
        );
        assert!(
            !disk_path(cache_dir.path(), r1.path()).exists(),
            "oldest cache entry must be evicted under LRU byte cap"
        );
        assert!(disk_path(cache_dir.path(), r2.path()).exists());
        assert!(disk_path(cache_dir.path(), r3.path()).exists());
    }

    #[test]
    fn peek_root_decodes_escapes_and_corrupt_zst_never_falls_back_to_stale_legacy() {
        let escaped =
            br#"{"version":1,"root":"C:\\work\\repo \"quoted\"","entries":[{"path":"a.rs"}]}"#;
        assert_eq!(
            peek_root_from_prefix(escaped).as_deref(),
            Some(r#"C:\work\repo "quoted""#)
        );

        let cache_dir = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let legacy = legacy_disk_path(cache_dir.path(), repo.path());
        let zst = disk_path(cache_dir.path(), repo.path());
        let file = DiskFile {
            version: EXTRACTOR_VERSION,
            root: repo.path().to_string_lossy().into_owned(),
            entries: vec![DiskEntry {
                path: "src/stale.rs".into(),
                stamp: stamp(1),
                tags: None,
            }],
        };
        std::fs::write(&legacy, serde_json::to_vec(&file).unwrap()).unwrap();
        std::fs::write(&zst, b"not valid zstd").unwrap();

        assert!(
            load(cache_dir.path(), repo.path()).is_empty(),
            "corrupt .json.zst must not fall back to stale legacy .json"
        );
        assert!(!zst.exists(), "corrupt .json.zst must be removed");
        assert!(!legacy.exists(), "superseded legacy .json must be removed");
    }
}
