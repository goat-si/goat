//! In-process tests of `logout`: no daemon (the request left and the bounded wait, or a daemon taking it from the
//! file), a Rust daemon answering `account.logout`, a Go daemon refused before it gets anything, and the login
//! service's `forget` through a scripted service on loopback. No production service is reached.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
#[cfg(unix)]
use std::os::unix::net::UnixListener;
use std::sync::mpsc;

use goat2_pen_store::ChannelTag;
use goat2_pen_store::account_state::SIGNOUT_PENDING_FILE;
use serde_json::Value;

use super::*;

/// /tmp on Unix (a control socket's path must stay short); the system's temporary folder elsewhere.
fn scratch_root() -> std::path::PathBuf {
    if cfg!(unix) {
        "/tmp".into()
    } else {
        std::env::temp_dir()
    }
}

fn scratch() -> (tempfile::TempDir, Home) {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let dir = tempfile::Builder::new()
        .prefix("p2g-lo-")
        .tempdir_in(scratch_root())
        .unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    (dir, home)
}

async fn logout(home: &Home, answer: Duration) -> (i32, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_with(home, answer, &mut out, &mut err).await;
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// One connection of a fake daemon: the check answered (Rust or Go), then the request returned and `answer` sent.
#[cfg(unix)]
fn daemon_once(home: &Home, rust: bool, answer: &'static str) -> std::thread::JoinHandle<String> {
    let l = UnixListener::bind(home.path("control.sock")).unwrap();
    std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        let check: &[u8] = if rust {
            b"{\"impl\":\"rust\"}\n"
        } else {
            b"{\"version\":\"go\"}\n"
        };
        s.write_all(check).unwrap();
        line.clear();
        let _ = r.read_line(&mut line);
        if !line.is_empty() {
            let _ = writeln!(s, "{answer}");
        }
        line
    })
}

#[tokio::test]
async fn no_daemon_leaves_the_request_and_waits_a_bounded_time() {
    let (_d, home) = scratch();
    let started = Instant::now();
    let (code, out, err) = logout(&home, Duration::from_millis(300)).await;
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "no pen daemon answered; it signs out as soon as one runs\n"
    );
    assert!(err.is_empty());
    assert_eq!(
        std::fs::read(home.path(SIGNOUT_PENDING_FILE)).unwrap(),
        b"1\n"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_the_socket_did_not_reach_takes_the_request_from_the_file() {
    let (_d, home) = scratch();
    let h = home.clone();
    // A daemon honouring the request: it removes the file once it has seen it.
    let taker = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !sign_out_pending(&h) && Instant::now() < deadline {
            // discipline-allow: test-fixed-sleep bounded poll of a condition, never a sleep then read
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_file(h.path(SIGNOUT_PENDING_FILE)).unwrap();
    });
    let (code, out, _) = logout(&home, Duration::from_secs(10)).await;
    taker.join().unwrap();
    assert_eq!((code, out.as_str()), (0, "not signed in\n"));
}

#[cfg(unix)] // a Unix-socket fake daemon
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rust_daemon_signs_out_on_account_logout() {
    let (_d, home) = scratch();
    let d = daemon_once(&home, true, r#"{"signedOut":true,"hadAccount":true}"#);
    let (code, out, err) = logout(&home, SIGN_OUT_ANSWER).await;
    let req: Value = serde_json::from_str(&d.join().unwrap()).unwrap();
    assert_eq!(req, serde_json::json!({"op": "account.logout"}));
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "signed out on this machine; this node stays in its mesh (goat2-pen leave leaves it)\n"
    );
    assert!(!home.path(SIGNOUT_PENDING_FILE).exists());
}

#[cfg(unix)] // a Unix-socket fake daemon
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_go_daemon_is_refused_before_account_logout() {
    let (_d, home) = scratch();
    let d = daemon_once(&home, false, "{}");
    let (code, out, err) = logout(&home, SIGN_OUT_ANSWER).await;
    assert_eq!(
        d.join().unwrap(),
        "",
        "the Go daemon got nothing after the check line"
    );
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert!(
        err.starts_with("pen: the daemon did not sign out: the daemon at ")
            && err.ends_with("goat2-pen-rust drives only a Rust daemon\n"),
        "{err}"
    );
    assert!(!home.path(SIGNOUT_PENDING_FILE).exists());
}

/// A login service answering every request 200 and handing over each body.
fn forget_service() -> (String, mpsc::Receiver<(String, String)>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut first = String::new();
            let _ = r.read_line(&mut first);
            let mut len = 0;
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; len];
            let _ = r.read_exact(&mut body);
            let _ = tx.send((first, String::from_utf8_lossy(&body).into_owned()));
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
            );
        }
    });
    (url, rx)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_login_is_forgotten_at_the_service_then_removed() {
    let (_d, home) = scratch();
    let (id, _) = home.ensure_identity().unwrap();
    let (url, seen) = forget_service();
    let saved = format!(
        "{{\n  \"loginUrl\": \"{url}\",\n  \"sub\": \"s\",\n  \"email\": \"a\\u001b@b\",\n  \"meshId\": \"m1\"\n}}\n"
    );
    std::fs::write(home.path(LOGIN_FILE), saved).unwrap();
    let (code, out, err) = logout(&home, Duration::from_millis(100)).await;
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "signed out of a@b; this node stays in mesh m1 (goat2-pen leave leaves it)\nno pen daemon answered; it signs out as soon as one runs\n"
    );
    assert!(!home.path(LOGIN_FILE).exists());
    let (line, body) = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(line.starts_with("POST /v1/mesh/forget "), "{line}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["nodeId"], id.node_id().as_str());
    assert_eq!(v["by"], id.sign_pub_b64().as_str());
}

/// login.json is read with Go's json.Unmarshal rules (cli/login.go:56-60, 555): mixed-case member names still name the
/// fields (Go's logout exits 0), and a member of another type fails with Go's type error and keeps the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_json_is_read_with_go_rules() {
    let (_d, home) = scratch();
    home.ensure_identity().unwrap();
    let (url, seen) = forget_service();
    let saved =
        format!(r#"{{"LoginURL":"{url}","SUB":"s","Email":"a@b","meshid":"m1","extra":true}}"#);
    std::fs::write(home.path(LOGIN_FILE), saved).unwrap();
    let (code, out, err) = logout(&home, Duration::from_millis(100)).await;
    assert_eq!(code, 0, "{err}");
    assert!(
        out.starts_with("signed out of a@b; this node stays in mesh m1 "),
        "{out}"
    );
    let (line, _) = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(line.starts_with("POST /v1/mesh/forget "), "{line}");
    assert!(!home.path(LOGIN_FILE).exists());

    std::fs::write(home.path(LOGIN_FILE), br#"{"loginUrl":5}"#).unwrap();
    let (code, _, err) = logout(&home, Duration::from_millis(10)).await;
    assert_eq!(
        (code, err.as_str()),
        (
            1,
            "pen: state: login.json: json: cannot unmarshal number into Go struct field loginState.loginUrl of type string\n"
        )
    );
    assert!(home.path(LOGIN_FILE).exists());
}

#[tokio::test]
async fn a_saved_login_without_an_identity_fails_as_go() {
    let (_d, home) = scratch();
    std::fs::write(
        home.path(LOGIN_FILE),
        b"{\"loginUrl\":\"http://127.0.0.1:9\"}",
    )
    .unwrap();
    let (code, _, err) = logout(&home, Duration::from_millis(10)).await;
    assert_eq!((code, err.as_str()), (1, "pen: file does not exist\n"));
    assert!(home.path(LOGIN_FILE).exists());
}
