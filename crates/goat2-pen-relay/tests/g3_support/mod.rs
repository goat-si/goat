//! Shared harness helpers for Gate G3 full-stack Go-vs-Rust differential parity tests.
#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_relay::policy::entitlement::{Entitlement, sign_entitlement};
use goat2_pen_relay::serve::keys::EntitlementKeys;
use goat2_pen_relay::serve::server::{ServeOptions, serve_on};
use goat2_pen_relay::{CoreRelayFactory, NoHooks};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::p3a_support::{WAIT, within};

pub struct FullRelay {
    pub pub_addr: String,
    pub admin_addr: Option<String>,
    _child: Option<Child>,
    _stop: Option<oneshot::Sender<()>>,
    _task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for FullRelay {
    fn drop(&mut self) {
        if let Some(tx) = self._stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self._task.take() {
            t.abort();
        }
        if let Some(mut c) = self._child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

pub fn free_loopback_addr() -> String {
    let ln = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    ln.local_addr().unwrap().to_string()
}

pub fn spawn_go_relay(bin: &Path, extra_args: &[String], admin_addr: Option<String>) -> FullRelay {
    let mut cmd = Command::new(bin);
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
        .args(extra_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().expect("spawn go relay serve");
    let stdout = child.stdout.take().unwrap();
    // Wrap child in FullRelay immediately so any panic before listening-line receipt kills and reaps it.
    let mut guard = FullRelay {
        pub_addr: String::new(),
        admin_addr,
        _child: Some(child),
        _stop: None,
        _task: None,
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        let mut line = String::new();
        if r.read_line(&mut line).is_ok() {
            let _ = tx.send(line);
        }
    });
    let line = rx.recv_timeout(WAIT).expect("go relay listening line");
    guard.pub_addr = line
        .strip_prefix("goat2-pen relay listening on ")
        .and_then(|s| s.split_whitespace().next())
        .unwrap_or_else(|| panic!("unexpected go relay line: {line:?}"))
        .to_owned();
    guard
}

pub async fn spawn_rust_relay(mut opts: ServeOptions) -> FullRelay {
    let ln = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pub_addr = ln.local_addr().unwrap().to_string();
    let (admin_tx, admin_rx) = oneshot::channel::<SocketAddr>();
    let has_admin = !opts.admin_listen.is_empty();
    if has_admin {
        opts.admin_ready = Some(Box::new(move |addr| {
            let _ = admin_tx.send(addr);
        }));
    }
    let (ready_tx, ready_rx) = oneshot::channel::<SocketAddr>();
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let factory = CoreRelayFactory;
        let _ = serve_on(
            opts,
            ln,
            async move {
                let _ = stop_rx.await;
            },
            move |addr| {
                let _ = ready_tx.send(addr);
            },
            Arc::new(NoHooks),
            &factory,
        )
        .await;
    });
    within("rust relay ready", ready_rx).await.unwrap();
    let admin_addr = if has_admin {
        Some(
            within("rust admin ready", admin_rx)
                .await
                .unwrap()
                .to_string(),
        )
    } else {
        None
    };
    FullRelay {
        pub_addr,
        admin_addr,
        _child: None,
        _stop: Some(stop_tx),
        _task: Some(task),
    }
}

pub async fn http_req(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, String, String) {
    let mut s = within("connect", TcpStream::connect(addr)).await.unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    let mut buf = req.into_bytes();
    buf.extend_from_slice(body);
    s.write_all(&buf).await.unwrap();
    let mut raw = Vec::new();
    let mut tmp = [0u8; 4096];
    within("read response", async {
        loop {
            match s.read(&mut tmp).await {
                Ok(0) => break,
                Ok(n) => raw.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset && !raw.is_empty() => {
                    break;
                }
                Err(e) => panic!("read response failed: {e}"),
            }
        }
    })
    .await;
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = raw
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("malformed HTTP reply: {raw:?}"));
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, head.to_owned(), body.to_owned())
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub fn make_ent(
    seed: &[u8; 32],
    account_id: &str,
    node_id: &str,
    jti: &str,
    scopes: &[&str],
    browser_workspace: bool,
    exp_offset: i64,
) -> String {
    let now = unix_now();
    let e = Entitlement {
        account_id: account_id.to_owned(),
        node_id: node_id.to_owned(),
        jti: jti.to_owned(),
        scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        relay_allowed: true,
        browser_workspace,
        issued_at: now - 10,
        expires_at: now + exp_offset,
        ..Entitlement::default()
    };
    sign_entitlement(seed, "k1", &e).unwrap()
}

pub async fn connect_uplink(
    pub_addr: &str,
    id: &PenIdentity,
    ent_tok: Option<&str>,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>> {
    let url = format!("ws://{pub_addr}/v1/node/{}", id.node_id());
    let mut req = url.into_client_request().unwrap();
    if let Some(tok) = ent_tok {
        req.headers_mut()
            .insert("authorization", format!("Bearer {tok}").parse().unwrap());
    }
    let (mut ws, _) = within("connect uplink", tokio_tungstenite::connect_async(req))
        .await
        .unwrap();
    let challenge = match within("read challenge", ws.next()).await.unwrap().unwrap() {
        Message::Binary(b) => b,
        other => panic!("expected binary challenge, got {other:?}"),
    };
    let origin = format!("ws://{pub_addr}");
    let answer = goat2_pen_proto::challenge::answer(id, &origin, &challenge).unwrap();
    ws.send(Message::Binary(answer.into())).await.unwrap();
    if ent_tok.is_none() {
        // Sequential readLoop: a pong proves the challenge answer was processed and the uplink is online.
        ws.send(Message::Text("ping".into())).await.unwrap();
        let pong = within("uplink ready pong", ws.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pong, Message::Text("pong".into()));
    }
    ws
}

pub async fn next_close_code(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
) -> Option<u16> {
    loop {
        match within("await close", ws.next()).await {
            Some(Ok(Message::Close(Some(cf)))) => return Some(u16::from(cf.code)),
            Some(Ok(Message::Close(None))) => return Some(1005),
            Some(Ok(_)) => continue,
            Some(Err(WsError::Protocol(_))) | None => return None,
            Some(Err(_)) => return None,
        }
    }
}

pub async fn read_until_contains(stream: &mut TcpStream, acc: &mut String, needle: &str) {
    let mut buf = [0u8; 4096];
    within(needle, async {
        while !acc.contains(needle) {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(n > 0, "stream closed before seeing {needle:?}; got {acc:?}");
            acc.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
    })
    .await;
}

pub fn setup_keys(seed: &[u8; 32]) -> (String, EntitlementKeys) {
    let pk = SigningKey::from_bytes(seed).verifying_key().to_bytes();
    let flag = format!("k1={}", encode_b64url(&pk));
    let mut map = EntitlementKeys::new();
    map.insert("k1".to_owned(), pk);
    (flag, map)
}
