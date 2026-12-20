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

/// A `sleep` child whose identity has been read (so it has started), killed and reaped on drop.
struct Sleeper(std::process::Child, String);
impl Sleeper {
    fn start() -> Self {
        // Owned by the guard at once: a failed wait below still kills and reaps it.
        let mut sleeper = Self(
            std::process::Command::new("sleep")
                .arg("30")
                .spawn()
                .expect("sleep starts"),
            String::new(),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(identity) = process_identity(sleeper.0.id()) {
                sleeper.1 = identity;
                return sleeper;
            }
            // discipline-allow: test-wall-clock polls OS process identity for a real spawned child (moved from host_process.rs)
            assert!(std::time::Instant::now() < deadline, "sleep never started");
            // discipline-allow: test-fixed-sleep polls OS process identity for a real spawned child (moved from host_process.rs)
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn record_for(pid: u32, identity: Option<String>) -> HostJson {
    HostJson {
        pid,
        pgid: pid as i32,
        identity,
        owner: HostOwner::Service,
        instance: "i".into(),
        ..HostJson::default()
    }
}

#[test]
fn a_live_pid_with_another_identity_is_a_reused_pid_and_counts_as_gone() {
    let sleeper = Sleeper::start();
    let pid = sleeper.0.id();
    assert_eq!(process_gone(pid), Some(false), "the pid alone looks alive");
    assert_eq!(process_gone_since(pid, Some(&sleeper.1)), Some(false));
    let other = "Mon Jan  1 00:00:00 2001 goat2-host";
    assert_eq!(process_gone_since(pid, Some(other)), Some(true));
    assert!(!record_gone(&record_for(pid, Some(sleeper.1.clone()))));
    assert!(record_gone(&record_for(pid, Some(other.into()))));
    // No identity, or one of a different group leader, proves nothing beyond the pid.
    assert!(!record_gone(&record_for(pid, None)));
    let mut led_elsewhere = record_for(pid, Some(other.into()));
    led_elsewhere.pgid = 1;
    assert!(!record_gone(&led_elsewhere));
}

#[test]
fn ensure_host_absent_accepts_a_record_whose_pid_was_reused() {
    let sleeper = Sleeper::start();
    let dir = tempfile::tempdir().unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = dir.path().join("host.json");
    let stale = record_for(
        sleeper.0.id(),
        Some("Mon Jan  1 00:00:00 2001 goat2-host".into()),
    );
    write_host_json(&path, &stale).unwrap();
    ensure_host_absent(dir.path()).expect("a reused pid is not the recorded host");
    let live = record_for(sleeper.0.id(), Some(sleeper.1.clone()));
    write_host_json(&path, &live).unwrap();
    assert!(
        ensure_host_absent(dir.path()).is_err(),
        "the recorded process still runs"
    );
}
