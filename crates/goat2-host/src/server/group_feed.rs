//! `host.json` `engineGroups`: the engine sessions' process groups (`Host::on_engine_groups`) and the
//! groups of the other children that must not outlive the host (`goat2_engine_api::owned_groups`:
//! the shared phone daemon, the speech helper). One counter numbers the snapshots of both, so the
//! newest one written always holds the union. Identities are read from the kernel off the runtime.
use std::sync::{Arc, Mutex};

use goat2_host_service::host_process::{GroupRecord, HostJsonSnapshots};

pub(super) struct GroupFeed {
    snapshots: Arc<HostJsonSnapshots>,
    /// (last snapshot number, the engine groups the host reported last)
    state: Mutex<(u64, Vec<i32>)>,
}

impl GroupFeed {
    pub(super) fn new(snapshots: Arc<HostJsonSnapshots>) -> Arc<Self> {
        Arc::new(Self {
            snapshots,
            state: Mutex::new((0, Vec::new())),
        })
    }

    /// The host's engine groups changed.
    pub(super) fn engines(&self, groups: Vec<i32>) {
        let mut state = self.state.lock().expect("group feed");
        state.1 = groups;
        self.publish_locked(&mut state);
    }

    /// The owned groups changed (or this host just started and some were registered before it).
    pub(super) fn publish(&self) {
        let mut state = self.state.lock().expect("group feed");
        self.publish_locked(&mut state);
    }

    fn publish_locked(&self, state: &mut (u64, Vec<i32>)) {
        state.0 += 1;
        let seq = state.0;
        let mut groups = state.1.clone();
        for pgid in goat2_engine_api::owned_groups::snapshot() {
            if !groups.contains(&pgid) {
                groups.push(pgid);
            }
        }
        let snapshots = self.snapshots.clone();
        std::thread::spawn(move || {
            let records: Vec<GroupRecord> = groups
                .into_iter()
                .filter_map(|pgid| {
                    Some(GroupRecord {
                        pgid,
                        identity: super::process_identity(pgid)?,
                    })
                })
                .collect();
            snapshots.write(seq, records);
        });
    }
}

/// Feeds `host`'s engine groups and every owned group into `snapshots` until the subscription drops.
pub(super) fn start(
    host: &crate::core::Host,
    snapshots: Arc<HostJsonSnapshots>,
) -> goat2_engine_api::owned_groups::Subscription {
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

    fn listed(path: &std::path::Path, pgid: i32) -> bool {
        read_host_json(path).is_some_and(|h| h.engine_groups.iter().any(|g| g.pgid == pgid))
    }

    /// Snapshots are written on a thread: wait for the expected state, bounded.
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

    #[test]
    fn owned_groups_join_the_engine_groups_in_host_json_until_released() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().join("host.json");
        let snapshots = Arc::new(HostJsonSnapshots::new(path.clone(), HostJson::default()));
        let mut engine = std::process::Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let mut helper = std::process::Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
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
        assert!(
            eventually(|| listed(&path, engine_pgid) && listed(&path, helper_pgid)),
            "an owned group is recorded beside the engines"
        );
        let entry = read_host_json(&path)
            .unwrap()
            .engine_groups
            .into_iter()
            .find(|g| g.pgid == helper_pgid)
            .unwrap();
        assert_eq!(
            Some(entry.identity),
            crate::server::process_identity(helper_pgid),
            "with the leader's kernel identity, as kill_leftovers and the app check it"
        );
        feed.engines(Vec::new());
        assert!(
            eventually(|| !listed(&path, engine_pgid) && listed(&path, helper_pgid)),
            "engines ending keep the owned group"
        );
        drop(guard);
        assert!(eventually(|| !listed(&path, helper_pgid)), "released");
        let _ = engine.kill();
        let _ = helper.kill();
        let _ = engine.wait();
        let _ = helper.wait();
    }
}
