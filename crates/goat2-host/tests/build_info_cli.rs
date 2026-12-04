//! PART_HOT_W2 section 3 rule 6: the `goat2` CLI's facade entry (`server::run_cli`, which
//! `bin/goat2.rs` reaches through `server::run_cli_from_env`) stamps goat2-host-kit's build info
//! before it runs the CLI. This file is its own test binary, so its own process:
//! `build_info::is_set` is process-global, and nothing else here may stamp it first.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_host::cli::EXIT_OK;
use goat2_host_kit::build_info;

#[tokio::test]
async fn cli_entry_stamps_the_build_info_first() {
    assert!(
        !build_info::is_set(),
        "nothing in this process has stamped the build info yet"
    );
    // `--help` answers before the CLI resolves a data folder or reaches a host.
    let out = goat2_host::server::run_cli(vec!["--help".to_owned()]).await;
    assert_eq!(out.exit_code, EXIT_OK, "{out:?}");
    assert!(build_info::is_set(), "the CLI entry stamps the build info");
    assert_eq!(build_info::version(), goat2_host::server::version());
}
