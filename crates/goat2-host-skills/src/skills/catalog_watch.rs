//! One thread per catalog debounces filesystem events without polling.
//! Only a new listing detects changes to link targets outside the root.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use notify::event::Flag;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::catalog::{Kept, real_inside};
use super::scan::RootKey;

const DEBOUNCE: Duration = Duration::from_millis(250);
/// Longest wait after the first change, however many follow.
const MAX_WAIT: Duration = Duration::from_secs(2);
/// Folders watched at once. Past it, changes are seen by the next listing.
const MAX_WATCHED: usize = 512;

pub(super) enum Message {
    Follow,
    /// Something changed at these paths; none means anywhere.
    Changed(Vec<PathBuf>),
    Stop,
}

#[derive(Default)]
pub(super) enum Watch {
    #[default]
    NotStarted,
    Running {
        tx: mpsc::Sender<Message>,
        thread: JoinHandle<()>,
    },
    /// The system gives no watcher (its limit is reached): listings still compare the files.
    Unavailable,
}

impl Watch {
    pub(super) fn follow(&mut self, kept: &Arc<Kept>) {
        if matches!(self, Self::NotStarted) {
            *self = match start(kept.clone()) {
                Ok((tx, thread)) => Self::Running { tx, thread },
                Err(why) => {
                    tracing::debug!(%why, "skill folders are not watched");
                    Self::Unavailable
                }
            };
        }
        if let Self::Running { tx, .. } = self {
            let _ = tx.send(Message::Follow);
        }
    }

    pub(super) fn stop(&mut self) {
        if let Self::Running { tx, thread } = std::mem::replace(self, Self::Unavailable) {
            let _ = tx.send(Message::Stop);
            // A listener runs on the thread and can drop the last handle on the catalog there.
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}

fn start(
    kept: Arc<Kept>,
) -> Result<(mpsc::Sender<Message>, JoinHandle<()>), Box<dyn std::error::Error>> {
    let (tx, rx) = mpsc::channel();
    let places: Arc<RwLock<Vec<Place>>> = Arc::default();
    let (events, seen) = (tx.clone(), places.clone());
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let places = seen.read().unwrap_or_else(|p| p.into_inner());
        let changed = match event {
            Ok(event) => relevant(&event, &places),
            // An overflow or a lost watch: anything may have changed.
            Err(_) => Some(Vec::new()),
        };
        if let Some(paths) = changed {
            let _ = events.send(Message::Changed(paths));
        }
    })?;
    let thread = std::thread::Builder::new()
        .name("skill-watch".into())
        .spawn(move || run(&kept, &rx, watcher, &places))?;
    Ok((tx, thread))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    key: RootKey,
    /// Watch the real root, its name in the real parent and nested skill containers.
    paths: Vec<PathBuf>,
    /// Where its skill folders really are, when that is elsewhere inside the root.
    folders: Vec<PathBuf>,
}

impl Place {
    fn of(key: &RootKey, kept: &Kept) -> Self {
        let mut paths: Vec<PathBuf> = key.real().into_iter().collect();
        if let Some(parent) = parent_of(key)
            && let Some(name) = key.path.file_name()
        {
            let entry = parent.join(name);
            if !paths.contains(&entry) {
                paths.push(entry);
            }
        }
        if let Some(root) = key.real() {
            let containers = kept.containers(key);
            paths.extend(containers.iter().filter_map(|c| real_inside(c, &root)));
        }
        let folders = key.real().map_or_else(Vec::new, |root| {
            let folders = kept.folders(key);
            folders
                .iter()
                .filter_map(|folder| real_inside(folder, &root))
                .filter(|real| real.parent() != Some(root.as_path()))
                .collect()
        });
        Self {
            key: key.clone(),
            paths,
            folders,
        }
    }

    fn touched_by(&self, path: &Path) -> bool {
        let skill_file = |rest: &Path| rest.as_os_str().is_empty() || rest == "SKILL.md";
        self.paths.iter().any(|root| {
            path.strip_prefix(root).is_ok_and(|rest| {
                let mut parts = rest.components();
                parts.next();
                skill_file(parts.as_path())
            })
        }) || self
            .folders
            .iter()
            .any(|folder| path.strip_prefix(folder).is_ok_and(skill_file))
    }
}

/// Watching the data directory wakes the host on every database or runtime write.
fn is_high_churn_data_dir(dir: &Path) -> bool {
    const MARKERS: [&str; 5] = [
        "store.lock",
        "threads.sqlite",
        "threads.sqlite-wal",
        "search.sqlite",
        "host.json",
    ];
    MARKERS.iter().any(|name| dir.join(name).exists())
}

fn ends_with_ascii_ci(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len()
        && s.is_char_boundary(s.len() - suffix.len())
        && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Match dotted suffixes only. Hyphenated names such as `sqlite-wal` are valid skills.
fn is_sqlite_or_temp_noise(path: &Path) -> bool {
    const SUFFIXES: [&str; 16] = [
        ".sqlite-wal",
        ".sqlite-shm",
        ".sqlite-journal",
        ".sqlite3-wal",
        ".sqlite3-shm",
        ".sqlite3-journal",
        ".db-wal",
        ".db-shm",
        ".db-journal",
        ".db3-wal",
        ".db3-shm",
        ".db3-journal",
        ".sqlite",
        ".sqlite3",
        ".tmp",
        ".lock",
    ];
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    SUFFIXES.iter().any(|s| ends_with_ascii_ci(name, s))
}

/// Stay inside confinement. Watch a busy data directory only until its skill root appears.
fn parent_of(key: &RootKey) -> Option<PathBuf> {
    let parent = std::fs::canonicalize(key.path.parent()?).ok()?;
    if key.confinement.is_none() && key.real().is_some() && is_high_churn_data_dir(&parent) {
        return None;
    }
    match &key.confinement {
        Some(boundary) => parent
            .starts_with(std::fs::canonicalize(boundary).ok()?)
            .then_some(parent),
        None => Some(parent),
    }
}

/// Ignore reads to prevent reloads from triggering themselves.
fn relevant(event: &notify::Event, places: &[Place]) -> Option<Vec<PathBuf>> {
    if matches!(event.kind, EventKind::Access(_)) {
        return None;
    }
    if event.flag() == Some(Flag::Rescan) || event.paths.is_empty() {
        return Some(Vec::new());
    }
    if event.paths.iter().all(|path| is_sqlite_or_temp_noise(path)) {
        return None;
    }
    let paths: Vec<PathBuf> = event
        .paths
        .iter()
        .filter(|path| !is_sqlite_or_temp_noise(path))
        .filter(|path| places.iter().any(|place| place.touched_by(path)))
        .cloned()
        .collect();
    (!paths.is_empty()).then_some(paths)
}

fn run(
    kept: &Kept,
    rx: &mpsc::Receiver<Message>,
    mut watcher: RecommendedWatcher,
    places: &RwLock<Vec<Place>>,
) {
    let mut watched: BTreeSet<PathBuf> = BTreeSet::new();
    let mut pending: Option<Pending> = None;
    loop {
        let message = match &pending {
            None => match rx.recv() {
                Ok(message) => Some(message),
                Err(_) => return,
            },
            Some(p) => match rx.recv_timeout(p.due().saturating_duration_since(Instant::now())) {
                Ok(message) => Some(message),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
        };
        #[cfg(test)]
        kept.wakeups
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        match message {
            Some(Message::Stop) => return,
            Some(Message::Follow) => {
                let new = follow(kept, &mut watcher, &mut watched, places);
                reread(&mut pending, new);
            }
            Some(Message::Changed(paths)) => match &mut pending {
                Some(p) => p.add(paths),
                None => pending.insert(Pending::now()).add(paths),
            },
            None => {
                let Some(p) = pending.take() else { continue };
                // A folder that was itself replaced has lost its watch, though its path is the same.
                let lost: Vec<PathBuf> = watched
                    .iter()
                    .filter(|w| p.anywhere || p.paths.iter().any(|path| w.starts_with(path)))
                    .cloned()
                    .collect();
                for path in lost {
                    let _ = watcher.unwatch(&path);
                    watched.remove(&path);
                }
                let keys = p.roots(&places.read().unwrap_or_else(|p| p.into_inner()));
                kept.reload(&keys);
                let new = follow(kept, &mut watcher, &mut watched, places);
                reread(&mut pending, new);
            }
        }
    }
}

/// Reread once to catch writes between scanning a folder and registering its watch.
fn reread(pending: &mut Option<Pending>, new: Vec<PathBuf>) {
    if new.is_empty() {
        return;
    }
    pending.get_or_insert_with(Pending::now).again.extend(new);
}

struct Pending {
    first: Instant,
    last: Instant,
    paths: Vec<PathBuf>,
    anywhere: bool,
    /// Keep new watches during rereads or each reread will trigger another.
    again: Vec<PathBuf>,
}

impl Pending {
    fn now() -> Self {
        let now = Instant::now();
        Self {
            first: now,
            last: now,
            paths: Vec::new(),
            anywhere: false,
            again: Vec::new(),
        }
    }

    fn add(&mut self, paths: Vec<PathBuf>) {
        self.last = Instant::now();
        self.anywhere |= paths.is_empty();
        for path in paths {
            if !self.paths.contains(&path) {
                self.paths.push(path);
            }
        }
        if self.paths.len() > MAX_WATCHED {
            self.anywhere = true;
            self.paths.clear();
        }
    }

    fn due(&self) -> Instant {
        (self.last + DEBOUNCE).min(self.first + MAX_WAIT)
    }

    fn roots(&self, places: &[Place]) -> Vec<RootKey> {
        places
            .iter()
            .filter(|place| {
                let mut changed = self.paths.iter().chain(&self.again);
                self.anywhere || changed.any(|path| place.touched_by(path))
            })
            .map(|place| place.key.clone())
            .collect()
    }
}

fn follow(
    kept: &Kept,
    watcher: &mut RecommendedWatcher,
    watched: &mut BTreeSet<PathBuf>,
    places: &RwLock<Vec<Place>>,
) -> Vec<PathBuf> {
    let keys = kept.keys();
    let mut wanted: BTreeSet<PathBuf> = BTreeSet::new();
    // Roots before skill folders, so the limit costs edits before it costs added skills.
    for key in keys.iter().filter(|key| may_watch(key)) {
        let root = key.real();
        let containers = kept.containers(key).into_iter();
        let inside = containers.filter_map(|c| real_inside(&c, root.as_deref()?));
        let found: Vec<PathBuf> = root
            .clone()
            .into_iter()
            .chain(parent_of(key))
            .chain(inside)
            .collect();
        for path in found {
            if wanted.len() < MAX_WATCHED {
                wanted.insert(path);
            }
        }
    }
    for key in keys.iter().filter(|key| may_watch(key)) {
        if let Some(root) = key.real() {
            for folder in kept.folders(key) {
                if wanted.len() >= MAX_WATCHED {
                    break;
                }
                wanted.extend(real_inside(&folder, &root));
            }
        }
    }
    *places.write().unwrap_or_else(|p| p.into_inner()) =
        keys.iter().map(|key| Place::of(key, kept)).collect();
    let gone: Vec<PathBuf> = watched.difference(&wanted).cloned().collect();
    let new: Vec<PathBuf> = wanted.difference(watched).cloned().collect();
    if gone.is_empty() && new.is_empty() {
        return new;
    }
    let mut added = Vec::with_capacity(new.len());
    // One batch: macOS restarts its event stream on every change of the set.
    let mut set = watcher.paths_mut();
    for path in gone {
        let _ = set.remove(&path);
        watched.remove(&path);
    }
    for path in new {
        match set.add(&path, RecursiveMode::NonRecursive) {
            Ok(()) => {
                watched.insert(path.clone());
                added.push(path);
            }
            Err(why) => tracing::debug!(%why, "a skill folder is not watched"),
        }
    }
    if let Err(why) = set.commit() {
        tracing::debug!(%why, "skill folders are not watched");
        // Tried again at the next change of the set.
        for path in added.drain(..) {
            watched.remove(&path);
        }
    }
    added
}

/// On Windows a watch delays worktree deletion, so refresh workspace roots on listing.
fn may_watch(key: &RootKey) -> bool {
    !cfg!(windows) || key.confinement.is_none()
}
