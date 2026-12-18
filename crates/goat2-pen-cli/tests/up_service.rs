//! Phase 4a-1 (docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md): `goat2-pen-rust up` without
//! `--foreground`, through the real binary on a scratch home. A scratch home (GOAT2_PEN_HOME) never gets an OS
//! service (Go's serviceOptedOut), so these runs start the detached daemon (up --spawn-daemon, then
//! up --foreground with the ready pipe) and never touch this machine's launchd, systemd or Task Scheduler. The
//! service paths themselves are unit-tested with a fake system (src/verbs/os_service/tests.rs).
//!
//! up returns only after the daemon wrote ready (or its own 20 s bound), so no test arms a deadline of its own on
//! the daemon (AGENTS.md fake-child rule); a guard runs down when a test ends, so no daemon outlives it.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn rust() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_goat2-pen-rust"))
}

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Home {
        Home(
            tempfile::Builder::new()
                .prefix("up4a-")
                .tempdir_in("/tmp")
                .unwrap(),
        )
    }
    fn pen(&self) -> PathBuf {
        self.0.path().join("pen")
    }
    fn cli(&self, args: &[&str]) -> Output {
        let mut c = Command::new(rust());
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.0.path())
            .env("GOAT2_PEN_HOME", self.pen())
            .env("GOAT2_PEN_HOSTKEYS", "none")
            .env("GOAT2_PEN_SSH_USER", "none")
            .env("GOAT2_PEN_SSH_DIR", self.0.path().join("ssh"))
            .env("GOAT2_PEN_RELAY_RECOVERY", "off")
            .env("GOAT2_PEN_DIRECT", "off")
            .args(args);
        c.output().unwrap()
    }
}

/// Stops whatever daemon the test started on its home.
struct Down<'a>(&'a Home);

impl Drop for Down<'_> {
    fn drop(&mut self) {
        let _ = self.0.cli(&["down"]);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn up_no_service_starts_a_detached_daemon_that_answers_and_down_stops_it() {
    let home = Home::new();
    let _down = Down(&home);
    let out = home.cli(&["up", "--no-service"]);
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout {stdout}\nstderr {stderr}"
    );
    assert!(stdout.starts_with("node         "), "{stdout}");
    assert!(stdout.contains("\nfingerprint  "), "{stdout}");
    assert!(stdout.contains("\nmesh         "), "{stdout}");
    // the daemon logs to daemon.log in its home, as Go's detached daemon does
    assert!(home.pen().join("daemon.log").is_file());
    // a second up answers from the running daemon instead of starting another one
    let again = home.cli(&["up", "--no-service"]);
    assert_eq!(again.status.code(), Some(0), "{}", text(&again.stderr));
    assert_eq!(text(&again.stdout).lines().next(), stdout.lines().next());
    let down = home.cli(&["down"]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down.stderr));
    assert_eq!(text(&down.stdout), "stopped pen\n");
}

#[test]
fn a_scratch_home_never_gets_a_service_even_without_no_service() {
    // GOAT2_PEN_HOME opts out of every service (Go's serviceOptedOut): the same detached start, no opt-in needed
    let home = Home::new();
    let _down = Down(&home);
    let out = home.cli(&["up"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with("node         "));
}

#[test]
fn spawn_daemon_without_the_ready_pipe_fails_and_starts_nothing() {
    let home = Home::new();
    let out = home.cli(&["up", "--spawn-daemon"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stderr),
        "pen: --spawn-daemon needs the ready pipe goat2-pen up passes\n"
    );
    assert!(!home.pen().join("control.sock").exists());
}
