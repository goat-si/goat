//! The skills of each root, kept between listings.
//!
//! Reading a root opens, hashes and parses every SKILL.md in it. A listing takes a root from memory
//! only while the root's [Print] still matches what is on disk, so a skill written just before the
//! listing is always in it. [super::catalog_watch] reads changed roots again on its own and tells
//! the listeners, which keep a copy of the skills outside this crate.
//!
//! Only listings use this. The text of a skill that goes into a turn is read from disk when the turn
//! is made, and a turn already made never changes.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::catalog_watch::Watch;
use super::scan::{RootKey, ScannedSkill, read_skill, walk};
use super::{DiscoveredSkillRoot, MAX_FILE};

/// Roots kept; the one listed longest ago goes first.
const MAX_ROOTS: usize = 128;
/// A file changed this close to its read may change again without a new time stamp, so what was
/// read is not served from memory yet.
const SETTLE: Duration = Duration::from_secs(2);

struct CachedRoot {
    skills: Arc<Vec<ScannedSkill>>,
    /// The folders below the root that hold them.
    containers: Vec<PathBuf>,
    /// None when what was read may not be served again (see [SETTLE]).
    print: Option<Print>,
    /// What the listeners know of this root.
    told: Vec<(String, String)>,
    used: u64,
}

type Listener = Arc<dyn Fn() + Send + Sync>;

/// The kept roots and their watcher. The watcher's thread holds only [Kept], never the catalog, so
/// dropping the last handle ends the thread before it returns (see [Watch::stop] for a listener's).
#[derive(Default)]
pub(super) struct Catalog {
    pub(super) kept: Arc<Kept>,
    watch: Mutex<Watch>,
}

/// What listings and the watcher's thread share: the cached roots and the listeners for changes.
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
    /// The skills of the roots, in root order, from memory where nothing changed. Roots that do not
    /// exist are watched for, and have no skills.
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
    /// Reads one root and keeps it. True when its folders differ from what was kept, so the watcher
    /// has to look at them again.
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

    /// The watcher saw a change under these roots: reads them again whatever their print says, and
    /// tells the listeners when a skill came, went or changed.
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

    /// The skills of a root that are folders.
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

/// Reads every skill of a root, the shallow ones first and in name order. A root outside its
/// confinement folder, and a SKILL.md that is a link or leads out of its folder, give nothing.
fn scan(key: &RootKey) -> (Vec<ScannedSkill>, Vec<PathBuf>) {
    let found = walk(key);
    let skills = found.skills.into_iter();
    let skills = skills.filter_map(|(folder, dir)| read_skill(key, folder, dir, MAX_FILE));
    (skills.collect(), found.containers)
}

/// What tells two states of a root apart without reading its files: where it really is, and the
/// identity, size and times of each folder or file that counts (the link itself and its target) and of
/// the SKILL.md in it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Print {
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
    /// None when the root cannot be told apart safely: it is not there, a file changed a moment ago,
    /// or the system has no change time (Windows), where every listing reads the files.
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
            // A folder always has a stamp where the system gives one.
            stamps[0]?;
            if stamps.iter().flatten().any(|s| s.changed >= settled) {
                return None;
            }
            folders.push((dir, stamps));
        }
        Some(Self { real, folders })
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
