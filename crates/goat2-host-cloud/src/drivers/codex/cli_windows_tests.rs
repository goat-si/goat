use std::time::Duration;

use goat2_host_testkit::held_git::HeldGit;

use crate::drivers::codex::follow;
use crate::drivers::shared::cli::{Scratch, windows_tests::git};

/// The task that follows a program is dropped when the host's runtime ends.
#[test]
fn a_followed_program_ends_with_the_hosts_runtime() {
    let held = HeldGit::waiting();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let start = follow::Start {
        command: git(&held),
        input: String::new(),
        folder: Scratch::new().unwrap(),
        account: "windows-tree".into(),
        reserved: None,
        record: None,
        read_only: false,
    };
    let starting = runtime.spawn(follow::start(start));
    let pid = held.started();
    assert!(!starting.is_finished());
    // Bounded: a process that is left behind would hold a reader of the runtime.
    runtime.shutdown_timeout(Duration::from_secs(5));
    assert!(held.ends(pid), "a process outlived the host's runtime");
}
