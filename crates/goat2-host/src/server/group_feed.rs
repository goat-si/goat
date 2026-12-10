//! `host.json` `engineGroups`: the engine sessions' process groups (`Host::on_engine_groups`) and the
//! groups of the other children that must not outlive the host (`goat2_engine_api::owned_groups`:
//! the shared phone daemon, the speech engine). One counter numbers the snapshots of both, so the
//! newest one written always holds the union.
//!
//! Engine identities are read from the kernel when a snapshot is taken (off the runtime when the
//! host reports a change, as before). An owned group carries the identity read when it was
//! registered, while its leader was still our unreaped child, so a reused pid is never recorded
//! for it. A change of owned groups is written on the caller's thread before
//! `owned_groups::register` returns: a helper is on record before it is used, and a host SIGKILLed
//! right after the spawn still leaves it findable (the app's forced stop, the next host start).
use std::sync::{Arc, Mutex};

use goat2_host_service::host_process::{GroupRecord, HostJsonSnapshots};

pub(super) struct GroupFeed {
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
                identity: super::process_identity(pgid)?,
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
    pub(super) fn new(snapshots: Arc<HostJsonSnapshots>) -> Arc<Self> {
        Arc::new(Self {
            snapshots,
            state: Mutex::new((0, Vec::new())),
        })
    }

    /// The host's engine groups changed (called under the host's own lock: written on a thread).
    pub(super) fn engines(&self, groups: Vec<i32>) {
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

    /// The owned groups changed (or this host just started and some were registered before it):
    /// written now, before the registration returns.
    pub(super) fn publish(&self) {
        let mut state = self.state.lock().expect("group feed");
        state.0 += 1;
        let owned = goat2_engine_api::owned_groups::snapshot();
        self.snapshots
            .write(state.0, records(state.1.clone(), owned));
    }
}

/// Feeds `host`'s engine groups and every owned group into `snapshots` until the subscription drops.
pub(super) fn start(
    host: &crate::core::Host,
    snapshots: Arc<HostJsonSnapshots>,
) -> goat2_engine_api::owned_groups::Subscription {
    goat2_engine_api::owned_groups::set_identity_reader(super::process_identity);
    let feed = GroupFeed::new(snapshots);
    {
        let feed = feed.clone();
        host.on_engine_groups(move |_seq, groups| feed.engines(groups));
    }
    let subscription = {
        let feed = feed.clone();
        goat2_engine_api::owned_groups::subscribe(move || feed.publish())
    };
    feed.publish();
    subscription
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use goat2_host_service::host_process::{HostJson, read_host_json};
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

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

    #[test]
    fn owned_groups_join_the_engine_groups_in_host_json_until_released() {
        goat2_engine_api::owned_groups::set_identity_reader(crate::server::process_identity);
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().join("host.json");
        let snapshots = Arc::new(HostJsonSnapshots::new(path.clone(), HostJson::default()));
        let (mut engine, mut helper) = (sleeper(), sleeper());
        let (engine_pgid, helper_pgid) = (engine.id() as i32, helper.id() as i32);

        let feed = GroupFeed::new(snapshots);
        let _sub = {
            let feed = feed.clone();
            goat2_engine_api::owned_groups::subscribe(move || feed.publish())
        };
        feed.engines(vec![engine_pgid]);
        assert!(
            eventually(|| listed(&path, engine_pgid)),
            "engine group recorded"
        );
        let guard = goat2_engine_api::owned_groups::register(helper_pgid).unwrap();
        // Written before register() returned: no waiting here.
        let recorded = entry(&path, helper_pgid).expect("on record as soon as it is registered");
        assert!(listed(&path, engine_pgid), "beside the engines");
        assert_eq!(
            Some(recorded.identity.clone()),
            crate::server::process_identity(helper_pgid),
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
        let _ = engine.kill();
        let _ = engine.wait();
    }
}
