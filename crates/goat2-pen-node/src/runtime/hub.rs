//! The publication state under one lock (Go's `d.mu` around `lastView`, `snapGen`, `snapRelays`, `lanAdvice`,
//! `seen`, `watchers`, `snapWatchers` and `sessions`): the last published view, the snapshot generation, the
//! watchers of `watch` and `watch.snapshot`, what each peer's last session left, and the admission gate.
//!
//! The admission gate is how revocation and the D7a fail-closed state are enforced, not only announced. A session, a
//! listener or any other live handle registers with [`HubState::admit`] under this lock, which checks it against the
//! current view and the fail-closed state; publishing a new view sweeps every handle the view no longer keeps, and
//! entering the fail-closed state takes every handle, both under the same lock, so a registration cannot slip between
//! a check and a sweep (Go's `register` and `viewChanged`, `daemon.go:1280-1360`). The handles are closed after the
//! lock is released, and only then does the bus announce the change.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/daemon.go` (`viewChanged`, `register`,
//! `unregister`, `markSeen`) and `snapshot.go` (`publishSnapshotLocked`, the watcher bookkeeping).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use goat2_pen_proto::control::snapshot::SnapshotRelay;
use goat2_pen_proto::mesh::view::View;
use tokio::sync::mpsc;

/// One line for a watcher (shared by every watcher of a publication).
pub type Line = Arc<[u8]>;

/// What a peer's last session left (Go's `seenInfo`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    pub online: bool,
    /// The relay of that session ("" for a direct one).
    pub relay: String,
    /// When, Unix ms (0: never).
    pub at_ms: i64,
    /// Monotonic count of online sightings so an older failing dial cannot clear a newer sighting.
    pub sightings: u64,
}

/// Why the gate closes a live handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseWhy {
    /// The published view no longer keeps it (a revoke, or this node left the view): close 4401 for sessions.
    NotMember,
    /// The D7a fail-closed state, with its reason.
    FailClosed(String),
    /// The daemon stops.
    Shutdown,
}

/// A live handle the gate can close: a session (P2-D), a direct listener (P2-F), a service stream (P2-E).
pub struct Live {
    /// Whether `view` still admits it; asked under the gate's lock, so it must be quick and take no lock.
    pub keep: Box<dyn Fn(&View) -> bool + Send + Sync>,
    /// Closes it; called once, after the lock is released.
    pub close: Box<dyn FnOnce(CloseWhy) + Send>,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Live")
    }
}

/// The key of an admitted handle; [`super::Core::release`] removes it when the handle ends by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LiveKey(u64);

/// Why the gate refused a handle.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdmitError {
    #[error("this node failed closed: {0}")]
    FailClosed(String),
    #[error("not admitted by the current view")]
    NotMember,
    #[error("the daemon is stopping")]
    Stopping,
}

/// Why a watch stream was not registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchRefused {
    /// The node failed closed (the reason).
    FailClosed(String),
    Stopping,
    /// `watch.snapshot` already has its cap of watchers.
    Full,
}

/// The state under the hub's lock.
pub(crate) struct HubState {
    pub last_view: Arc<View>,
    pub records: usize,
    pub snap_gen: u64,
    pub snap_relays: Vec<SnapshotRelay>,
    pub lan_advice: String,
    pub seen: HashMap<String, Seen>,
    pub fail_closed: Option<String>,
    pub stopping: bool,
    next: u64,
    lives: HashMap<u64, Live>,
    view_watchers: HashMap<u64, mpsc::Sender<Line>>,
    snap_watchers: HashMap<u64, mpsc::Sender<Line>>,
}

/// The hub: `state` guards the admission gate, watchers and snapshot publication, while
/// `published_view`, `published_records` and `fail_closed` serve hot read paths (`Core::view`,
/// `Core::records`, `Core::fail_closed`) without contending on the hub mutex. Writers update the
/// read-optimized fields while holding `state`, so readers never observe a stale state after a
/// write unlocks.
pub(crate) struct Hub {
    state: Mutex<HubState>,
    published_view: RwLock<Arc<View>>,
    published_records: AtomicUsize,
    fail_closed: AtomicBool,
}

impl Hub {
    /// A hub for the loaded view; the snapshot generation starts at 1 (`New`).
    pub fn new(view: Arc<View>, records: usize) -> Self {
        Hub {
            published_view: RwLock::new(Arc::clone(&view)),
            published_records: AtomicUsize::new(records),
            fail_closed: AtomicBool::new(false),
            state: Mutex::new(HubState {
                last_view: view,
                records,
                snap_gen: 1,
                snap_relays: Vec::new(),
                lan_advice: String::new(),
                seen: HashMap::new(),
                fail_closed: None,
                stopping: false,
                next: 0,
                lives: HashMap::new(),
                view_watchers: HashMap::new(),
                snap_watchers: HashMap::new(),
            }),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, HubState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The last published view, read through the dedicated leaf `RwLock` without taking the hub
    /// mutex.
    pub fn view(&self) -> Arc<View> {
        Arc::clone(
            &self
                .published_view
                .read()
                .unwrap_or_else(|e| e.into_inner()),
        )
    }

    /// Record count as of the last publication, read lock-free.
    pub fn records(&self) -> usize {
        self.published_records.load(Ordering::Acquire)
    }

    /// Lock-free check of whether the node entered the one-way D7a fail-closed state.
    pub fn is_fail_closed(&self) -> bool {
        self.fail_closed.load(Ordering::Acquire)
    }

    /// Updates the read-optimized view and record count; caller must hold [`Self::lock`].
    pub fn publish_view_snapshot(&self, view: Arc<View>, records: usize) {
        *self
            .published_view
            .write()
            .unwrap_or_else(|e| e.into_inner()) = view;
        self.published_records.store(records, Ordering::Release);
    }

    /// Updates only the read-optimized record count when a commit did not change the view; caller
    /// must hold [`Self::lock`].
    pub fn publish_records(&self, records: usize) {
        self.published_records.store(records, Ordering::Release);
    }

    /// Marks the one-way fail-closed fast-path flag; caller must hold [`Self::lock`] after setting
    /// `HubState::fail_closed`.
    pub fn mark_fail_closed(&self) {
        self.fail_closed.store(true, Ordering::Release);
    }
}

fn send_all(watchers: &mut HashMap<u64, mpsc::Sender<Line>>, line: &Line) {
    // Go closes a watcher whose channel is full; dropping its sender ends the stream after what it holds.
    watchers.retain(|_, tx| tx.try_send(Arc::clone(line)).is_ok());
}

impl HubState {
    fn key(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Admits `live` unless the node failed closed, is stopping, or the current view does not keep it.
    pub fn admit(&mut self, live: Live) -> Result<LiveKey, AdmitError> {
        if let Some(r) = &self.fail_closed {
            return Err(AdmitError::FailClosed(r.clone()));
        }
        if self.stopping {
            return Err(AdmitError::Stopping);
        }
        if !(live.keep)(&self.last_view) {
            return Err(AdmitError::NotMember);
        }
        let k = self.key();
        self.lives.insert(k, live);
        Ok(LiveKey(k))
    }

    /// Forgets an admitted handle (it ended by itself); none when the gate already closed it.
    pub fn release(&mut self, key: LiveKey) -> Option<Live> {
        self.lives.remove(&key.0)
    }

    /// Makes `view` the published view and returns the handles it no longer keeps (removed; the
    /// caller closes them after unlocking). Callers must publish the read-optimized snapshot and
    /// then call [`Self::notify_view_watchers`] while still holding the hub lock so woken watchers
    /// immediately observe the new view and record count.
    pub fn swap_view(&mut self, view: Arc<View>, records: usize) -> Vec<Live> {
        let doomed_keys: Vec<u64> = self
            .lives
            .iter()
            .filter(|(_, l)| !(l.keep)(&view))
            .map(|(k, _)| *k)
            .collect();
        self.last_view = view;
        self.records = records;
        doomed_keys
            .into_iter()
            .filter_map(|k| self.lives.remove(&k))
            .collect()
    }

    /// Sends `watch_line` to every registered `watch` stream (after the read-optimized view
    /// snapshot has been published).
    pub fn notify_view_watchers(&mut self, watch_line: &Line) {
        send_all(&mut self.view_watchers, watch_line);
    }

    /// Takes every admitted handle (fail-closed and shutdown) and ends every watcher stream.
    pub fn take_all(&mut self) -> Vec<Live> {
        self.view_watchers.clear();
        self.snap_watchers.clear();
        self.lives.drain().map(|(_, l)| l).collect()
    }

    /// Raises the generation once and, when anyone watches, sends the line `render` makes (`publishSnapshotLocked`).
    pub fn publish_snapshot(&mut self, render: impl FnOnce(&HubState) -> Line) {
        self.snap_gen += 1;
        if self.snap_watchers.is_empty() {
            return;
        }
        let line = render(self);
        send_all(&mut self.snap_watchers, &line);
    }

    fn watch_open(&self) -> Result<(), WatchRefused> {
        match (&self.fail_closed, self.stopping) {
            (Some(r), _) => Err(WatchRefused::FailClosed(r.clone())),
            (None, true) => Err(WatchRefused::Stopping),
            (None, false) => Ok(()),
        }
    }

    /// A `watch` stream: its key and receiver (`backlog` lines before Go would close it). Refused under this lock
    /// once the node failed closed or stops, so no stream outlives that transition.
    pub fn add_view_watcher(
        &mut self,
        backlog: usize,
    ) -> Result<(u64, mpsc::Receiver<Line>), WatchRefused> {
        self.watch_open()?;
        let (tx, rx) = mpsc::channel(backlog.max(1));
        let k = self.key();
        self.view_watchers.insert(k, tx);
        Ok((k, rx))
    }

    /// A `watch.snapshot` stream, refused as [`HubState::add_view_watcher`] and when `cap` watchers already run.
    pub fn add_snap_watcher(
        &mut self,
        cap: usize,
        backlog: usize,
    ) -> Result<(u64, mpsc::Receiver<Line>), WatchRefused> {
        self.watch_open()?;
        if self.snap_watchers.len() >= cap {
            return Err(WatchRefused::Full);
        }
        let (tx, rx) = mpsc::channel(backlog.max(1));
        let k = self.key();
        self.snap_watchers.insert(k, tx);
        Ok((k, rx))
    }

    /// Ends a watcher's registration (its stream ended).
    pub fn remove_watcher(&mut self, key: u64) {
        self.view_watchers.remove(&key);
        self.snap_watchers.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_registers_after_the_fail_closed_transition() {
        let hub = Hub::new(Arc::new(View::default()), 0);
        let mut st = hub.lock();
        assert!(st.add_view_watcher(1).is_ok());
        st.fail_closed = Some("why".into());
        assert!(st.take_all().is_empty());
        assert_eq!(
            st.add_view_watcher(1).unwrap_err(),
            WatchRefused::FailClosed("why".into())
        );
        assert_eq!(
            st.add_snap_watcher(8, 1).unwrap_err(),
            WatchRefused::FailClosed("why".into())
        );
        let live = Live {
            keep: Box::new(|_| true),
            close: Box::new(|_| {}),
        };
        assert_eq!(
            st.admit(live).unwrap_err(),
            AdmitError::FailClosed("why".into())
        );
        st.fail_closed = None;
        st.stopping = true;
        assert_eq!(st.add_view_watcher(1).unwrap_err(), WatchRefused::Stopping);
    }

    #[test]
    fn published_view_records_and_fail_closed_fast_path_do_not_block_on_hub_mutex() {
        let initial = View {
            mesh_id: "mesh-0".into(),
            ..Default::default()
        };
        let hub = Arc::new(Hub::new(Arc::new(initial), 1));

        // Hold the hub mutex on this thread: view(), records(), and is_fail_closed() must still
        // succeed immediately without blocking on the hub mutex.
        let mut st = hub.lock();
        assert_eq!(hub.view().mesh_id, "mesh-0");
        assert_eq!(hub.records(), 1);
        assert!(!hub.is_fail_closed());

        // Concurrent reader threads reading view() while hub.lock() is held make immediate progress.
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let h = Arc::clone(&hub);
                std::thread::spawn(move || {
                    for _ in 0..200 {
                        assert_eq!(h.view().mesh_id, "mesh-0");
                        assert_eq!(h.records(), 1);
                        assert!(!h.is_fail_closed());
                    }
                })
            })
            .collect();
        for r in readers {
            r.join().unwrap();
        }

        // Swapping the view under the hub lock atomically updates the read-optimized snapshot.
        let next = Arc::new(View {
            mesh_id: "mesh-1".into(),
            ..Default::default()
        });
        let (_watch_key, mut watch_rx) = st.add_view_watcher(1).unwrap();
        let line: Line = Arc::from(&b"{}\n"[..]);
        let _ = st.swap_view(Arc::clone(&next), 42);
        assert!(
            watch_rx.try_recv().is_err(),
            "view_watchers must not wake before publish_view_snapshot updates readers"
        );
        hub.publish_view_snapshot(Arc::clone(&next), 42);
        st.notify_view_watchers(&line);
        drop(st);

        assert!(watch_rx.try_recv().is_ok());
        assert_eq!(hub.view().mesh_id, "mesh-1");
        assert_eq!(hub.records(), 42);

        // Entering fail-closed flips the atomic fast-path flag and keeps admission closed.
        let mut st = hub.lock();
        st.fail_closed = Some("account-bound".into());
        hub.mark_fail_closed();
        drop(st);
        assert!(hub.is_fail_closed());
    }
}
