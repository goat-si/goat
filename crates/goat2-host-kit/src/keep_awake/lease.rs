//! Ref-counted, TTL-bounded activity leases for remote web/mobile sessions.
//!
//! Each remote client session acquires an [`ActivityLease`] RAII guard. Dropping the guard
//! (client disconnect) releases the lease immediately, while an explicit TTL bounds stale or
//! half-open sessions so they never pin the host awake indefinitely.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

/// Default TTL for an active remote web/mobile session keep-awake lease.
pub const DEFAULT_ACTIVITY_LEASE_TTL: Duration = Duration::from_secs(300);
/// Hard upper bound on any single lease TTL.
pub const MAX_ACTIVITY_LEASE_TTL: Duration = Duration::from_secs(900);
/// Hard cap on concurrent leases to bound memory.
pub const DEFAULT_MAX_ACTIVITY_LEASES: usize = 1024;

/// Bounded, ref-counted registry of active remote-client keep-awake leases.
pub struct ActivityLeaseRegistry {
    leases: Mutex<BTreeMap<u64, Instant>>,
    next_id: AtomicU64,
    max_leases: usize,
    max_ttl: Duration,
    changed: watch::Sender<u64>,
}

impl Default for ActivityLeaseRegistry {
    fn default() -> Self {
        Self {
            leases: Mutex::new(BTreeMap::new()),
            next_id: AtomicU64::new(1),
            max_leases: DEFAULT_MAX_ACTIVITY_LEASES,
            max_ttl: MAX_ACTIVITY_LEASE_TTL,
            changed: watch::channel(0).0,
        }
    }
}

impl std::fmt::Debug for ActivityLeaseRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivityLeaseRegistry")
            .field("max_leases", &self.max_leases)
            .field("max_ttl", &self.max_ttl)
            .finish()
    }
}

impl ActivityLeaseRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn with_limits(max_leases: usize, max_ttl: Duration) -> Arc<Self> {
        Arc::new(Self {
            leases: Mutex::new(BTreeMap::new()),
            next_id: AtomicU64::new(1),
            max_leases,
            max_ttl: max_ttl.max(Duration::from_millis(1)),
            changed: watch::channel(0).0,
        })
    }

    /// Acquires a bounded lease with the default TTL. Returns `None` if the registry is full.
    pub fn acquire_default(self: &Arc<Self>) -> Option<ActivityLease> {
        self.acquire(DEFAULT_ACTIVITY_LEASE_TTL)
    }

    /// Acquires a lease for up to `min(ttl, max_ttl)`. Prunes expired entries before enforcing
    /// `max_leases`. Returns `None` if `ttl` is zero or capacity is full.
    pub fn acquire(self: &Arc<Self>, ttl: Duration) -> Option<ActivityLease> {
        if ttl.is_zero() || self.max_leases == 0 {
            return None;
        }
        let now = Instant::now();
        let deadline = now + ttl.min(self.max_ttl);
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases.retain(|_, exp| *exp > now);
        if leases.len() >= self.max_leases {
            return None;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        leases.insert(id, deadline);
        drop(leases);
        self.bump();
        Some(ActivityLease {
            registry: Arc::clone(self),
            id,
        })
    }

    /// Extends (or re-activates after TTL expiry) a live lease handle by `min(ttl, max_ttl)` from
    /// now. Returns `false` if `ttl` is zero or the registry is at capacity after pruning expired
    /// entries.
    fn refresh(&self, id: u64, ttl: Duration) -> bool {
        if ttl.is_zero() || self.max_leases == 0 {
            return false;
        }
        let now = Instant::now();
        let deadline = now + ttl.min(self.max_ttl);
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = leases.get_mut(&id) {
            *entry = deadline;
        } else {
            leases.retain(|_, exp| *exp > now);
            if leases.len() >= self.max_leases {
                return false;
            }
            leases.insert(id, deadline);
        }
        drop(leases);
        self.bump();
        true
    }

    fn release(&self, id: u64) {
        let removed = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            leases.remove(&id).is_some()
        };
        if removed {
            self.bump();
        }
    }

    /// Number of non-expired leases at `now`.
    pub fn active_count(&self, now: Instant) -> usize {
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases.retain(|_, exp| *exp > now);
        leases.len()
    }

    /// True if at least one lease has not expired at `now`.
    pub fn has_active(&self, now: Instant) -> bool {
        self.latest_expiry(now).is_some()
    }

    /// Prunes expired leases and returns the latest expiry among active leases, or `None`.
    pub fn latest_expiry(&self, now: Instant) -> Option<Instant> {
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases.retain(|_, exp| *exp > now);
        leases.values().copied().max()
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn bump(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }
}

/// RAII keep-awake lease for an active remote client session. Dropping releases immediately.
pub struct ActivityLease {
    registry: Arc<ActivityLeaseRegistry>,
    id: u64,
}

impl std::fmt::Debug for ActivityLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivityLease")
            .field("id", &self.id)
            .finish()
    }
}

impl ActivityLease {
    /// Refreshes this lease using [`DEFAULT_ACTIVITY_LEASE_TTL`].
    pub fn refresh_default(&self) -> bool {
        self.refresh(DEFAULT_ACTIVITY_LEASE_TTL)
    }

    /// Refreshes this lease for `ttl` (clamped to the registry's `max_ttl`).
    pub fn refresh(&self, ttl: Duration) -> bool {
        self.registry.refresh(self.id, ttl)
    }
}

impl Drop for ActivityLease {
    fn drop(&mut self) {
        self.registry.release(self.id);
    }
}

/// Combines local active agent runs and remote-client [`ActivityLeaseRegistry`] into a single
/// boolean activity watch channel without polling.
pub fn watch_combined_activity(
    mut runs: watch::Receiver<usize>,
    leases: Arc<ActivityLeaseRegistry>,
) -> (watch::Receiver<bool>, tokio::task::JoinHandle<()>) {
    let mut lease_rx = leases.subscribe();
    let initial = *runs.borrow() > 0 || leases.has_active(Instant::now());
    let (tx, rx) = watch::channel(initial);
    let task = tokio::spawn(async move {
        let mut runs_open = true;
        loop {
            let now = Instant::now();
            let has_runs = *runs.borrow_and_update() > 0;
            let expiry = if has_runs {
                None
            } else {
                leases.latest_expiry(now)
            };
            let active = has_runs || expiry.is_some();
            tx.send_if_modified(|old| {
                if *old == active {
                    false
                } else {
                    *old = active;
                    true
                }
            });
            tokio::select! {
                res = runs.changed(), if runs_open => {
                    if res.is_err() {
                        runs_open = false;
                        // When the host drops its runs channel at teardown, exit cleanly if no leases exist.
                        if leases.latest_expiry(Instant::now()).is_none() {
                            break;
                        }
                    }
                }
                res = lease_rx.changed() => {
                    if res.is_err() {
                        break;
                    }
                    lease_rx.borrow_and_update();
                }
                () = async {
                    if let Some(deadline) = expiry {
                        sleep_until(deadline).await;
                    }
                }, if expiry.is_some() => {}
            }
        }
    });
    (rx, task)
}
