//! Watching the folders a Files tab has open, and nothing else.
//!
//! GOAT v1 watched with Effect `fs.watch` plus a ready signal (`apps/server/src/fileWatchResync.ts` @
//! 916b5ccc1b2). PRD `part3/files.md` 4 narrows that to the folders the tree has open: the host
//! starts with no watch at all, one open folder costs one non-recursive OS watch however many tabs
//! show it, and closing the tab drops it.
//!
//! The platform part sits behind [WatchBackend]; [NotifyBackend] uses the `notify` crate, which picks
//! inotify on Linux, FSEvents on macOS and `ReadDirectoryChangesW` on Windows. Backend calls never run
//! while the hub's state lock is held: notify's macOS backend restarts its run loop inside `watch`,
//! and that loop's thread may be waiting on the state lock in the event handler.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use tokio::sync::mpsc;

/// What a backend reports.
#[derive(Debug, Clone)]
pub enum RawEvent {
    /// Paths an event touched, and what kind of change it was.
    Paths {
        paths: Vec<PathBuf>,
        kind: PathChange,
    },
    /// Events were lost; every watched folder may differ.
    Overflow,
}

/// What a path event changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathChange {
    /// Created, removed, renamed: the folder's listing may differ.
    Listing,
    /// A file's data was written: its folder's listing is the same, but the file (and its git
    /// status) differ, so the folder is reported too (an open viewer and the tree's colours follow;
    /// S14 on 956edd6: an append to an open file went unseen).
    Content,
    /// Only metadata (mode, times): nothing a subscriber shows, except an ignore file. Never reported
    /// otherwise, since reading a file can touch its times and an open viewer would read again forever.
    Metadata,
}

pub type Sink = Arc<dyn Fn(RawEvent) + Send + Sync>;

/// notify's FSEvents backend restarts its stream from "now" whenever the watched set changes
/// (notify 8.2 §fsevent.rs§ §run§), so events in that gap are lost: after a change every subscriber
/// is told to reread exactly its open folders (`Change::Dirs`, the same as a real change to each).
/// `Overflow` stays for real event loss the backend reports (a rescan flag, a dropped buffer).
pub const RESTART_LOSES_EVENTS: bool = cfg!(target_os = "macos");
/// How often a wanted folder that is gone is looked for again (only while one is missing).
pub const LOST_RETRY: std::time::Duration = if cfg!(any(test, feature = "test-support")) {
    std::time::Duration::from_millis(200)
} else {
    std::time::Duration::from_secs(2)
};
/// notify's Windows backend drops a buffer overflow (a zero-byte completion) without a rescan event
/// (notify 8.2 §windows.rs§ §handle_event§), so on Windows open folders are reread this often.
pub const PERIODIC_RESYNC: Option<std::time::Duration> = if cfg!(windows) {
    Some(std::time::Duration::from_secs(30))
} else {
    None
};

/// The platform seam: one non-recursive watch per canonical folder.
pub trait WatchBackend: Send {
    fn watch(&mut self, dir: &Path) -> io::Result<()>;
    fn unwatch(&mut self, dir: &Path) -> io::Result<()>;
    /// True when changing the watched set can lose events (notify's FSEvents backend restarts its
    /// stream from "now"); the hub then tells every subscriber to reread exactly its open folders.
    fn loses_events_on_change(&self) -> bool {
        false
    }
}

/// Makes the backend on the first watch, with the sink its events go to.
pub type BackendFactory = Box<dyn Fn(Sink) -> io::Result<Box<dyn WatchBackend>> + Send + Sync>;

use super::watch_poll::notify_err_to_io;
pub use super::watch_poll::{DEGRADED_POLL_INTERVAL, PollBackend, is_watch_limit_error};

/// The `notify` crate's recommended watcher for this platform.
pub struct NotifyBackend(notify::RecommendedWatcher);

fn ends_with_ascii_ci(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len()
        && s.is_char_boundary(s.len() - suffix.len())
        && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// SQLite WAL/SHM/journal sidecars mutate constantly while a host or local DB runs and never
/// change a user's open folder listing or editable file preview. Requires a SQLite DB extension
/// before `-wal`/`-shm`/`-journal` so ordinary workspace files/folders like `work-journal`,
/// `pg-wal`, or `ipc-shm` are never filtered out.
fn is_sqlite_sidecar(path: &Path) -> bool {
    const SUFFIXES: [&str; 12] = [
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
    ];
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| SUFFIXES.iter().any(|s| ends_with_ascii_ci(name, s)))
}

impl NotifyBackend {
    pub fn factory() -> BackendFactory {
        Box::new(|sink: Sink| {
            let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if let Ok(event) = res {
                    let raw = classify(event);
                    if matches!(&raw, RawEvent::Paths { paths, .. } if paths.is_empty()) {
                        return;
                    }
                    sink(raw);
                } else {
                    sink(RawEvent::Overflow);
                }
            })
            .map_err(notify_err_to_io)?;
            Ok(Box::new(NotifyBackend(watcher)) as Box<dyn WatchBackend>)
        })
    }
}

pub(super) fn classify(event: notify::Event) -> RawEvent {
    use notify::EventKind;
    use notify::event::{Flag, ModifyKind};
    if event.flag() == Some(Flag::Rescan) {
        return RawEvent::Overflow;
    }
    let listing = match event.kind {
        EventKind::Access(_) => {
            return RawEvent::Paths {
                paths: Vec::new(),
                kind: PathChange::Metadata,
            };
        }
        EventKind::Modify(ModifyKind::Data(_)) => PathChange::Content,
        EventKind::Modify(ModifyKind::Metadata(_)) => PathChange::Metadata,
        _ => PathChange::Listing,
    };
    let paths: Vec<PathBuf> = event
        .paths
        .into_iter()
        .filter(|path| !is_sqlite_sidecar(path))
        .collect();
    RawEvent::Paths {
        paths,
        kind: listing,
    }
}

impl WatchBackend for NotifyBackend {
    fn loses_events_on_change(&self) -> bool {
        RESTART_LOSES_EVENTS
    }
    fn watch(&mut self, dir: &Path) -> io::Result<()> {
        use notify::Watcher;
        // Register only a path that is still canonical: a folder on the way swapped for a link
        // would make the OS watch follow it outside the workspace.
        if std::fs::canonicalize(dir)?.as_path() != dir {
            return Err(io::Error::other(
                "the folder moved or is no longer canonical",
            ));
        }
        self.0
            .watch(dir, notify::RecursiveMode::NonRecursive)
            .map_err(notify_err_to_io)
    }
    fn unwatch(&mut self, dir: &Path) -> io::Result<()> {
        use notify::Watcher;
        self.0.unwatch(dir).map_err(notify_err_to_io)
    }
}

/// What a subscriber hears: relative folders that changed, or "read everything again".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Dirs(Vec<String>),
    Overflow,
    /// Watched folders that are gone and could not be watched again (yet): the subscriber reports them
    /// as not watched until they come back (then [Change::Dirs] names them).
    Missing(Vec<String>),
}

#[derive(Default)]
struct State {
    /// Canonical folder -> subscriber -> the relative names it knows that folder by.
    dirs: HashMap<PathBuf, HashMap<u64, HashSet<String>>>,
    subs: HashMap<u64, mpsc::UnboundedSender<Change>>,
    /// Watched folders that were removed or renamed: the OS dropped their watch, so the next set
    /// that still wants them registers them again.
    lost: HashSet<PathBuf>,
    /// The re-arm worker's queue while an OS watcher runs ([WatchHub::rearm]).
    rearm: Option<std::sync::mpsc::Sender<PathBuf>>,
}

struct Backend {
    factory: BackendFactory,
    poll_factory: BackendFactory,
    live: Option<Box<dyn WatchBackend>>,
    /// True while the hub has degraded from native OS watches to bounded polling after an
    /// `EMFILE`/`ENOSPC` watch-limit failure.
    degraded_polling: bool,
    /// Folders the OS is watching now.
    actual: HashSet<PathBuf>,
    /// Their identity ([FolderId]) when registered, on Unix. An inotify watch follows the folder
    /// itself, so a watched folder moved by a rename of an unwatched folder above it keeps reporting
    /// from its new place; [WatchHub::moved] compares this identity with what the path holds now.
    ids: HashMap<PathBuf, FolderId>,
}

/// Device, inode and birth time (statx; None where the file system does not record it). The birth
/// time tells a folder deleted and made again from the one watched when the file system hands the
/// same inode number back (ext4 does so at once, fuck-powershell case ext4-inode-reuse).
type FolderId = (u64, u64, Option<std::time::SystemTime>);

#[cfg(unix)]
fn identity(path: &Path) -> Option<FolderId> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|m| (m.dev(), m.ino(), m.created().ok()))
}
#[cfg(not(unix))]
fn identity(_path: &Path) -> Option<FolderId> {
    None
}

/// One hub per host: OS watches shared by every subscription.
pub struct WatchHub {
    me: Weak<WatchHub>,
    state: Arc<Mutex<State>>,
    backend: Mutex<Backend>,
    next: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn dispatch(state: &Weak<Mutex<State>>, event: RawEvent) {
    let Some(state) = state.upgrade() else { return };
    let mut state = lock(&state);
    match event {
        RawEvent::Overflow => {
            for tx in state.subs.values() {
                let _ = tx.send(Change::Overflow);
            }
        }
        RawEvent::Paths { paths, kind } => {
            let listing = kind == PathChange::Listing;
            let mut hits: HashMap<u64, HashSet<String>> = HashMap::new();
            // No filesystem calls here: this runs under the state lock on the backend's thread.
            let mut rearm = Vec::new();
            for path in &paths {
                // Metadata matters only for the ignore file; content and listing changes reach the folder.
                let gitignore = path.file_name().is_some_and(|n| n == ".gitignore");
                if kind == PathChange::Metadata && !gitignore {
                    continue;
                }
                // A lost folder made again (its parent's event names it): register it again now.
                if listing && state.lost.contains(path) {
                    rearm.push(path.clone());
                }
                let parent = path.parent();
                for (dir, subs) in &state.dirs {
                    let affected = Some(dir.as_path()) == parent
                        // An ignore file changes the labels of every open folder below it.
                        || (gitignore && parent.is_some_and(|p| dir.starts_with(p)))
                        // The watched folder itself, or one above it, was removed or renamed.
                        || (listing && dir.starts_with(path));
                    if !affected {
                        continue;
                    }
                    for (sub, rels) in subs {
                        hits.entry(*sub).or_default().extend(rels.iter().cloned());
                    }
                    // The folder itself was removed, renamed or replaced (an atomic rename leaves a
                    // new folder at the same path): its OS watch may be gone or follow the old one.
                    // inotify also drops the watches of every folder below a moved one (notify 8.2
                    // inotify.rs MOVED_FROM), so open folders below it are re-armed and reread too.
                    if listing && dir.starts_with(path) {
                        rearm.push(dir.clone());
                    }
                }
            }
            for dir in &rearm {
                state.lost.insert(dir.clone());
                if let Some(tx) = &state.rearm {
                    let _ = tx.send(dir.clone());
                }
            }
            for (sub, rels) in hits {
                if let Some(tx) = state.subs.get(&sub) {
                    let mut dirs: Vec<String> = rels.into_iter().collect();
                    dirs.sort();
                    let _ = tx.send(Change::Dirs(dirs));
                }
            }
        }
    }
}

impl WatchHub {
    pub fn new(factory: BackendFactory) -> Arc<Self> {
        Self::new_with_fallback(factory, PollBackend::factory())
    }

    pub fn new_with_fallback(factory: BackendFactory, poll_factory: BackendFactory) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            state: Arc::new(Mutex::new(State::default())),
            backend: Mutex::new(Backend {
                factory,
                poll_factory,
                live: None,
                degraded_polling: false,
                actual: HashSet::new(),
                ids: HashMap::new(),
            }),
            next: AtomicU64::new(1),
        })
    }

    /// True while the hub is running on its degraded polling fallback after an `EMFILE`/`ENOSPC`
    /// native watcher failure.
    pub fn is_degraded_polling(&self) -> bool {
        lock(&self.backend).degraded_polling
    }

    /// Registers lost folders again right away (on the re-arm worker, outside every lock), then
    /// tells their subscribers to read them again.
    fn rearm(&self, dirs: &[PathBuf]) {
        let failed: HashSet<PathBuf> = self.reconcile(dirs).into_iter().collect();
        let state = lock(&self.state);
        for dir in dirs.iter().filter(|d| failed.contains(*d)) {
            let Some(subs) = state.dirs.get(dir) else {
                continue;
            };
            for (sub, rels) in subs {
                if let Some(tx) = state.subs.get(sub) {
                    let mut rels: Vec<String> = rels.iter().cloned().collect();
                    rels.sort();
                    let _ = tx.send(Change::Missing(rels));
                }
            }
        }
        for dir in dirs.iter().filter(|d| !failed.contains(*d)) {
            let Some(subs) = state.dirs.get(dir) else {
                continue;
            };
            for (sub, rels) in subs {
                if let Some(tx) = state.subs.get(sub) {
                    let mut rels: Vec<String> = rels.iter().cloned().collect();
                    rels.sort();
                    let _ = tx.send(Change::Dirs(rels));
                }
            }
        }
    }

    /// Lost folders a subscription still wants.
    fn lost_wanted(&self) -> Vec<PathBuf> {
        let state = lock(&self.state);
        let mut dirs: Vec<PathBuf> = state
            .lost
            .iter()
            .filter(|d| state.dirs.contains_key(*d))
            .cloned()
            .collect();
        dirs.sort();
        dirs
    }

    fn start_rearm_worker(&self) {
        let (tx, rx) = std::sync::mpsc::channel::<PathBuf>();
        lock(&self.state).rearm = Some(tx);
        let hub = self.me.clone();
        let spawned = std::thread::Builder::new()
            .name("goat2-files-rearm".into())
            .spawn(move || {
                loop {
                    // A wanted folder that is gone (no watched parent may see it come back) is
                    // tried again every LOST_RETRY, only while one is missing.
                    let mut dirs = match rx.recv_timeout(LOST_RETRY) {
                        Ok(first) => vec![first],
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            let Some(hub) = hub.upgrade() else { break };
                            let mut missing = hub.moved();
                            missing.extend(hub.lost_wanted());
                            if missing.is_empty() {
                                // Nothing missing: let an idle hub drop its watcher and this worker.
                                hub.reconcile(&[]);
                                continue;
                            }
                            missing
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    while let Ok(more) = rx.try_recv() {
                        dirs.push(more);
                    }
                    dirs.sort();
                    dirs.dedup();
                    let Some(hub) = hub.upgrade() else { break };
                    hub.rearm(&dirs);
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "files: cannot start the watch re-arm worker; lost folders wait for the next set");
            lock(&self.state).rearm = None;
        }
    }

    /// Watched folders without a watched parent (the root, a folder link's target) whose path no longer
    /// holds the folder that was registered, plus every watched folder below each: marked lost so the
    /// re-arm worker registers them afresh. Their parent's events cannot name them, so this check, every
    /// LOST_RETRY, is how a move of an unwatched folder above them is noticed.
    fn moved(&self) -> Vec<PathBuf> {
        let (dirs, ids) = {
            let backend = lock(&self.backend);
            (backend.actual.clone(), backend.ids.clone())
        };
        let mut moved: Vec<PathBuf> = Vec::new();
        for dir in &dirs {
            if dir.parent().is_some_and(|p| dirs.contains(p)) {
                continue;
            }
            if let Some(id) = ids.get(dir)
                && identity(dir) != Some(*id)
            {
                moved.extend(dirs.iter().filter(|d| d.starts_with(dir)).cloned());
            }
        }
        moved.sort();
        moved.dedup();
        if !moved.is_empty() {
            lock(&self.state).lost.extend(moved.iter().cloned());
        }
        moved
    }

    /// OS watches held now (the PRD's "watch handles = open folders" budget).
    pub fn watch_count(&self) -> usize {
        lock(&self.backend).actual.len()
    }

    /// A new subscriber with no folders.
    pub fn subscribe(self: &Arc<Self>) -> (WatchSub, mpsc::UnboundedReceiver<Change>) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        lock(&self.state).subs.insert(id, tx);
        (
            WatchSub {
                hub: self.clone(),
                id,
                folders: HashMap::new(),
            },
            rx,
        )
    }

    /// Brings the OS watches in line with the wanted folders; returns those that failed.
    fn reconcile(&self, touched: &[PathBuf]) -> Vec<PathBuf> {
        let mut backend = lock(&self.backend);
        let mut failed = Vec::new();
        let mut changed = false;
        for dir in touched {
            let (wanted, was_lost) = {
                let mut state = lock(&self.state);
                (state.dirs.contains_key(dir), state.lost.remove(dir))
            };
            if was_lost && backend.actual.remove(dir) {
                backend.ids.remove(dir);
                // The OS already dropped it; forget it so a wanted folder is registered afresh.
                if let Some(live) = backend.live.as_mut() {
                    let _ = live.unwatch(dir);
                }
                changed = true;
            }
            let has = backend.actual.contains(dir);
            if wanted == has {
                continue;
            }
            changed = true;
            if wanted {
                if backend.live.is_none() {
                    let weak = Arc::downgrade(&self.state);
                    let sink: Sink = Arc::new(move |event| dispatch(&weak, event));
                    match (backend.factory)(sink.clone()) {
                        Ok(live) => {
                            backend.live = Some(live);
                            backend.degraded_polling = false;
                            self.start_rearm_worker();
                        }
                        Err(e) if is_watch_limit_error(&e) => {
                            tracing::warn!(
                                error = %e,
                                "files: OS watcher limit exhausted; degrading to bounded polling"
                            );
                            match (backend.poll_factory)(sink) {
                                Ok(poll_live) => {
                                    backend.live = Some(poll_live);
                                    backend.degraded_polling = true;
                                    self.start_rearm_worker();
                                }
                                Err(poll_err) => {
                                    tracing::warn!(
                                        error = %poll_err,
                                        "files: degraded polling watcher failed to start"
                                    );
                                    failed.push(dir.clone());
                                    continue;
                                }
                            }
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "files: cannot start the folder watcher");
                            failed.push(dir.clone());
                            continue;
                        }
                    }
                }
                let result = backend.live.as_mut().map(|b| b.watch(dir));
                match result {
                    Some(Ok(())) => {
                        backend.actual.insert(dir.clone());
                        if let Some(id) = identity(dir) {
                            backend.ids.insert(dir.clone(), id);
                        }
                    }
                    Some(Err(e)) if is_watch_limit_error(&e) && !backend.degraded_polling => {
                        tracing::warn!(
                            dir = %dir.display(),
                            error = %e,
                            "files: OS watch registration limit exhausted; degrading to bounded polling"
                        );
                        let weak = Arc::downgrade(&self.state);
                        let sink: Sink = Arc::new(move |event| dispatch(&weak, event));
                        match (backend.poll_factory)(sink) {
                            Ok(mut poll_live) => {
                                let existing: Vec<PathBuf> =
                                    backend.actual.iter().cloned().collect();
                                let mut migrated = HashSet::new();
                                for prev in existing {
                                    if poll_live.watch(&prev).is_ok() {
                                        migrated.insert(prev);
                                    } else {
                                        backend.ids.remove(&prev);
                                        lock(&self.state).lost.insert(prev.clone());
                                        failed.push(prev);
                                    }
                                }
                                let added_ok = poll_live.watch(dir).is_ok();
                                backend.live = Some(poll_live);
                                backend.degraded_polling = true;
                                backend.actual = migrated;
                                if added_ok {
                                    backend.actual.insert(dir.clone());
                                    if let Some(id) = identity(dir) {
                                        backend.ids.insert(dir.clone(), id);
                                    }
                                } else {
                                    if was_lost {
                                        lock(&self.state).lost.insert(dir.clone());
                                    }
                                    failed.push(dir.clone());
                                }
                            }
                            Err(poll_err) => {
                                tracing::warn!(
                                    error = %poll_err,
                                    "files: degraded polling watcher failed to start"
                                );
                                if was_lost {
                                    lock(&self.state).lost.insert(dir.clone());
                                }
                                failed.push(dir.clone());
                            }
                        }
                    }
                    Some(Err(e)) => {
                        tracing::debug!(dir = %dir.display(), error = %e, "files: watch failed");
                        if was_lost {
                            // Gone for now: a later event naming it, or the next set, tries again.
                            lock(&self.state).lost.insert(dir.clone());
                        }
                        failed.push(dir.clone());
                    }
                    None => failed.push(dir.clone()),
                }
            } else {
                if let Some(live) = backend.live.as_mut() {
                    let _ = live.unwatch(dir);
                }
                backend.actual.remove(dir);
                backend.ids.remove(dir);
            }
        }
        // The last folder closed: let the OS watcher go too, so an idle host holds nothing. While a
        // wanted folder is missing the watcher and its re-arm worker stay to bring it back.
        if backend.actual.is_empty() && self.lost_wanted().is_empty() {
            backend.live = None;
            backend.degraded_polling = false;
            lock(&self.state).rearm = None;
        }
        if changed
            && backend
                .live
                .as_ref()
                .is_some_and(|b| b.loses_events_on_change())
        {
            self.reread_open_folders(&backend.actual);
        }
        failed
    }

    /// Tells each subscriber that every folder it has open may have changed (`Change::Dirs` with
    /// exactly those folders), after a restart of a backend that loses events in the gap. Only folders
    /// the backend now watches: a folder whose registration failed is reported as failed instead.
    fn reread_open_folders(&self, watched: &HashSet<PathBuf>) {
        let state = lock(&self.state);
        let mut open: HashMap<u64, HashSet<String>> = HashMap::new();
        for (dir, subs) in &state.dirs {
            if !watched.contains(dir) {
                continue;
            }
            for (sub, rels) in subs {
                open.entry(*sub).or_default().extend(rels.iter().cloned());
            }
        }
        for (sub, rels) in open {
            if let Some(tx) = state.subs.get(&sub) {
                let mut dirs: Vec<String> = rels.into_iter().collect();
                dirs.sort();
                let _ = tx.send(Change::Dirs(dirs));
            }
        }
    }
}

/// One subscription's folders. Dropping it drops its watches.
pub struct WatchSub {
    hub: Arc<WatchHub>,
    id: u64,
    /// Relative name -> canonical folder.
    folders: HashMap<String, PathBuf>,
}

impl WatchSub {
    /// True when this subscription watches no folder.
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty()
    }

    /// This subscription's folders: relative name -> canonical folder.
    pub fn folders(&self) -> HashMap<String, PathBuf> {
        self.folders.clone()
    }

    /// Replaces this subscription's folders (relative name -> canonical folder). Returns the
    /// relative names newly watched and those that could not be watched.
    pub fn set(&mut self, wanted: HashMap<String, PathBuf>) -> (Vec<String>, Vec<String>) {
        let mut touched = Vec::new();
        // Folders this subscription already had whose watch the OS dropped (removed, then made
        // again): registered afresh and reported as new, so the client reads them again.
        let mut rearmed: HashSet<String> = HashSet::new();
        {
            let mut state = lock(&self.hub.state);
            for (rel, dir) in &wanted {
                if self.folders.get(rel) == Some(dir) && state.lost.contains(dir) {
                    rearmed.insert(rel.clone());
                    touched.push(dir.clone());
                }
            }
            for (rel, dir) in &self.folders {
                if wanted.get(rel) == Some(dir) {
                    continue;
                }
                if let Some(subs) = state.dirs.get_mut(dir) {
                    if let Some(rels) = subs.get_mut(&self.id) {
                        rels.remove(rel);
                        if rels.is_empty() {
                            subs.remove(&self.id);
                        }
                    }
                    if subs.is_empty() {
                        state.dirs.remove(dir);
                    }
                }
                touched.push(dir.clone());
            }
            for (rel, dir) in &wanted {
                if self.folders.get(rel) == Some(dir) {
                    continue;
                }
                state
                    .dirs
                    .entry(dir.clone())
                    .or_default()
                    .entry(self.id)
                    .or_default()
                    .insert(rel.clone());
                touched.push(dir.clone());
            }
        }
        let added: Vec<String> = wanted
            .iter()
            .filter(|(rel, dir)| self.folders.get(*rel) != Some(*dir) || rearmed.contains(*rel))
            .map(|(rel, _)| rel.clone())
            .collect();
        self.folders = wanted;
        touched.sort();
        touched.dedup();
        let failed_dirs = self.hub.reconcile(&touched);
        let mut failed = Vec::new();
        if !failed_dirs.is_empty() {
            let failed_set: HashSet<_> = failed_dirs.into_iter().collect();
            let gone: Vec<String> = self
                .folders
                .iter()
                .filter(|(_, dir)| failed_set.contains(*dir))
                .map(|(rel, _)| rel.clone())
                .collect();
            let mut keep = self.folders.clone();
            for rel in &gone {
                keep.remove(rel);
            }
            // Forget the failed folders so a later set tries them again.
            let mut state = lock(&self.hub.state);
            for dir in &failed_set {
                if let Some(subs) = state.dirs.get_mut(dir) {
                    subs.remove(&self.id);
                    if subs.is_empty() {
                        state.dirs.remove(dir);
                    }
                }
            }
            drop(state);
            // Another subscription may have registered one of these meanwhile; bring the OS in line.
            let again: Vec<PathBuf> = failed_set.iter().cloned().collect();
            self.hub.reconcile(&again);
            self.folders = keep;
            failed = gone;
        }
        let failed_set: HashSet<&String> = failed.iter().collect();
        let mut added: Vec<String> = added
            .into_iter()
            .filter(|r| !failed_set.contains(r))
            .collect();
        added.sort();
        failed.sort();
        (added, failed)
    }
}

impl Drop for WatchSub {
    fn drop(&mut self) {
        let mut touched = Vec::new();
        {
            let mut state = lock(&self.hub.state);
            state.subs.remove(&self.id);
            for dir in self.folders.values() {
                if let Some(subs) = state.dirs.get_mut(dir) {
                    subs.remove(&self.id);
                    if subs.is_empty() {
                        state.dirs.remove(dir);
                    }
                }
                touched.push(dir.clone());
            }
        }
        touched.sort();
        touched.dedup();
        self.hub.reconcile(&touched);
    }
}

#[cfg(all(test, unix))]
mod identity_tests {
    use super::identity;
    use std::os::unix::fs::MetadataExt;

    /// fuck-powershell case ext4-inode-reuse: a watched folder deleted and made again can get the
    /// same inode number back; its identity still differs, so the re-arm check sees a new folder.
    #[test]
    fn a_folder_made_again_on_a_reused_inode_has_another_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("root");
        std::fs::create_dir(&path).unwrap();
        let before = identity(&path).unwrap();
        let old_ino = std::fs::metadata(&path).unwrap().ino();
        // The birth time has nanosecond resolution, but give the clock a tick anyway.
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut reused = false;
        for _ in 0..200 {
            std::fs::remove_dir(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
            if std::fs::metadata(&path).unwrap().ino() == old_ino {
                reused = true;
                break;
            }
        }
        eprintln!("inode reused = {reused}");
        assert_ne!(identity(&path).unwrap(), before);
    }

    #[test]
    fn classify_skips_sqlite_wal_shm_and_journal_sidecars() {
        use super::{RawEvent, classify};
        use notify::EventKind;
        use notify::event::{Event, ModifyKind};
        use std::path::PathBuf;

        let dir = PathBuf::from("/tmp/goat2-data");
        let make = |name: &str| Event {
            kind: EventKind::Modify(ModifyKind::Any),
            paths: vec![dir.join(name)],
            attrs: Default::default(),
        };
        for sidecar in [
            "threads.sqlite-wal",
            "threads.sqlite-shm",
            "threads.sqlite-journal",
            "FTS.DB-WAL",
        ] {
            match classify(make(sidecar)) {
                RawEvent::Paths { paths, .. } => {
                    assert!(paths.is_empty(), "{sidecar} must be filtered out");
                }
                RawEvent::Overflow => panic!("unexpected overflow for {sidecar}"),
            }
        }

        let mixed = Event {
            kind: EventKind::Modify(ModifyKind::Any),
            paths: vec![
                dir.join("threads.sqlite-wal"),
                dir.join("notes.md"),
                dir.join("work-journal"),
                dir.join("pg-wal"),
                dir.join("ipc-shm"),
            ],
            attrs: Default::default(),
        };
        match classify(mixed) {
            RawEvent::Paths { paths, .. } => assert_eq!(
                paths,
                vec![
                    dir.join("notes.md"),
                    dir.join("work-journal"),
                    dir.join("pg-wal"),
                    dir.join("ipc-shm"),
                ]
            ),
            RawEvent::Overflow => panic!("unexpected overflow"),
        }
    }
}
