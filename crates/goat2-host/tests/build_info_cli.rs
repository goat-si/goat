//! PART_HOT_W2 section 3 rule 6: the `goat2` binary prints the version goat2-host has. It does not link the
//! goat2_host library (bin/goat2.rs), so the binary itself is asked. A build without GOAT2_BUILD_* is "0.0.0" with or
//! without the stamp, so this test cannot see a missing one: `run_main` does not compile without a version instead.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

#[test]
fn the_binary_prints_the_version_of_the_host() {
    // `--version` answers before the CLI resolves a data folder or reaches a host.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_goat2"))
        .args(["--version", "--json"])
        .env_clear()
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let shown: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(shown["version"], goat2_host::server::version(), "{shown}");
}
