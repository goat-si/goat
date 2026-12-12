//! The parsed-tag cache: in memory, keyed by absolute path and checked against the file's
//! (mtime, size) stamp, least recently used entries dropped past its capacity; and optionally a
//! bounded disk copy per workspace root, so a restarted host does not parse a warm tree again.
//!
//! A cached `None` is a file the map does not read (binary, minified, unreadable).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::extract::FileTags;
use crate::walk::Stamp;

/// Bumped whenever extraction changes, so older disk caches are ignored.
pub(crate) const EXTRACTOR_VERSION: u32 = 1;
/// Largest disk cache file written.
const MAX_DISK_BYTES: usize = 64 * 1024 * 1024;
/// Most disk cache files kept (one per root); the oldest go first.
const MAX_DISK_FILES: usize = 32;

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

fn disk_path(dir: &Path, root: &Path) -> PathBuf {
    dir.join(format!(
        "{:016x}.json",
        fnv1a(root.to_string_lossy().as_bytes())
    ))
}

/// The saved file of `root` when it is of this version and this root.
fn read_file(dir: &Path, root: &Path) -> Option<DiskFile> {
    let bytes = std::fs::read(disk_path(dir, root)).ok()?;
    let file = serde_json::from_slice::<DiskFile>(&bytes).ok()?;
    (file.version == EXTRACTOR_VERSION && file.root == root.to_string_lossy()).then_some(file)
}

/// The disk entries saved for `root` (none when missing, unreadable, of another version or root).
pub(crate) fn load(dir: &Path, root: &Path) -> Vec<(PathBuf, Stamp, Tags)> {
    let Some(file) = read_file(dir, root) else {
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

/// Saves `entries` (root-relative) as `root`'s disk cache, privately and atomically, then keeps
/// the folder to its newest [MAX_DISK_FILES] files. A saved entry this walk did not see stays when
/// `keep` says so (outside a scoped walk's folder, or after a truncated walk). Best effort: a
/// failed write only costs a parse.
pub(crate) fn store(
    dir: &Path,
    root: &Path,
    entries: Vec<(String, Stamp, Tags)>,
    keep: &dyn Fn(&str) -> bool,
) {
    let seen: HashSet<&str> = entries.iter().map(|(path, _, _)| path.as_str()).collect();
    let kept: Vec<DiskEntry> = read_file(dir, root)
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
    let Ok(bytes) = serde_json::to_vec(&file) else {
        return;
    };
    if bytes.len() > MAX_DISK_BYTES || create_private_dir(dir).is_err() {
        return;
    }
    let target = disk_path(dir, root);
    let temp = target.with_extension(format!("json.tmp.{}", std::process::id()));
    if write_private(&temp, &bytes).is_err() || std::fs::rename(&temp, &target).is_err() {
        let _ = std::fs::remove_file(&temp);
        return;
    }
    prune(dir);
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

fn prune(dir: &Path) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = read
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= MAX_DISK_FILES {
        return;
    }
    files.sort();
    let excess = files.len() - MAX_DISK_FILES;
    for (_, path) in files.into_iter().take(excess) {
        let _ = std::fs::remove_file(path);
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
}
