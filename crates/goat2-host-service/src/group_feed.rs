//! `host.json` `engineGroups`: the engine sessions' process groups (the host's `on_engine_groups`
//! hook) and the groups of the other children that must not outlive the host
//! (`goat2_engine_api::owned_groups`: the shared phone daemon, the speech engine). One counter
//! numbers the snapshots of both, so the newest one written always holds the union.
//!
//! Engine identities are read from the kernel when a snapshot is taken (on a thread when the host
//! reports a change: its hook runs under the host's own lock). An owned group carries the identity
//! read when it was registered, while its leader was still the caller's unreaped child, so a reused
//! pid is never recorded for it. A change of owned groups is written on the caller's thread before
//! `owned_groups::register` returns, and a write that fails (disk full, permissions, host already
//! shutting down) fails the registration, so the caller ends the child instead of running it
//! unrecorded. What stays open: a host SIGKILLed between the spawn and that write.
use std::sync::{Arc, Mutex};

use crate::host_process::{GroupRecord, HostJsonSnapshots, process_identity};

/// The kernel identity of the process leading group `pgid` (start time + executable).
pub fn group_identity(pgid: i32) -> Option<String> {
    u32::try_from(pgid).ok().and_then(process_identity)
}

pub struct GroupFeed {
    snapshots: Arc<HostJsonSnapshots>,
    /// (last snapshot number, the engine groups the host reported last)
    state: Mutex<(u64, Vec<i32>)>,
}

/// The engine groups with their current identities, then every owned group not already listed.
fn records(engines: Vec<i32>, owned: Vec<(i32, Option<String>)>) -> Vec<GroupRecord> {
    let mut out: Vec<GroupRecord> = engines
        .into_iter()
        .filter_map(|pgid| {
            Some(GroupRecord {
                pgid,
                identity: group_identity(pgid)?,
            })
        })
        .collect();
    for (pgid, identity) in owned {
        if let Some(identity) = identity
            && !out.iter().any(|g| g.pgid == pgid)
        {
            out.push(GroupRecord { pgid, identity });
        }
    }
    out
}

impl GroupFeed {
    /// Starts feeding `snapshots`: installs the identity reader, subscribes to owned groups and
    /// writes the groups registered before this host. Hand `engines` the host's engine groups; the
    /// owned groups stop flowing when the subscription drops.
    pub fn start(
        snapshots: Arc<HostJsonSnapshots>,
    ) -> (Arc<Self>, goat2_engine_api::owned_groups::Subscription) {
        goat2_engine_api::owned_groups::set_identity_reader(group_identity);
        let feed = Arc::new(Self {
            snapshots,
            state: Mutex::new((0, Vec::new())),
        });
        let subscription = {
            let feed = feed.clone();
            goat2_engine_api::owned_groups::subscribe(move || feed.publish())
        };
        let _ = feed.publish();
        (feed, subscription)
    }

    /// The host's engine groups changed (written on a thread).
    pub fn engines(&self, groups: Vec<i32>) {
        let mut state = self.state.lock().expect("group feed");
        state.0 += 1;
        state.1 = groups;
        let (seq, engines) = (state.0, state.1.clone());
        let owned = goat2_engine_api::owned_groups::snapshot();
        let snapshots = self.snapshots.clone();
        std::thread::spawn(move || {
            snapshots.write(seq, records(engines, owned));
        });
    }

    /// The owned groups changed: written now. Returns whether `host.json` holds them.
    fn publish(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        state.0 += 1;
        let owned = goat2_engine_api::owned_groups::snapshot();
        self.snapshots
            .write(state.0, records(state.1.clone(), owned))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::host_process::{HostJson, read_host_json};
    use goat2_engine_api::owned_groups::{NotRecorded, register};
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    #[test]
    fn poisoned_feed_refuses_owned_group_publication() {
        let dir = tempfile::tempdir().unwrap();
        let snapshots = Arc::new(HostJsonSnapshots::new(
            dir.path().join("host.json"),
            HostJson::default(),
        ));
        let feed = GroupFeed {
            snapshots,
            state: Mutex::new((0, Vec::new())),
        };
        std::thread::scope(|scope| {
            let result = scope
                .spawn(|| {
                    let _guard = feed.state.lock().unwrap();
                    panic!("poison group feed");
                })
                .join();
            assert!(result.is_err());
        });
        assert!(!feed.publish());
        assert!(!dir.path().join("host.json").exists());
    }

    fn entry(path: &std::path::Path, pgid: i32) -> Option<GroupRecord> {
        read_host_json(path)?
            .engine_groups
            .into_iter()
            .find(|g| g.pgid == pgid)
    }

    fn listed(path: &std::path::Path, pgid: i32) -> bool {
        entry(path, pgid).is_some()
    }

    /// Engine snapshots are written on a thread: wait for the expected state, bounded.
    fn eventually(cond: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        cond()
    }

    fn sleeper() -> std::process::Child {
        std::process::Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap()
    }

    // One test: the owned-group listener is process-wide.
    #[test]
    fn owned_groups_are_on_record_before_register_returns_or_the_registration_fails() {
        let dir = goat2_host_testkit::private_tempdir();
        let path = dir.path().join("host.json");
        let snapshots = Arc::new(HostJsonSnapshots::new(path.clone(), HostJson::default()));
        let (mut engine, mut helper, mut gone) = (sleeper(), sleeper(), sleeper());
        let (engine_pgid, helper_pgid) = (engine.id() as i32, helper.id() as i32);
        let (feed, subscription) = GroupFeed::start(snapshots.clone());

        feed.engines(vec![engine_pgid]);
        assert!(
            eventually(|| listed(&path, engine_pgid)),
            "engine group recorded"
        );
        let guard = register(helper_pgid).expect("recorded");
        // Written before register() returned: no waiting here.
        let recorded = entry(&path, helper_pgid).expect("on record as soon as it is registered");
        assert!(listed(&path, engine_pgid), "beside the engines");
        assert_eq!(
            Some(recorded.identity.clone()),
            group_identity(helper_pgid),
            "with the leader's kernel identity, as kill_leftovers and the app check it"
        );

        // The leader exits and is reaped while still registered: later snapshots keep the identity
        // read at registration, never one read again for a pid the kernel may reuse.
        let _ = helper.kill();
        let _ = helper.wait();
        feed.engines(Vec::new());
        assert!(
            eventually(|| !listed(&path, engine_pgid)),
            "engines ending are written"
        );
        assert_eq!(
            entry(&path, helper_pgid).map(|g| g.identity),
            Some(recorded.identity),
            "the registered identity is kept after the leader is gone"
        );
        drop(guard);
        assert!(!listed(&path, helper_pgid), "released at once");

        // A leader already gone has no identity: refused, nothing recorded.
        let gone_pgid = gone.id() as i32;
        let _ = gone.kill();
        let _ = gone.wait();
        assert_eq!(register(gone_pgid).err(), Some(NotRecorded::NoIdentity));
        assert!(!listed(&path, gone_pgid));

        // host.json can no longer be written (the host is shutting down): the registration fails,
        // so the caller ends its child instead of running it unrecorded.
        snapshots.close();
        let late_pgid = engine.id() as i32;
        assert_eq!(register(late_pgid).err(), Some(NotRecorded::NotWritten));
        assert!(!goat2_engine_api::owned_groups::pgids().contains(&late_pgid));
        drop(subscription);
        let _ = engine.kill();
        let _ = engine.wait();
    }
}
