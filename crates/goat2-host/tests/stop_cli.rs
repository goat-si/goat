//! `goat2-host stop` against the real binary: the recorded server is asked to stop with the token
//! from host.json, and stop reports success only once that process has exited.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn stop_ends_the_recorded_server_and_waits_for_its_process() {
    let dir = tempfile::tempdir().unwrap();
    let mut serve = Command::new(env!("CARGO_BIN_EXE_goat2-host"))
        .args(["serve", "--port", "0", "--data-dir"])
        .arg(dir.path())
        .env("GOAT2_ENGINE", "fake")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let host_json = dir.path().join("host.json");
    let deadline = Instant::now() + Duration::from_secs(20);
    while goat2_host::server::status(dir.path())["running"] != true {
        assert!(Instant::now() < deadline, "the server never answered");
        std::thread::sleep(Duration::from_millis(100));
    }
    let record = goat2_host::server::read_host_json(&host_json).unwrap();
    assert_eq!(record.pid, serve.id());
    // Reap it as its real parent would (an unreaped child stays a zombie and keeps its pid).
    let (exited_tx, exited_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = exited_tx.send(serve.wait());
    });
    let report = goat2_host::server::request_stop(dir.path()).unwrap();
    assert_eq!(report["stopped"], true, "{report}");
    // Reported only after the process is gone.
    assert!(
        exited_rx.recv_timeout(Duration::from_secs(1)).is_ok(),
        "stop reported success but the process had not exited"
    );
    assert!(
        !host_json.exists(),
        "a clean stop removes its own host.json"
    );
    let again = goat2_host::server::request_stop(dir.path()).unwrap();
    assert_eq!(again["stopped"], false);
}
// Final review cdfd3e8de3 finding 1: a signal-driven stop is marked under the lifecycle lock before
// shutdown, so a detach sent after the signal is refused, never answered 200 by a host that ends.
#[cfg(unix)]
#[test]
fn a_detach_after_sigterm_is_never_accepted() {
    use std::io::{Read, Write};
    let dir = tempfile::tempdir().unwrap();
    let mut serve = Command::new(env!("CARGO_BIN_EXE_goat2-host"))
        .args(["serve", "--port", "0", "--data-dir"])
        .arg(dir.path())
        .env("GOAT2_ENGINE", "fake")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while goat2_host::server::status(dir.path())["running"] != true {
        assert!(Instant::now() < deadline, "the server never answered");
        std::thread::sleep(Duration::from_millis(100));
    }
    let record = goat2_host::server::read_host_json(&dir.path().join("host.json")).unwrap();
    let token = record.token.clone().unwrap();
    // SAFETY: signals our own child.
    unsafe {
        libc::kill(serve.id() as i32, libc::SIGTERM);
    }
    let mut accepted = 0;
    for _ in 0..50 {
        let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", record.port)) else {
            break;
        };
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let req = format!(
            "POST /lifecycle/detach HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\n\r\n"
        );
        if s.write_all(req.as_bytes()).is_err() {
            break;
        }
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        if out.starts_with("HTTP/1.0 200") || out.starts_with("HTTP/1.1 200") {
            accepted += 1;
        }
    }
    let _ = serve.wait();
    assert_eq!(
        accepted, 0,
        "a detach was accepted by a host that was stopping"
    );
}
