//! H-08 PID Refcount Delayed AX Release Pool (`AxPidLeasePool`) — strictly public OS APIs ONLY.
//!
//! Prevents rapid consecutive CUA steps targeting the same PID from thrashing Accessibility
//! setup/teardown while guaranteeing clean delayed release once idle, and immediate eviction on:
//! - emergency stop / disable / session lock / driver drop / unconfirmed stop,
//! - process exit or PID reuse (`PidIdentity::start_time_us` mismatch via public Darwin `libproc`),
//! - app exclusion.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::cua::pid_ownership::{
    PidIdentity, PidOwnershipKind, ProcessInspector, verify_pid_not_reused,
};

/// Default grace period before an idle PID AX lease (`refcount == 0`) is released.
pub const DEFAULT_AX_RELEASE_GRACE: Duration = Duration::from_millis(2_000);

/// Maximum distinct PIDs tracked simultaneously in the pool (bounded memory).
const MAX_POOLED_PIDS: usize = 64;

#[derive(Debug, Clone)]
struct PidLeaseEntry {
    refcount: usize,
    identity: Option<PidIdentity>,
    release_after: Option<Instant>,
    acquire_count: u64,
}

/// Snapshot metrics of [`AxPidLeasePool`] for diagnostics and deterministic unit tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AxPidPoolStats {
    pub active_pids: usize,
    pub pending_release_pids: usize,
    pub total_acquires: u64,
    pub reuse_hits: u64,
    pub delayed_releases: u64,
    pub force_releases: u64,
}

#[derive(Default)]
struct PoolState {
    entries: HashMap<u32, PidLeaseEntry>,
    total_acquires: u64,
    reuse_hits: u64,
    delayed_releases: u64,
    force_releases: u64,
}

/// Thread-safe PID-refcounted AX lease pool with delayed grace-window release.
pub struct AxPidLeasePool {
    grace: Duration,
    state: Mutex<PoolState>,
}

impl Default for AxPidLeasePool {
    fn default() -> Self {
        Self::new(DEFAULT_AX_RELEASE_GRACE)
    }
}

impl AxPidLeasePool {
    pub fn new(grace: Duration) -> Self {
        Self {
            grace,
            state: Mutex::new(PoolState::default()),
        }
    }

    pub fn grace_duration(&self) -> Duration {
        self.grace
    }

    /// Acquires a refcounted AX lease for `pid` at logical instant `now`.
    ///
    /// - Reuses an active or pending-release entry for `pid` (cancelling its delayed release
    ///   deadline) unless `identity` shows a different `start_time_us` (PID reuse -> evicts old
    ///   entry and opens a fresh lease).
    /// - Returns an RAII [`AxPidLeaseGuard`] that decrements the refcount and arms delayed release
    ///   on drop.
    pub fn acquire_at(
        self: &Arc<Self>,
        pid: u32,
        identity: Option<PidIdentity>,
        now: Instant,
    ) -> AxPidLeaseGuard {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.total_acquires += 1;

        let pid_reused =
            st.entries
                .get(&pid)
                .is_some_and(|existing| match (&existing.identity, &identity) {
                    (Some(old), Some(new)) => {
                        old.start_time_us != new.start_time_us
                            || old.uid != new.uid
                            || old.ruid != new.ruid
                    }
                    _ => false,
                });
        if pid_reused {
            st.entries.remove(&pid);
            st.force_releases += 1;
        }

        if let Some(entry) = st.entries.get_mut(&pid) {
            entry.refcount = entry.refcount.saturating_add(1);
            entry.release_after = None;
            entry.acquire_count += 1;
            if entry.identity.is_none() {
                entry.identity = identity;
            }
            st.reuse_hits += 1;
        } else {
            // Reap expired entries first if approaching cap.
            if st.entries.len() >= MAX_POOLED_PIDS {
                let expired: Vec<u32> = st
                    .entries
                    .iter()
                    .filter(|(_, e)| e.refcount == 0 && e.release_after.is_some_and(|t| now >= t))
                    .map(|(&p, _)| p)
                    .collect();
                for p in expired {
                    st.entries.remove(&p);
                    st.delayed_releases += 1;
                }
            }
            if st.entries.len() >= MAX_POOLED_PIDS {
                // Evict oldest pending-release idle entry to keep memory bounded.
                if let Some((&oldest_pid, _)) = st
                    .entries
                    .iter()
                    .filter(|(_, e)| e.refcount == 0)
                    .min_by_key(|(_, e)| e.release_after)
                {
                    st.entries.remove(&oldest_pid);
                    st.delayed_releases += 1;
                }
            }
            st.entries.insert(
                pid,
                PidLeaseEntry {
                    refcount: 1,
                    identity,
                    release_after: None,
                    acquire_count: 1,
                },
            );
        }

        AxPidLeaseGuard {
            pool: Arc::clone(self),
            pid,
            released: false,
        }
    }

    /// Convenience wrapper using `Instant::now()` for live runtime paths.
    pub fn acquire(self: &Arc<Self>, pid: u32, identity: Option<PidIdentity>) -> AxPidLeaseGuard {
        self.acquire_at(pid, identity, Instant::now())
    }

    /// Decrements `pid`'s refcount at `now`; when it hits `0`, arms `release_after = now + grace`.
    pub fn release_at(&self, pid: u32, now: Instant) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = st.entries.get_mut(&pid) {
            entry.refcount = entry.refcount.saturating_sub(1);
            if entry.refcount == 0 {
                entry.release_after = Some(now + self.grace);
            }
        }
    }

    /// Reaps every idle entry (`refcount == 0`) whose delayed release deadline has expired at `now`.
    pub fn reap_expired(&self, now: Instant) -> Vec<u32> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let expired: Vec<u32> = st
            .entries
            .iter()
            .filter(|(_, e)| e.refcount == 0 && e.release_after.is_some_and(|t| now >= t))
            .map(|(&pid, _)| pid)
            .collect();
        for &pid in &expired {
            st.entries.remove(&pid);
            st.delayed_releases += 1;
        }
        expired
    }

    /// Evicts any pooled PID whose process exited or was reused according to `inspector`.
    pub fn evict_exited_or_reused(&self, inspector: &dyn ProcessInspector) -> Vec<u32> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let stale: Vec<u32> = st
            .entries
            .iter()
            .filter(|(_, entry)| {
                entry.identity.as_ref().is_some_and(|id| {
                    matches!(
                        verify_pid_not_reused(id, inspector),
                        PidOwnershipKind::Exited | PidOwnershipKind::PidReused
                    )
                })
            })
            .map(|(&pid, _)| pid)
            .collect();
        for &pid in &stale {
            st.entries.remove(&pid);
            st.force_releases += 1;
        }
        stale
    }

    /// Immediately releases `pid` regardless of its grace window (e.g. app excluded or closed).
    pub fn force_release_pid(&self, pid: u32) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.entries.remove(&pid).is_some() {
            st.force_releases += 1;
            true
        } else {
            false
        }
    }

    /// Immediately releases all pooled PID leases (emergency stop, lock, disable, driver drop).
    pub fn force_release_all(&self) -> usize {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let count = st.entries.len();
        st.entries.clear();
        st.force_releases += count as u64;
        count
    }

    /// Returns the earliest pending delayed release deadline (for idle-reclaim timer scheduling).
    pub fn next_release_deadline(&self) -> Option<Instant> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.entries
            .values()
            .filter(|e| e.refcount == 0)
            .filter_map(|e| e.release_after)
            .min()
    }

    pub fn stats(&self) -> AxPidPoolStats {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let active_pids = st.entries.values().filter(|e| e.refcount > 0).count();
        let pending_release_pids = st.entries.values().filter(|e| e.refcount == 0).count();
        AxPidPoolStats {
            active_pids,
            pending_release_pids,
            total_acquires: st.total_acquires,
            reuse_hits: st.reuse_hits,
            delayed_releases: st.delayed_releases,
            force_releases: st.force_releases,
        }
    }

    pub fn refcount_of(&self, pid: u32) -> Option<usize> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.entries.get(&pid).map(|e| e.refcount)
    }
}

/// Scoped RAII guard holding one AX refcount for a target PID.
pub struct AxPidLeaseGuard {
    pool: Arc<AxPidLeasePool>,
    pid: u32,
    released: bool,
}

impl AxPidLeaseGuard {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Releases this guard at an explicit logical timestamp (for deterministic zero-sleep tests).
    pub fn release_at(mut self, now: Instant) {
        if !self.released {
            self.released = true;
            self.pool.release_at(self.pid, now);
        }
    }
}

impl Drop for AxPidLeaseGuard {
    fn drop(&mut self) {
        if !self.released {
            self.released = true;
            self.pool.release_at(self.pid, Instant::now());
        }
    }
}

#[cfg(test)]
#[path = "ax_refcount_tests.rs"]
mod tests;
