//! Phase 4a-1 (docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md): `goat2-pen-rust up` without
//! `--foreground`, through the real binary on a scratch home. A scratch home (GOAT2_PEN_HOME) never gets an OS
//! service (Go's serviceOptedOut), so these runs start the detached daemon (up --spawn-daemon, then
//! up --foreground with the ready pipe) and never touch this machine's launchd, systemd or Task Scheduler. The
//! service paths themselves are unit-tested with a fake system (src/verbs/os_service/tests.rs).
//!
//! up returns only after the daemon wrote ready (or its own 20 s bound), so no test arms a deadline of its own on
//! the daemon (AGENTS.md fake-child rule); a guard runs down when a test ends, so no daemon outlives it.
#![cfg(unix)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixListener;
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
    // GOAT2_PEN_HOME opts out of every service (Go's serviceOptedOut): the same detached start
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

/// A Go daemon on the node's socket (a status without "impl"): up refuses it before it writes any node file, and the
/// daemon gets nothing but the check (review r1 finding 2).
#[test]
fn up_refuses_a_go_daemon_before_it_writes_anything() {
    let home = Home::new();
    std::fs::create_dir_all(home.pen()).unwrap();
    let listener = UnixListener::bind(home.pen().join("control.sock")).unwrap();
    let go = std::thread::spawn(move || {
        let mut lines = Vec::new();
        // the up answers here; a second connection would be a second request
        if let Ok((mut socket, _)) = listener.accept() {
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            lines.push(line);
            socket
                .write_all(b"{\"nodeId\":\"n\",\"name\":\"go\",\"pid\":1}\n")
                .unwrap();
        }
        lines
    });
    let out = home.cli(&["up", "--no-service"]);
    let seen = go.join().unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("is Go goat2-pen"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(
        seen,
        vec!["{\"op\":\"status\",\"continue\":true}\n".to_owned()]
    );
    for file in ["identity.json", "config.json", "mesh.json", "daemon.log"] {
        assert!(!home.pen().join(file).exists(), "{file} was written");
    }
}

/// A Go service installed for the default folder (its plist or unit under HOME): up without a service refuses and writes
/// nothing, also when GOAT2_PEN_HOME names that folder (review r1 findings 1, 9), and down stops it through its manager.
/// A fake manager records the calls; the definition stays as it is.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_go_service_is_never_run_beside_and_down_stops_it() {
    let user = tempfile::Builder::new()
        .prefix("up4a-go-")
        .tempdir_in("/tmp")
        .unwrap();
    let node = user.path().join(".goat2").join("pen");
    let go = "/Users/u/.local/bin/goat2-pen";
    if cfg!(target_os = "macos") {
        let p = user
            .path()
            .join("Library/LaunchAgents/si.goat.goat2.pen.plist");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, format!("<plist><dict><key>ProgramArguments</key><array><string>{go}</string><string>up</string></array></dict></plist>")).unwrap();
    } else {
        let p = user.path().join(".config/systemd/user/goat2-pen.service");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            format!("[Service]\nExecStart=\"{go}\" up --foreground --service\n"),
        )
        .unwrap();
    }
    let bin = user.path().join("bin");
    let calls = user.path().join("calls");
    std::fs::create_dir_all(&bin).unwrap();
    for manager in ["systemctl", "launchctl"] {
        use std::os::unix::fs::PermissionsExt as _;
        let fake = bin.join(manager);
        let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\n", calls.display());
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = |args: &[&str]| {
        Command::new(rust())
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", user.path())
            .env("GOAT2_PEN_HOME", &node)
            .env("GOAT2_PEN_RELAY_RECOVERY", "off")
            .env("GOAT2_PEN_DIRECT", "off")
            .args(args)
            .output()
            .unwrap()
    };
    let up = run(&["up", "--no-service"]);
    assert_eq!(up.status.code(), Some(1), "{}", text(&up.stderr));
    assert!(text(&up.stderr).contains(go), "{}", text(&up.stderr));
    for file in ["identity.json", "down", "daemon.log", "control.sock"] {
        assert!(!node.join(file).exists(), "{file} was written");
    }
    // the service is installed but idle, and a Go daemon runs beside it: down stops both
    std::fs::create_dir_all(&node).unwrap();
    let listener = UnixListener::bind(node.join("control.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let go = std::thread::spawn(move || {
        let mut seen = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        // discipline-allow: test-wall-clock bounds the wait for the down under test
        while seen.len() < 2 && std::time::Instant::now() < deadline {
            let Ok((mut socket, _)) = listener.accept() else {
                // discipline-allow: test-fixed-sleep bounded poll of a non-blocking listener
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            };
            socket.set_nonblocking(false).unwrap();
            let mut line = String::new();
            BufReader::new(socket.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            socket.write_all(b"{\"ok\":true}\n").unwrap();
            seen.push(line);
        }
        seen
    });
    let down = run(&["down"]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down.stderr));
    assert_eq!(
        go.join().unwrap(),
        [
            "{\"op\":\"status\",\"continue\":true}\n",
            "{\"op\":\"stop\"}\n"
        ]
    );
    assert!(node.join("down").exists(), "a supervisor leaves it stopped");
    let calls = std::fs::read_to_string(&calls).unwrap();
    let stop = if cfg!(target_os = "macos") {
        "bootout"
    } else {
        "stop goat2-pen.service"
    };
    assert!(calls.contains(stop), "{calls}");
}
