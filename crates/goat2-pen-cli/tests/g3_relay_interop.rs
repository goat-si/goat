//! Gate G3 process-level interop: real Go `goat2-pen` daemons and real Rust `goat2-pen-rust` daemons communicating
//! through a live Rust `goat2-pen-rust relay serve` child process, plus admin listener isolation, graceful `SIGTERM`
//! drain, and `--meter-state` round-trip interop between Rust and Go relays.
#![cfg(unix)]

mod g2_support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;

use g2_support::*;
use serde_json::{Value, json};

fn line_reader(r: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut r = BufReader::new(r);
        loop {
            let mut s = String::new();
            match r.read_line(&mut s) {
                Ok(0) | Err(_) => return,
                Ok(_) => {
                    if tx.send(s).is_err() {
                        return;
                    }
                }
            }
        }
    });
    rx
}

struct RelayProc {
    child: Option<Child>,
    dir: tempfile::TempDir,
    url: String,
}

impl RelayProc {
    fn start(bin: &Path, extra_args: &[&str]) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("g3r-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut cmd = Command::new(bin);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", dir.path())
            .current_dir(dir.path())
            .args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
            .args(extra_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.path().join("relay.log"))
                    .unwrap(),
            );
        let mut child = cmd.spawn().expect("spawn relay serve");
        let stdout = child.stdout.take().unwrap();
        let lines = line_reader(stdout);
        let line = lines
            .recv_timeout(WAIT)
            .unwrap_or_else(|e| panic!("relay listening line timed out: {e}"));
        let addr = line
            .strip_prefix("goat2-pen relay listening on ")
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or_else(|| panic!("unexpected relay line: {line:?}"))
            .to_owned();
        RelayProc {
            child: Some(child),
            dir,
            url: format!("http://{addr}"),
        }
    }

    fn sigterm_and_wait(&mut self) -> std::process::ExitStatus {
        let mut child = self.child.take().expect("relay already stopped");
        // Safety: child.id() is our own live child process spawned above.
        unsafe {
            libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
        }
        let log_path = self.dir.path().join("relay.log");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait());
        });
        match rx.recv_timeout(WAIT) {
            Ok(Ok(status)) => status,
            Ok(Err(err)) => panic!("wait for relay child failed: {err}"),
            Err(_) => panic!(
                "relay did not exit cleanly after SIGTERM; log:\n{}",
                std::fs::read_to_string(&log_path).unwrap_or_default()
            ),
        }
    }
}

impl Drop for RelayProc {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn http_get(addr: &str, path: &str, auth: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    stream.set_write_timeout(Some(WAIT)).unwrap();
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    if let Some(tok) = auth {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("bad HTTP response: {raw:?}"));
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, body.to_owned())
}

fn dial_service(
    from: &Node,
    to: &Node,
    early: &[u8],
) -> (UnixStream, BufReader<UnixStream>, Value) {
    let mut s = UnixStream::connect(from.sock()).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    s.set_write_timeout(Some(WAIT)).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    if from.imp == Impl::Rust {
        s.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
            .unwrap();
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert!(line.starts_with("{\"impl\":\"rust\""), "{line}");
    }
    let req = json!({
        "op": "service.dial",
        "nodeId": to.node_id(),
        "noisePub": to.noise_pub(),
        "name": "goat2",
    });
    let mut buf = format!("{req}\n").into_bytes();
    buf.extend_from_slice(early);
    s.write_all(&buf).unwrap();
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    let v = serde_json::from_str(&line).unwrap();
    (s, r, v)
}

fn frame(data: &[u8]) -> Vec<u8> {
    let mut v = (data.len() as u32).to_be_bytes().to_vec();
    v.extend_from_slice(data);
    v
}

#[test]
fn g3_go_and_rust_daemons_interop_through_rust_relay() {
    // Runs all 4 node topologies (Go-Go, Go-Rust, Rust-Go, Rust-Rust) through a live Rust
    // `goat2-pen-rust relay serve --plain --enable-v2-tunnel` child process.
    let relay = RelayProc::start(rust(), &["--enable-v2-tunnel"]);
    for &(ia, ib) in &TOPOLOGIES {
        let mut a = Node::new(ia, &format!("a-{}-{}", ia.label(), ib.label()));
        let mut b = Node::new(ib, &format!("b-{}-{}", ia.label(), ib.label()));
        a.up(&["--relay", &relay.url]);
        b.up(&["--relay", &relay.url]);
        let out = b.join(&a.invite());
        assert!(
            out.status.success(),
            "topology {}-{} join failed: {}",
            ia.label(),
            ib.label(),
            text(&out)
        );
        let mut ids = vec![a.node_id(), b.node_id()];
        ids.sort();
        a.wait_ls("b admitted via Rust relay", |v| member_ids(v) == ids);
        b.wait_ls("a known via Rust relay", |v| member_ids(v) == ids);

        let prog = ServiceProgram::start("goat2", [7; 32]);
        let _holder = Holder::start(&a, ia, &prog);
        let mut payload = frame(b"hello-rust-relay");
        payload.extend(frame(b""));
        let (_s, mut r, reply) = dial_service(&b, &a, &payload);
        assert_eq!(reply["t"], "ready", "{reply}");
        assert_eq!(reply["path"], format!("pen-path v1 relay {}", relay.url));
        let mut got = [0u8; 16];
        r.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hello-rust-relay");
        let mut tail = Vec::new();
        r.read_to_end(&mut tail).unwrap();
        assert!(tail.is_empty());

        // Revoking b via CLI removes it cleanly across the Rust relay.
        let b_name = format!("b-{}-{}", ia.label(), ib.label());
        let rev = a.cli(&["revoke", &b_name]);
        assert!(rev.status.success(), "revoke failed: {}", text(&rev));
        a.wait_ls("b revoked", |v| member_ids(v) == vec![a.node_id()]);
    }
}

#[test]
fn g3_admin_listener_sigterm_drain_and_meter_state_interop() {
    let dir = tempfile::Builder::new()
        .prefix("g3-state-")
        .tempdir_in("/tmp")
        .unwrap();
    let meter_path = dir.path().join("meter.json");
    // Grab a free loopback port for --admin-listen.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let admin_addr = probe.local_addr().unwrap().to_string();
    drop(probe);

    let mut relay = RelayProc::start(
        rust(),
        &[
            "--metered-cap-mib",
            "10",
            "--meter-state",
            meter_path.to_str().unwrap(),
            "--admin-listen",
            &admin_addr,
            "--admin-token",
            "adm-secret",
            "--admin-stream-token",
            "str-secret",
        ],
    );
    let pub_addr = relay.url.trim_start_matches("http://");

    // Public and admin /healthz match Go's exact body.
    let (st, body) = http_get(pub_addr, "/healthz", None);
    assert_eq!(st, 200);
    assert_eq!(body, goat2_pen_relay::contract::HEALTHZ_BODY);

    let (st, body) = http_get(&admin_addr, "/healthz", None);
    assert_eq!(st, 200);
    assert_eq!(body, goat2_pen_relay::contract::HEALTHZ_BODY);

    // Public listener disables admin routes when --admin-listen is active.
    let (st, _) = http_get(pub_addr, "/owner-slot?accountId=acct1", Some("adm-secret"));
    assert_eq!(st, 404);

    // Admin listener serves /entitlement/observe with exact JSON keys and enforces bearer auth.
    let (st, _) = http_get(&admin_addr, "/entitlement/observe", None);
    assert_eq!(st, 401);
    let (st, body) = http_get(&admin_addr, "/entitlement/observe", Some("adm-secret"));
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["admittedUplinks"], 0);
    assert_eq!(v["refusedClients"], 0);

    // Graceful SIGTERM drains cleanly (exit 0) and writes a valid v2 meter state file.
    let status = relay.sigterm_and_wait();
    assert!(status.success(), "SIGTERM exit status: {status:?}");
    let saved = std::fs::read_to_string(&meter_path).unwrap();
    assert!(saved.starts_with("{\"v\":2,\"accounts\":["), "{saved:?}");

    // Verify Go's `goat2-pen relay serve` loads the Rust-written meter state file without error.
    let mut go_relay = RelayProc::start(
        go(),
        &[
            "--metered-cap-mib",
            "10",
            "--meter-state",
            meter_path.to_str().unwrap(),
        ],
    );
    let go_pub = go_relay.url.trim_start_matches("http://");
    let (st, body) = http_get(go_pub, "/healthz", None);
    assert_eq!(st, 200);
    assert_eq!(body, goat2_pen_relay::contract::HEALTHZ_BODY);
    let status = go_relay.sigterm_and_wait();
    assert!(status.success(), "Go SIGTERM exit status: {status:?}");
}
