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

use goat2_contracts::is_valid_skill_folder_name;

use super::catalog_watch::Watch;
use super::disk::{is_safe_skill_file, read_skill_meta_nofollow};
use super::frontmatter::{SkillFrontmatter, parse_skill_frontmatter};
use super::{DiscoveredSkillRoot, read_entries_lenient};

/// Roots kept; the one listed longest ago goes first.
const MAX_ROOTS: usize = 128;
/// A file changed this close to its read may change again without a new time stamp, so what was
/// read is not served from memory yet.
const SETTLE: Duration = Duration::from_secs(2);

/// One skill of a root, as read from disk.
#[derive(Debug)]
pub(super) struct ScannedSkill {
    pub(super) folder: String,
    pub(super) dir: PathBuf,
    pub(super) realpath: String,
    pub(super) content_hash: String,
    pub(super) frontmatter: SkillFrontmatter,
}

/// A root as a listing asks for it: its path and the folder it must stay in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct RootKey {
    pub(super) path: PathBuf,
    pub(super) confinement: Option<PathBuf>,
}

impl RootKey {
    pub(super) fn of(root: &DiscoveredSkillRoot) -> Self {
        Self {
            path: root.path.clone(),
            confinement: root.confinement_root.clone(),
        }
    }

    /// The real path of the root, when it exists and lies inside its confinement folder.
    pub(super) fn real(&self) -> Option<PathBuf> {
        let real = fs::canonicalize(&self.path).ok()?;
        match &self.confinement {
            Some(boundary) => real
                .starts_with(fs::canonicalize(boundary).ok()?)
                .then_some(real),
            None => Some(real),
        }
    }
}

struct CachedRoot {
    skills: Arc<Vec<ScannedSkill>>,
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
        let skills = Arc::new(scan(key));
        let mut roots = lock(&self.roots);
        let used = self.clock.fetch_add(1, Ordering::Relaxed);
        let changed = match roots.get_mut(key) {
            Some(entry) => {
                let same = entry
                    .skills
                    .iter()
                    .map(|s| &s.folder)
                    .eq(skills.iter().map(|s| &s.folder));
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

    /// The folders that hold a root's skills.
    pub(super) fn folders(&self, key: &RootKey) -> Vec<PathBuf> {
        lock(&self.roots)
            .get(key)
            .map(|entry| entry.skills.iter().map(|s| s.dir.clone()).collect())
            .unwrap_or_default()
    }
}

fn summary(skills: &[ScannedSkill]) -> Vec<(String, String)> {
    skills
        .iter()
        .map(|s| (s.folder.clone(), s.content_hash.clone()))
        .collect()
}

/// Reads every valid skill folder of a root, in name order. A root outside its confinement folder,
/// and a SKILL.md that is a link or leads out of its folder, give nothing.
fn scan(key: &RootKey) -> Vec<ScannedSkill> {
    if key.real().is_none() {
        return Vec::new();
    }
    let confinement = key.confinement.as_deref();
    let mut entries = read_entries_lenient(&key.path);
    entries.sort();
    entries
        .into_iter()
        .filter_map(|folder| {
            if !is_valid_skill_folder_name(&folder) {
                return None;
            }
            let dir = key.path.join(&folder);
            if dir.parent() != Some(key.path.as_path()) || !is_safe_skill_file(&dir, confinement) {
                return None;
            }
            let meta = read_skill_meta_nofollow(&dir, confinement).ok()?;
            Some(ScannedSkill {
                folder,
                dir,
                realpath: meta.realpath,
                content_hash: meta.content_hash,
                frontmatter: parse_skill_frontmatter(&meta.head_text),
            })
        })
        .collect()
}

/// What tells two states of a root apart without reading its files: where it really is, and the
/// identity, size and times of each skill folder (the link itself and its target) and SKILL.md.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Print {
    real: PathBuf,
    folders: Vec<(String, [Option<Stamp>; 3])>,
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
        let mut entries = read_entries_lenient(&key.path);
        entries.sort();
        let mut folders = Vec::with_capacity(entries.len());
        for folder in entries {
            if !is_valid_skill_folder_name(&folder) {
                continue;
            }
            let dir = key.path.join(&folder);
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
            folders.push((folder, stamps));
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
