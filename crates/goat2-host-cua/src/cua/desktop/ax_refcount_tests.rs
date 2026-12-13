//! Deterministic zero-sleep tests for H-08 PID refcount delayed AX release (`AxPidLeasePool`).

use super::*;
use crate::cua::pid_ownership::{PidIdentity, ProcessInspector};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct FakeInspector {
    entries: HashMap<u32, PidIdentity>,
}

impl ProcessInspector for FakeInspector {
    fn inspect(&self, pid: u32) -> Option<PidIdentity> {
        self.entries.get(&pid).cloned()
    }
    fn current_euid(&self) -> u32 {
        501
    }
}

fn pid_id(pid: u32, start_time_us: u64) -> PidIdentity {
    PidIdentity {
        pid,
        ppid: 1,
        uid: 501,
        ruid: 501,
        pgid: pid,
        start_time_us,
        executable_path: Some("/Applications/Notes.app/Contents/MacOS/Notes".to_owned()),
    }
}

#[test]
fn rapid_steps_reuse_pid_lease_and_delayed_release_cleans_up_after_grace() {
    let pool = Arc::new(AxPidLeasePool::new(Duration::from_millis(2_000)));
    let t0 = Instant::now(); // discipline-allow: test-wall-clock synthetic base instant for deterministic offset arithmetic

    // Step 1 acquires PID 4242.
    let g1 = pool.acquire_at(4242, Some(pid_id(4242, 1000)), t0);
    assert_eq!(pool.refcount_of(4242), Some(1));
    assert_eq!(pool.stats().reuse_hits, 0);

    // Overlapping step 2 increments refcount to 2 and hits cache.
    let g2 = pool.acquire_at(
        4242,
        Some(pid_id(4242, 1000)),
        t0 + Duration::from_millis(50),
    );
    assert_eq!(pool.refcount_of(4242), Some(2));
    assert_eq!(pool.stats().reuse_hits, 1);

    // Release both guards -> refcount drops to 0, entry stays warm during grace window.
    g1.release_at(t0 + Duration::from_millis(100));
    assert_eq!(pool.refcount_of(4242), Some(1));
    g2.release_at(t0 + Duration::from_millis(120));
    assert_eq!(pool.refcount_of(4242), Some(0));
    assert_eq!(pool.stats().pending_release_pids, 1);

    // Reap before grace expires -> nothing evicted.
    assert!(
        pool.reap_expired(t0 + Duration::from_millis(1_500))
            .is_empty()
    );
    assert_eq!(pool.stats().delayed_releases, 0);

    // Rapid step 3 within grace window reuses the warm entry and cancels pending release!
    let g3 = pool.acquire_at(
        4242,
        Some(pid_id(4242, 1000)),
        t0 + Duration::from_millis(1_600),
    );
    assert_eq!(pool.refcount_of(4242), Some(1));
    assert_eq!(pool.stats().reuse_hits, 2);
    assert!(pool.next_release_deadline().is_none());

    // Release step 3 and advance past grace window -> cleanly reaped.
    g3.release_at(t0 + Duration::from_millis(1_700));
    assert!(
        pool.reap_expired(t0 + Duration::from_millis(3_699))
            .is_empty()
    );
    let reaped = pool.reap_expired(t0 + Duration::from_millis(3_700));
    assert_eq!(reaped, vec![4242]);
    assert_eq!(pool.refcount_of(4242), None);
    assert_eq!(pool.stats().delayed_releases, 1);
}

#[test]
fn pid_reuse_exit_and_force_release_evict_immediately() {
    let pool = Arc::new(AxPidLeasePool::new(Duration::from_millis(2_000)));
    let t0 = Instant::now(); // discipline-allow: test-wall-clock synthetic base instant for deterministic offset arithmetic

    let g1 = pool.acquire_at(700, Some(pid_id(700, 10)), t0);
    g1.release_at(t0 + Duration::from_millis(10));

    // Same PID with different start_time_us (PID reuse) -> immediately evicts stale entry instead of reusing!
    let g2 = pool.acquire_at(700, Some(pid_id(700, 99)), t0 + Duration::from_millis(20));
    assert_eq!(pool.stats().force_releases, 1);
    assert_eq!(pool.stats().reuse_hits, 0);
    g2.release_at(t0 + Duration::from_millis(30));

    // Process exit detected by inspector -> immediately evicted.
    let inspector = FakeInspector {
        entries: HashMap::new(),
    };
    assert_eq!(pool.evict_exited_or_reused(&inspector), vec![700]);
    assert_eq!(pool.refcount_of(700), None);

    // Emergency stop / force_release_all clears all entries immediately.
    let g3 = pool.acquire_at(800, None, t0);
    let g4 = pool.acquire_at(801, None, t0);
    assert_eq!(pool.force_release_all(), 2);
    assert_eq!(pool.stats().active_pids, 0);
    assert_eq!(pool.stats().pending_release_pids, 0);
    g3.release_at(t0);
    g4.release_at(t0);
}
