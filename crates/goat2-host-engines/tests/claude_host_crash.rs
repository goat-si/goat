//! #5694 and #5684 end to end through GOAT's Claude launch: a host that dies by SIGKILL leaves Claude's command
//! running; the next host's `claude_factory` ends it. The command never sees Claude's API key.
#![cfg(unix)]

mod claude_crash;

use std::time::Duration;

use claude_crash::{Crash, HOST_CHILD_ENV, alive, gone_within, sigkill};

/// The host child (a run of this test binary with [HOST_CHILD_ENV] set); a no-op in an ordinary test run.
#[tokio::test(flavor = "multi_thread")]
async fn host_child() {
    if let Some(dir) = std::env::var_os(HOST_CHILD_ENV) {
        claude_crash::host_child(std::path::Path::new(&dir)).await;
    }
}

#[test]
fn a_command_claude_starts_never_sees_claudes_api_key() {
    let crash = Crash::new("credentials");
    let host = crash.start_host("host_child", &[]);
    let names = crash.command_env_names();
    sigkill(host);
    let _next = goat2_host_engines::engine::claude::claude_factory(&crash.data(), None);
    assert!(names.iter().any(|name| name == "FAKE_OUT"), "the command saw the CLI's environment");
    assert!(
        !names.iter().any(|name| name == "ANTHROPIC_API_KEY"),
        "#5684: Claude's API key reached the command it started"
    );
}

#[test]
fn the_next_host_ends_the_claude_command_a_sigkilled_host_left_running() {
    let crash = Crash::new("restart");
    let host = crash.start_host("host_child", &[]);
    let pids = crash.running();
    let mut unrelated = {
        use std::os::unix::process::CommandExt;
        std::process::Command::new("sleep").arg("600").process_group(0).spawn().unwrap()
    };
    sigkill(host);
    assert!(alive(pids.command), "the command did not outlive its host (nothing to recover)");

    // The next host builds its Claude driver; that sweeps what the dead host's launches left.
    let _next = goat2_host_engines::engine::claude::claude_factory(&crash.data(), None);
    assert!(
        gone_within(pids.command, Duration::from_secs(20)),
        "#5694: Claude's command outlived its SIGKILLed host and the next host's start"
    );
    assert!(gone_within(pids.shell, Duration::from_secs(5)), "the command's shell survived");
    assert!(gone_within(pids.cli, Duration::from_secs(5)), "the CLI survived");
    assert!(alive(unrelated.id() as i32), "an unrelated process was signalled");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while crash.records_left() > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25)); // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
    assert_eq!(crash.records_left(), 0, "the swept launch's record stayed");
    let _ = unrelated.kill();
    let _ = unrelated.wait();
}
