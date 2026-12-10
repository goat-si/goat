//! Snapshot lock poisoning tests.

use super::*;

#[test]
fn poisoned_snapshot_write_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let snapshots = HostJsonSnapshots::new(dir.path().join("host.json"), HostJson::default());
    std::thread::scope(|scope| {
        let result = scope
            .spawn(|| {
                let _guard = snapshots.state.lock().unwrap();
                panic!("poison the snapshot state");
            })
            .join();
        assert!(result.is_err());
    });
    assert!(!snapshots.write(1, Vec::new()));
    assert!(!dir.path().join("host.json").exists());
}

#[test]
fn poisoned_snapshot_owner_update_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let snapshots = HostJsonSnapshots::new(dir.path().join("host.json"), HostJson::default());
    std::thread::scope(|scope| {
        let result = scope
            .spawn(|| {
                let _guard = snapshots.state.lock().unwrap();
                panic!("poison the snapshot state");
            })
            .join();
        assert!(result.is_err());
    });
    assert!(snapshots.set_owner(HostOwner::Service).is_err());
    assert!(!dir.path().join("host.json").exists());
}
