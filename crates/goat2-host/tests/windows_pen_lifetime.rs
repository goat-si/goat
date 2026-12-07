#![cfg(windows)]

use goat2_host::pen_supervisor::{ProcessSpawner, RealProcessSpawner, SupervisorConfig};
use goat2_host_testkit as _;
use goat2_mesh::pen::PenChannel;
use std::time::Duration;

#[tokio::test]
async fn stopping_the_supervised_pen_releases_only_its_process() {
    let dir = tempfile::tempdir().unwrap();
    let external_dir = tempfile::tempdir().unwrap();
    let launch = |folder: &std::path::Path| {
        let binary = folder.join("pen.cmd");
        std::fs::write(
            &binary,
            "@echo off\r\necho ready>\"%~dp0started\"\r\n:hold\r\nset /p line=\r\ngoto hold\r\n",
        )
        .unwrap();
        let config = SupervisorConfig::new(binary, folder.into(), PenChannel::Release);
        RealProcessSpawner::raw().spawn(&config).unwrap()
    };
    let mut managed = launch(dir.path());
    let mut external = launch(external_dir.path());
    tokio::time::timeout(Duration::from_secs(10), async {
        while !dir.path().join("started").exists() || !external_dir.path().join("started").exists()
        {
            // discipline-allow: test-fixed-sleep bounded polling of a child-owned marker or OS handle
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    managed.terminate().await;
    assert!(!managed.probe_health().await);
    assert!(external.probe_health().await);
    external.terminate().await;
}
