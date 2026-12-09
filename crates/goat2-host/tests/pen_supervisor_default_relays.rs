//! The host's Pen node starts with the channel's default relays (P0 2026-12-09: a fresh install never opened a relay
//! uplink and "Connect device" found no relay a phone may dial). The supervisor sets GOAT2_PEN_DEFAULT_RELAYS on its
//! `goat2-pen up`, which seeds an empty config.json with this build's relays (pen/internal/cli/startconfig.go).
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::time::Duration;

use goat2_host::pen_supervisor::{PenSupervisor, RealProcessSpawner, SupervisorConfig};
use goat2_host_testkit as _;
use goat2_mesh::pen::PenChannel;

#[tokio::test]
async fn the_pen_node_starts_with_the_channels_default_relays() {
    let dir = tempfile::tempdir().unwrap();
    let calls = dir.path().join("calls");
    let fake = dir.path().join("goat2-pen");
    // Every call appends its arguments and the variable; the supervisor asks `version` before it starts `up`.
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\necho \"$* | $GOAT2_PEN_DEFAULT_RELAYS\" >> '{}'\n[ \"$1\" = up ] || exit 0\ntrap 'exit 0' TERM INT\nwhile true; do sleep 1; done\n",
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cfg = SupervisorConfig::new(fake, dir.path().join("pen"), PenChannel::Release);
    cfg.graceful_stop_timeout = Duration::from_secs(2);
    let sup = PenSupervisor::start_with_spawner(cfg, Arc::new(RealProcessSpawner::pen()));
    let up_call = || {
        std::fs::read_to_string(&calls)
            .unwrap_or_default()
            .lines()
            .find(|l| l.starts_with("up "))
            .map(str::to_owned)
    };
    // Bounded wait for the child's proof that it started, before anything else.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let up = loop {
        if let Some(up) = up_call() {
            break up;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the fake goat2-pen never started as up"
        );
        // discipline-allow: test-fixed-sleep bounded poll for the fake child's proof (its call file), never a fixed wait
        tokio::time::sleep(Duration::from_millis(15)).await;
    };
    tokio::time::timeout(Duration::from_secs(5), sup.stop())
        .await
        .expect("supervisor stop completes within deadline");
    assert_eq!(up, "up --foreground --service --zero-relay-anonymous | 1");
}
