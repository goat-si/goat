//! Tests of goat2-host's Pen supervisor that need only its public API (moved out of
//! `src/pen_supervisor.rs`, which keeps the goat2-host facade from growing: goat2-host-src-lines).

use std::time::Duration;

use goat2_host::pen_supervisor::BackoffPolicy;
#[cfg(unix)]
use goat2_host::pen_supervisor::{ControlSocketProbe, HealthProbe};
use goat2_host_testkit as _;
#[cfg(unix)]
use goat2_mesh::pen::{PenChannel, PenNode};

#[test]
fn backoff_policy_doubles_caps_and_resets_after_stable_run() {
    let ms = Duration::from_millis;
    let mut policy = BackoffPolicy::new(ms(100), ms(600), Duration::from_secs(10));

    assert_eq!(policy.next_delay(ms(50)), ms(100));
    assert_eq!(policy.next_delay(ms(50)), ms(200));
    assert_eq!(policy.next_delay(ms(50)), ms(400));
    assert_eq!(policy.next_delay(ms(50)), ms(600));
    assert_eq!(policy.next_delay(ms(50)), ms(600));

    // Stable run resets backoff back to initial.
    assert_eq!(policy.next_delay(Duration::from_secs(10)), ms(100));
    assert_eq!(policy.next_delay(ms(10)), ms(200));
}

#[cfg(unix)]
#[tokio::test]
async fn control_socket_probe_rejects_wedged_accept_only_socket_and_accepts_status_reply() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::Builder::new()
        .prefix("penp")
        .tempdir_in("/tmp")
        .expect("short /tmp tempdir for unix socket");
    std::fs::write(dir.path().join("channel"), "release\n").expect("write channel marker");

    let node = PenNode {
        dir: dir.path().to_path_buf(),
        channel: PenChannel::Release,
    };
    let sock_path = node.socket_path();

    // 1. Accept-only silent server (simulating a wedged control handler) must time out.
    let listener = UnixListener::bind(&sock_path).expect("bind wedged socket");
    let wedged_server = tokio::spawn(async move {
        if let Ok((_stream, _addr)) = listener.accept().await {
            // discipline-allow: test-fixed-sleep holds the accepted connection silent; the probe's own timeout is under test
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    let probe = ControlSocketProbe::new(node.clone(), Duration::from_millis(80));
    let err = probe
        .check()
        .await
        .expect_err("accept-only silent socket must fail status probe");
    assert!(
        err.contains("timed out"),
        "expected timeout error for wedged socket, got: {err}"
    );
    wedged_server.abort();
    let _ = wedged_server.await;
    let _ = std::fs::remove_file(&sock_path);

    // 2. Responsive server replying with status JSON must succeed.
    let listener = UnixListener::bind(&sock_path).expect("bind healthy socket");
    let healthy_server = tokio::spawn(async move {
        let (stream, _addr) = listener.accept().await.expect("accept status probe");
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        let mut req = String::new();
        let n = reader.read_line(&mut req).await.expect("read status req");
        assert!(n > 0);
        let parsed: serde_json::Value =
            serde_json::from_str(req.trim()).expect("valid json request");
        assert_eq!(parsed.get("op").and_then(|v| v.as_str()), Some("status"));
        write_half
            .write_all(b"{\"pid\":123}\n")
            .await
            .expect("write status reply");
        write_half.flush().await.expect("flush status reply");
    });

    let probe = ControlSocketProbe::new(node, Duration::from_secs(2));
    probe
        .check()
        .await
        .expect("responsive status server must pass probe");
    healthy_server.await.expect("healthy server task");
    let _ = std::fs::remove_file(&sock_path);

    // 3. Server returning a non-empty error field must fail.
    let listener = UnixListener::bind(&sock_path).expect("bind error socket");
    let err_server = tokio::spawn(async move {
        let (stream, _addr) = listener.accept().await.expect("accept error probe");
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        let mut req = String::new();
        let _ = reader.read_line(&mut req).await;
        write_half
            .write_all(b"{\"err\":\"daemon wedged\"}\n")
            .await
            .expect("write err reply");
        write_half.flush().await.expect("flush err reply");
    });

    let err = probe
        .check()
        .await
        .expect_err("non-empty err field must fail probe");
    assert!(
        err.contains("daemon wedged"),
        "expected status error message, got: {err}"
    );
    err_server.await.expect("error server task");
}
