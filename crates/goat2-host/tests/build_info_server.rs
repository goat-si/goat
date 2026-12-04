//! PART_HOT_W2 section 3 rule 6: `server::start*` stamps goat2-host-kit's build info before the
//! crates below the facade read it. This file is its own test binary, so its own process:
//! `build_info::is_set` is process-global, and nothing else here may stamp it first.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host_kit::build_info;

#[tokio::test]
async fn server_start_stamps_the_build_info_first() {
    assert!(
        !build_info::is_set(),
        "nothing in this process has stamped the build info yet"
    );
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: None,
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    })
    .await
    .unwrap();
    assert!(build_info::is_set(), "server::start stamps the build info");
    assert_eq!(build_info::version(), goat2_host::server::version());
    // The first stamp wins: a later set changes nothing.
    build_info::set("not-this-build".to_owned());
    assert_eq!(build_info::version(), goat2_host::server::version());
    running.shutdown().await;
}
