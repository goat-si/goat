//! Gate G3 process-level interop: real Go `goat2-pen` daemons and real Rust `goat2-pen-rust` daemons communicating
//! through a live Rust `goat2-pen-rust relay serve` child process, plus admin listener isolation, graceful `SIGTERM`
//! drain, and `--meter-state` round-trip interop between Rust and Go relays.
#![cfg(unix)]

mod g2_support;
mod p3e_support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;

use g2_support::*;
use goat2_pen_proto::wire;
use p3e_support::{CODE_OVER_CAP, RawWs, WsFrame, connect_uplink, identity_for};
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
        // Wrap child immediately in RelayProc so any startup panic still kills and reaps it.
        let mut proc = RelayProc {
            child: Some(child),
            dir,
            url: String::new(),
        };
        let lines = line_reader(stdout);
        let line = lines
            .recv_timeout(WAIT)
            .unwrap_or_else(|e| panic!("relay listening line timed out: {e}"));
        let addr = line
            .strip_prefix("goat2-pen relay listening on ")
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or_else(|| panic!("unexpected relay line: {line:?}"))
            .to_owned();
        proc.url = format!("http://{addr}");
        proc
    }

    fn sigterm_and_wait(&mut self) -> std::process::ExitStatus {
        let mut child = self.child.take().expect("relay already stopped");
        // Safety: child is still exclusively owned and unreaped.
        unsafe {
            libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
        }
        let log_path = self.dir.path().join("relay.log");
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status,
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        // Exclusive Child ownership guarantees kill() cannot signal a recycled PID.
                        let _ = child.kill();
                        let _ = child.wait();
                        panic!(
                            "relay did not exit cleanly after SIGTERM; log:\n{}",
                            std::fs::read_to_string(&log_path).unwrap_or_default()
                        );
                    }
                    std::thread::yield_now();
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("wait for relay child failed: {err}");
                }
            }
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
            "1",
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
    let pub_addr = relay.url.trim_start_matches("http://").to_owned();

    // Public and admin /healthz match Go's exact body.
    let (st, body) = http_get(&pub_addr, "/healthz", None);
    assert_eq!(st, 200);
    assert_eq!(body, goat2_pen_relay::contract::HEALTHZ_BODY);

    let (st, body) = http_get(&admin_addr, "/healthz", None);
    assert_eq!(st, 200);
    assert_eq!(body, goat2_pen_relay::contract::HEALTHZ_BODY);

    // Public listener disables admin routes when --admin-listen is active.
    let (st, _) = http_get(&pub_addr, "/owner-slot?accountId=acct1", Some("adm-secret"));
    assert_eq!(st, 404);

    // Admin listener serves /entitlement/observe with exact JSON keys and enforces bearer auth.
    let (st, _) = http_get(&admin_addr, "/entitlement/observe", None);
    assert_eq!(st, 401);
    let (st, body) = http_get(&admin_addr, "/entitlement/observe", Some("adm-secret"));
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["admittedUplinks"], 0);
    assert_eq!(v["refusedClients"], 0);

    // Drive 700 KiB of real metered traffic through Rust relay before SIGTERM so meter-state is non-empty!
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let metered_node = identity_for(99_001);
    let node_id = metered_node.node_id();
    rt.block_on(async {
        let mut up = connect_uplink(&pub_addr, &metered_node).await.unwrap();
        let mut cli = RawWs::connect(&pub_addr, &format!("/v1/client/{node_id}"))
            .await
            .unwrap();
        cli.send_binary(&[0x55, 1, 2, 3]).await.unwrap();
        let open_raw = match up.next_frame().await.unwrap() {
            WsFrame::Binary(b) => b,
            other => panic!("expected FRAME_OPEN, got {other:?}"),
        };
        let open = wire::MuxFrame::decode(&open_raw).unwrap();
        assert_eq!(open.frame_type, wire::FRAME_OPEN);
        let _ = up.next_frame().await.unwrap();
        let chunk = vec![0x42u8; 700 * 1024];
        up.send_binary(&wire::MuxFrame::data(open.sid, chunk.clone()).encode())
            .await
            .unwrap();
        let got = match cli.next_frame().await.unwrap() {
            WsFrame::Binary(b) => b,
            other => panic!("expected 700 KiB payload, got {other:?}"),
        };
        assert_eq!(got.len(), chunk.len());
        let _ = cli.send_close(1000).await;
        let _ = up.send_close(1000).await;
    });

    // Graceful SIGTERM drains cleanly (exit 0) and writes a non-empty v2 meter state file.
    let status = relay.sigterm_and_wait();
    assert!(status.success(), "SIGTERM exit status: {status:?}");
    let saved = std::fs::read_to_string(&meter_path).unwrap();
    assert!(saved.starts_with("{\"v\":2,\"accounts\":["), "{saved:?}");
    let parsed: Value = serde_json::from_str(&saved).unwrap();
    let accounts = parsed["accounts"].as_array().expect("accounts array");
    assert!(
        !accounts.is_empty(),
        "saved meter state must persist metered usage, got {saved}"
    );
    let persisted_bytes: u64 = accounts.iter().filter_map(|a| a["used"].as_u64()).sum();
    assert!(
        persisted_bytes >= 700 * 1024,
        "expected >= 700 KiB persisted in meter state, got {persisted_bytes} ({saved})"
    );

    // Start Go `goat2-pen relay serve` loading Rust's meter-state file with the same 1 MiB cap, and verify Go
    // enforces the RESTORED remaining allowance (~348 KiB) by closing a 500 KiB transfer with 4430!
    let mut go_relay = RelayProc::start(
        go(),
        &[
            "--metered-cap-mib",
            "1",
            "--meter-state",
            meter_path.to_str().unwrap(),
        ],
    );
    let go_pub = go_relay.url.trim_start_matches("http://").to_owned();
    let (st, body) = http_get(&go_pub, "/healthz", None);
    assert_eq!(st, 200);
    assert_eq!(body, goat2_pen_relay::contract::HEALTHZ_BODY);

    let close_code = rt.block_on(async {
        let mut up = connect_uplink(&go_pub, &metered_node).await.unwrap();
        let mut cli = RawWs::connect(&go_pub, &format!("/v1/client/{node_id}"))
            .await
            .unwrap();
        cli.send_binary(&[0x55, 4, 5, 6]).await.unwrap();
        let open_raw = match up.next_frame().await.unwrap() {
            WsFrame::Binary(b) => b,
            other => panic!("expected FRAME_OPEN on Go relay, got {other:?}"),
        };
        let open = wire::MuxFrame::decode(&open_raw).unwrap();
        let _ = up.next_frame().await.unwrap();
        // Send 500 KiB: below 1 MiB alone, but exceeds 1 MiB when added to the 700 KiB restored from Rust!
        let extra = vec![0x43u8; 500 * 1024];
        up.send_binary(&wire::MuxFrame::data(open.sid, extra).encode())
            .await
            .unwrap();
        let close_code = tokio::time::timeout(WAIT, async {
            loop {
                match cli.next_frame().await {
                    Ok(WsFrame::Close(code)) => return code,
                    Ok(_) => continue,
                    Err(_) => return None,
                }
            }
        })
        .await
        .expect("Go relay must enforce restored cap within timeout");
        assert_eq!(
            close_code,
            Some(CODE_OVER_CAP),
            "Go relay must trip 4430 using Rust's restored 700 KiB meter state"
        );
        let _ = up.send_close(1000).await;
        close_code
    });

    let status = go_relay.sigterm_and_wait();
    assert!(status.success(), "Go SIGTERM exit status: {status:?}");
    account::record_go(
        "restored meter state",
        &[
            format!("health: {st} {body:?}"),
            format!("transfer close: {close_code:?}"),
            format!("SIGTERM exit: {:?}", status.code()),
        ],
    );

    // Immediate SIGTERM right after `listening on` (P2 #6): signal handlers registered before ready line must
    // still exit 0 and flush the meter state cleanly.
    let immediate_meter = dir.path().join("immediate-meter.json");
    let mut imm_relay = RelayProc::start(
        rust(),
        &[
            "--metered-cap-mib",
            "1",
            "--meter-state",
            immediate_meter.to_str().unwrap(),
        ],
    );
    let status = imm_relay.sigterm_and_wait();
    assert!(
        status.success(),
        "immediate SIGTERM after ready line must exit 0: {status:?}"
    );
    assert!(
        immediate_meter.exists(),
        "immediate SIGTERM must still persist meter-state file"
    );
}
