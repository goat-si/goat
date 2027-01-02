//! Reuse listings only while [Print] matches disk. [super::catalog_watch] refreshes changed roots
//! and notifies listeners. Turns always read fresh text from disk.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::catalog_watch::Watch;
use super::code_scanner::SCANNER_VERSION;
use super::scan::{RootKey, ScannedSkill, read_skill, walk};
use super::{DiscoveredSkillRoot, MAX_FILE};

/// Roots kept; the one listed longest ago goes first.
const MAX_ROOTS: usize = 128;
/// Recent writes can share a timestamp, so wait before reusing a listing.
const SETTLE: Duration = Duration::from_secs(2);

struct CachedRoot {
    skills: Arc<Vec<ScannedSkill>>,
    containers: Vec<PathBuf>,
    /// None when what was read may not be served again (see [SETTLE]).
    print: Option<Print>,
    /// What the listeners know of this root.
    told: Vec<(String, String)>,
    used: u64,
}

type Listener = Arc<dyn Fn() + Send + Sync>;

/// The watcher owns only [Kept] so dropping the last catalog handle stops it.
#[derive(Default)]
pub(super) struct Catalog {
    pub(super) kept: Arc<Kept>,
    watch: Mutex<Watch>,
}

#[derive(Default)]
pub(super) struct Kept {
    roots: Mutex<HashMap<RootKey, CachedRoot>>,
    clock: AtomicU64,
    listeners: Mutex<Vec<Listener>>,
    #[cfg(test)]
    pub(super) scans: AtomicU64,
    #[cfg(test)]
    pub(super) wakeups: AtomicU64,
}

impl std::fmt::Debug for Catalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Catalog")
            .field("roots", &lock(&self.kept.roots).len())
            .finish_non_exhaustive()
    }
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Catalog {
    /// List in root order and watch for missing roots.
    pub(super) fn skills_of(&self, roots: &[DiscoveredSkillRoot]) -> Vec<Arc<Vec<ScannedSkill>>> {
        let mut new = false;
        let skills = roots
            .iter()
            .map(|root| {
                let key = RootKey::of(root);
                let print = Print::of(&key);
                {
                    let mut cached = lock(&self.kept.roots);
                    if let Some(entry) = cached.get_mut(&key)
                        && entry.print == print
                        && print.is_some()
                    {
                        entry.used = self.kept.clock.fetch_add(1, Ordering::Relaxed);
                        return entry.skills.clone();
                    }
                }
                let (skills, changed) = self.kept.read(&key, print);
                new |= changed;
                skills
            })
            .collect();
        if new {
            lock(&self.watch).follow(&self.kept);
        }
        skills
    }
}

impl Drop for Catalog {
    fn drop(&mut self) {
        lock(&self.watch).stop();
    }
}

impl Kept {
    /// Return true if the watcher must refresh its folder list.
    fn read(&self, key: &RootKey, print: Option<Print>) -> (Arc<Vec<ScannedSkill>>, bool) {
        #[cfg(test)]
        self.scans.fetch_add(1, Ordering::Relaxed);
        let (skills, containers) = scan(key);
        let skills = Arc::new(skills);
        let mut roots = lock(&self.roots);
        let used = self.clock.fetch_add(1, Ordering::Relaxed);
        let changed = match roots.get_mut(key) {
            Some(entry) => {
                let same = entry
                    .skills
                    .iter()
                    .map(|s| &s.folder)
                    .eq(skills.iter().map(|s| &s.folder))
                    && entry.containers == containers;
                entry.containers = containers;
                entry.skills = skills.clone();
                entry.print = print;
                entry.used = used;
                !same
            }
            None => {
                roots.insert(
                    key.clone(),
                    CachedRoot {
                        told: summary(&skills),
                        skills: skills.clone(),
                        containers,
                        print,
                        used,
                    },
                );
                true
            }
        };
        while roots.len() > MAX_ROOTS {
            let oldest = roots
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(oldest) => roots.remove(&oldest),
                None => break,
            };
        }
        (skills, changed)
    }

    /// Ignore cached prints after events. Notify listeners only of skill changes.
    pub(super) fn reload(&self, keys: &[RootKey]) {
        let mut changed = false;
        for key in keys {
            let print = Print::of(key);
            let (skills, _) = self.read(key, print);
            let now = summary(&skills);
            if let Some(entry) = lock(&self.roots).get_mut(key)
                && entry.told != now
            {
                entry.told = now;
                changed = true;
            }
        }
        if changed {
            let listeners = lock(&self.listeners).clone();
            for listener in listeners {
                listener();
            }
        }
    }

    pub(super) fn listen(&self, listener: Listener) {
        lock(&self.listeners).push(listener);
    }

    pub(super) fn keys(&self) -> Vec<RootKey> {
        lock(&self.roots).keys().cloned().collect()
    }

    pub(super) fn folders(&self, key: &RootKey) -> Vec<PathBuf> {
        let skills = lock(&self.roots).get(key).map(|entry| entry.skills.clone());
        let dirs = skills
            .iter()
            .flat_map(|skills| skills.iter().map(|s| &s.dir));
        dirs.filter(|dir| dir.is_dir()).cloned().collect()
    }

    /// The folders below a root where a skill may come or go.
    pub(super) fn containers(&self, key: &RootKey) -> Vec<PathBuf> {
        let roots = lock(&self.roots);
        roots
            .get(key)
            .map_or_else(Vec::new, |entry| entry.containers.clone())
    }
}

fn summary(skills: &[ScannedSkill]) -> Vec<(String, String)> {
    skills
        .iter()
        .map(|s| (s.folder.clone(), s.content_hash.clone()))
        .collect()
}

/// Scan shallowest first by name, rejecting root escapes and linked or escaping guides.
fn scan(key: &RootKey) -> (Vec<ScannedSkill>, Vec<PathBuf>) {
    let found = walk(key);
    let skills = found.skills.into_iter();
    let skills = skills.filter_map(|(folder, dir)| read_skill(key, folder, dir, MAX_FILE));
    (skills.collect(), found.containers)
}

/// Compare real paths, scanner version, and metadata for folders, links, targets and guides.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Print {
    scanner_version: u32,
    real: PathBuf,
    folders: Vec<(PathBuf, [Option<Stamp>; 3])>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    /// Nanoseconds since 1970.
    modified: i128,
    changed: i128,
}

impl Print {
    /// Skip reuse for missing or unsettled roots and systems without change times.
    fn of(key: &RootKey) -> Option<Self> {
        let settled = SystemTime::now()
            .checked_sub(SETTLE)?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        let settled = i128::try_from(settled).ok()?;
        let real = key.real()?;
        let mut folders = Vec::new();
        for dir in walk(key).seen {
            let stamps = [
                stamp(fs::symlink_metadata(&dir)),
                stamp(fs::metadata(&dir)),
                stamp(fs::symlink_metadata(dir.join("SKILL.md"))),
            ];
            stamps[0]?;
            if stamps.iter().flatten().any(|s| s.changed >= settled) {
                return None;
            }
            folders.push((dir, stamps));
        }
        Some(Self {
            scanner_version: SCANNER_VERSION,
            real,
            folders,
        })
    }
}

#[cfg(unix)]
fn stamp(meta: std::io::Result<fs::Metadata>) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let meta = meta.ok()?;
    let nanos = |seconds: i64, nanos: i64| i128::from(seconds) * 1_000_000_000 + i128::from(nanos);
    Some(Stamp {
        device: meta.dev(),
        inode: meta.ino(),
        size: meta.size(),
        modified: nanos(meta.mtime(), meta.mtime_nsec()),
        changed: nanos(meta.ctime(), meta.ctime_nsec()),
    })
}

#[cfg(not(unix))]
fn stamp(_meta: std::io::Result<fs::Metadata>) -> Option<Stamp> {
    None
}

/// The real path of `path` when it lies inside the real path of the root it belongs to.
pub(super) fn real_inside(path: &Path, root: &Path) -> Option<PathBuf> {
    let real = fs::canonicalize(path).ok()?;
    real.starts_with(root).then_some(real)
}
