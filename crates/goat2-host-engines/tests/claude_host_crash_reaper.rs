//! #5694: the reaper a host starts with its first Claude launch ends that launch's commands the moment the host is
//! SIGKILLed, with no next host. Here the reaper is this test binary ([reaper_child]); the host binary's own reaper
//! mode (`goat2-host --claude-orphan-reaper`) runs the same [goat2_engine_claude::process::orphans::run_reaper].
#![cfg(unix)]

mod claude_crash;

use std::ffi::OsString;
use std::time::Duration;

use claude_crash::{Crash, HOST_CHILD_ENV, Unrelated, alive, gone_within, sigkill};

const REAPER_MODE: &str = "claude-test-reaper-mode";

/// The host child, with the reaper enabled the way the host's `main` enables it.
#[tokio::test(flavor = "multi_thread")]
async fn host_child() {
    if let Some(dir) = std::env::var_os(HOST_CHILD_ENV) {
        goat2_engine_claude::process::orphans::enable_reaper_command(
            std::env::current_exe().unwrap(),
            [
                "--exact",
                "--nocapture",
                "--test-threads=1",
                "reaper_child",
                REAPER_MODE,
            ]
            .map(OsString::from)
            .to_vec(),
        );
        claude_crash::host_child(std::path::Path::new(&dir)).await;
    }
}

/// The reaper: `<root> <owner> <host group>` follow [REAPER_MODE]. A no-op in an ordinary test run.
#[test]
fn reaper_child() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(at) = args.iter().position(|arg| arg == REAPER_MODE) {
        let group = args[at + 3].parse().unwrap_or(0);
        goat2_engine_claude::process::orphans::run_reaper(
            args[at + 1].clone().into(),
            &args[at + 2],
            group,
        );
        eprintln!("swept");
    }
}

#[test]
fn the_reaper_ends_the_claude_command_as_soon_as_its_host_is_sigkilled() {
    let crash = Crash::new("reaper");
    let host = crash.start_host("host_child", &[]);
    let pids = crash.running();
    let unrelated = Unrelated::start();
    sigkill(host);
    // No next host starts: the reaper alone ends what the dead host's launch left.
    assert!(
        gone_within(pids.command, Duration::from_secs(20)),
        "#5694: Claude's command outlived its SIGKILLed host"
    );
    assert!(
        gone_within(pids.shell, Duration::from_secs(5)),
        "the command's shell survived"
    );
    assert!(
        gone_within(pids.cli, Duration::from_secs(5)),
        "the CLI survived"
    );
    assert!(alive(unrelated.pid()), "an unrelated process was signalled");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while crash.records_left() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25)); // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
    assert_eq!(crash.records_left(), 0, "the swept launch's record stayed");
    // The reaper has no host to log through, so what it writes to its stderr has to reach a file.
    let log = crash.data().join("claude-processes/reaper.log");
    while std::time::Instant::now() < deadline
        && !std::fs::read_to_string(&log).is_ok_and(|log| log.contains("swept"))
    {
        std::thread::sleep(Duration::from_millis(25)); // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(log.contains("swept"), "{log}");
}
