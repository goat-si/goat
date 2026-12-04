//! `goat2-host stop` against the real binary: the recorded server is asked to stop with the token
//! from host.json, and stop reports success only once that process has exited.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn stop_ends_the_recorded_server_and_waits_for_its_process() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_goat2-host"));
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    let mut serve = cmd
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
