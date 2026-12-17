//! The real-server harness of the L2-A services (moved from `svc_l2a_interop.rs` so the FFI tests of
//! `goat2-client-ffi` drive the same programs): children reaped on drop, the fake login service, a relay with extra flags,
//! entitlements, the daemon control socket and the loopback goat2 program (PENSVC/1, the pairing HTTP, a listed client's
//! room key or inner WebSocket). The including test file declares `mod pen_go_support` at its root.

#![allow(dead_code)] // discipline-allow: suppression-reason each test binary uses a different subset of the harness

use crate::pen_go_support::{Node, NodeOptions, READY_TIMEOUT, Relay, Root, goat2_pen};
use goat2_mobile_transport::pen::identity::{
    PenIdentity, base32_id, decode_b64url, decode_key_32, encode_b64url,
};
use goat2_mobile_transport::pen::noise::{service_invite_id, service_psk};
use goat2_mobile_transport::pen::wire::ChannelTag;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

pub type HmacSha256 = Hmac<Sha256>;
pub const ROOM_KEY_B64: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

// ---- Children ----

/// A child killed and reaped on drop, its output drained into `lines`.
pub struct Child {
    pub child: std::process::Child,
    pub lines: mpsc::Receiver<String>,
}

impl Child {
    pub fn spawn(mut cmd: Command) -> Self {
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn child");
        let (tx, lines) = mpsc::channel();
        for pipe in [
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    let _ = tx.send(line);
                }
            });
        }
        Self { child, lines }
    }

    /// The rest of the first line that starts with `prefix` (readiness, bounded by READY_TIMEOUT).
    pub fn line_after(&self, prefix: &str) -> String {
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            let line = self
                .lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| panic!("no line starting with {prefix:?}"));
            if let Some(rest) = line.strip_prefix(prefix) {
                return rest.to_owned();
            }
        }
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn repo_pen() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pen")
}

/// Builds the fake login service once per test binary.
pub fn logintest_bin() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("logintest-l2a");
        let mut cmd = Command::new("go");
        cmd.current_dir(repo_pen())
            .args(["build", "-o"])
            .arg(&out)
            .arg("./internal/logintest/cmd/logintest")
            .env_clear();
        for key in [
            "PATH",
            "HOME",
            "TMPDIR",
            "GOCACHE",
            "GOMODCACHE",
            "GOPATH",
            "GOPROXY",
            "GOFLAGS",
        ] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        assert!(
            cmd.status().expect("go build logintest").success(),
            "go build of logintest failed"
        );
        out
    })
    .clone()
}

/// A goat2-pen command with `node`'s isolated homes under `root` (the harness's Root::command environment).
pub fn pen_command(root: &Root, node: &str) -> Command {
    let mut cmd = Command::new(goat2_pen());
    let home = root.path().join(node);
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root.path().join("home"))
        .env("GOAT2_DATA_DIR", root.path().join("data"))
        .env("GOAT2_PEN_HOME", &home)
        .env("GOAT2_PEN_SSH_DIR", home.join("ssh"))
        .env("GOAT2_PEN_HOSTKEYS", "none")
        .env("GOAT2_PEN_SERVICE", "none")
        .env("GOAT2_PEN_RELAY_RECOVERY", "off");
    cmd
}

/// A relay with extra flags and environment (entitlement key, APNs).
pub fn relay_with(
    root: &Root,
    name: &str,
    args: &[String],
    env: &[(String, String)],
) -> (Child, String) {
    let mut cmd = pen_command(root, name);
    cmd.args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
        .args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let child = Child::spawn(cmd);
    let addr = child.line_after("goat2-pen relay listening on ");
    let addr = addr.split_whitespace().next().expect("address").to_owned();
    (child, format!("http://{addr}"))
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// An entitlement JWT (relay `SignEntitlement`): EdDSA over `b64(header).b64(payload)`.
pub fn mint_entitlement(key: &PenIdentity, kid: &str, account_id: &str) -> String {
    let header = serde_json::json!({ "alg": "EdDSA", "typ": "JWT", "kid": kid }).to_string();
    let payload = serde_json::json!({ "accountId": account_id, "relayAllowed": true, "exp": now_secs() + 3600 }).to_string();
    let input = format!(
        "{}.{}",
        encode_b64url(header.as_bytes()),
        encode_b64url(payload.as_bytes())
    );
    let sig = key.sign_ed25519(input.as_bytes()).expect("sign");
    format!("{input}.{}", encode_b64url(&sig))
}

// ---- The goat2 program on the control socket ----

/// A held `goat2` registration; events (`invite-burned`, `invite-exhausted`) between answers are skipped.
pub struct Ctl {
    pub w: UnixStream,
    pub r: BufReader<UnixStream>,
    pub list_gen: u64,
}

impl Ctl {
    pub fn register(node: &Node, port: u16, key: &[u8; 32]) -> Self {
        let s = UnixStream::connect(node.home.join("control.sock")).expect("control socket");
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut ctl = Self {
            w: s.try_clone().unwrap(),
            r: BufReader::new(s),
            list_gen: 0,
        };
        let a = ctl.op(&format!(
            r#"{{"op":"service.register","name":"goat2","port":{port},"key":"{}"}}"#,
            encode_b64url(key)
        ));
        assert_eq!(a["t"], "registered", "{a}");
        ctl
    }

    pub fn op(&mut self, line: &str) -> serde_json::Value {
        self.w.write_all(line.as_bytes()).unwrap();
        self.w.write_all(b"\n").unwrap();
        loop {
            let mut answer = String::new();
            self.r.read_line(&mut answer).expect("op answer");
            let v: serde_json::Value =
                serde_json::from_str(&answer).unwrap_or_else(|e| panic!("{answer:?}: {e}"));
            if !matches!(v["t"].as_str(), Some("invite-burned" | "invite-exhausted")) {
                return v;
            }
        }
    }

    pub fn invite(&mut self, node: &Node, secret: &[u8; 32]) {
        let noise = decode_key_32(&node.noise_pub_b64).unwrap();
        let id = service_invite_id(ChannelTag::Release, secret);
        let psk = service_psk(ChannelTag::Release, secret, &node.node_id, &noise, "goat2");
        let at = (now_secs() + 300) * 1000;
        let a = self.op(&format!(
            r#"{{"op":"service.invite","id":"{id}","psk":"{}","expiresAt":{at}}}"#,
            encode_b64url(&*psk)
        ));
        assert_eq!(a["t"], "invite", "{a}");
    }

    /// Lists exactly these phone keys and vouches for the list.
    pub fn list(&mut self, keys: &[String]) {
        self.list_gen += 1;
        let clients: Vec<String> = keys
            .iter()
            .map(|k| {
                let id = base32_id(&Sha256::digest(k.as_bytes())[..16]);
                format!(r#"{{"id":"{id}","noisePub":"{k}"}}"#)
            })
            .collect();
        let a = self.op(&format!(
            r#"{{"op":"service.clients","gen":{},"clients":[{}]}}"#,
            self.list_gen,
            clients.join(",")
        ));
        assert_eq!(a["t"], "clients", "{a}");
        let a = self.op(&format!(
            r#"{{"op":"service.clients.vouch","gen":{}}}"#,
            self.list_gen
        ));
        assert_eq!(a["t"], "vouched", "{a}");
    }
}

/// One control call on its own connection.
pub fn ctl_call(node: &Node, line: &str) -> serde_json::Value {
    let mut s = UnixStream::connect(node.home.join("control.sock")).expect("control socket");
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(line.as_bytes()).unwrap();
    s.write_all(b"\n").unwrap();
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).unwrap();
    serde_json::from_str(&answer).unwrap()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PairMode {
    /// POST 202, the first poll 204, then list the phone and answer 200.
    Approve,
    /// POST 202, then list the phone and drop the stream on the first poll (the lost 200).
    LoseThe200,
}

/// The loopback goat2 program: PENSVC/1 for each delivery, then the pairing HTTP or a listed client's HTTP
/// (the room key, or the inner WebSocket).
pub struct Program {
    pub port: u16,
    pub key: [u8; 32],
    pub ctl: Arc<Mutex<Option<Ctl>>>,
    pub pairing_sas: Arc<Mutex<Vec<String>>>,
    pub pair_bodies: Arc<Mutex<Vec<serde_json::Value>>>,
    pub client_keys: Arc<Mutex<Vec<String>>>,
    pub close_codes: Arc<Mutex<Vec<u16>>>,
    pub refuse_clients: Arc<AtomicBool>,
    /// When set, a listed client's inner WebSocket gets this text frame first (the host's phone_hello).
    pub first_frame: Arc<Mutex<Option<String>>>,
    pub _rt: tokio::runtime::Runtime,
}

impl Program {
    pub fn start(mode: PairMode) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let ctl: Arc<Mutex<Option<Ctl>>> = Arc::new(Mutex::new(None));
        let pairing_sas = Arc::new(Mutex::new(Vec::new()));
        let pair_bodies = Arc::new(Mutex::new(Vec::new()));
        let client_keys = Arc::new(Mutex::new(Vec::new()));
        let refuse_clients = Arc::new(AtomicBool::new(false));
        let close_codes = Arc::new(Mutex::new(Vec::new()));
        let codes_t = Arc::clone(&close_codes);
        let first_frame: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let first_t = Arc::clone(&first_frame);
        let (ctl_t, sas_t, bodies_t, keys_t, refuse_t) = (
            Arc::clone(&ctl),
            Arc::clone(&pairing_sas),
            Arc::clone(&pair_bodies),
            Arc::clone(&client_keys),
            Arc::clone(&refuse_clients),
        );
        rt.spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let codes = Arc::clone(&codes_t);
                let first = first_t.lock().unwrap().clone();
                let (ctl, sas, bodies, keys, refuse) = (
                    Arc::clone(&ctl_t),
                    Arc::clone(&sas_t),
                    Arc::clone(&bodies_t),
                    Arc::clone(&keys_t),
                    Arc::clone(&refuse_t),
                );
                tokio::spawn(async move {
                    let refuse = refuse.load(Ordering::Acquire);
                    let Some((tcp, j)) = greet(tcp, &key, refuse).await else {
                        return;
                    };
                    if let Some(p) = j.get("pairing") {
                        sas.lock()
                            .unwrap()
                            .push(p["sas"].as_str().unwrap().to_owned());
                        let phone = p["noisePub"].as_str().unwrap().to_owned();
                        serve_pairing(tcp, mode, phone, ctl, bodies).await;
                    } else if let Some(c) = j.get("client") {
                        keys.lock()
                            .unwrap()
                            .push(c["noisePub"].as_str().unwrap().to_owned());
                        serve_client(tcp, codes, first).await;
                    }
                });
            }
        });
        Self {
            port,
            key,
            ctl,
            pairing_sas,
            pair_bodies,
            client_keys,
            close_codes,
            first_frame,
            refuse_clients,
            _rt: rt,
        }
    }

    pub fn register(&self, node: &Node) {
        let mut ctl = Ctl::register(node, self.port, &self.key);
        ctl.list(&[]);
        *self.ctl.lock().unwrap() = Some(ctl);
    }

    pub fn with_ctl<T>(&self, f: impl FnOnce(&mut Ctl) -> T) -> T {
        f(self.ctl.lock().unwrap().as_mut().expect("registered"))
    }
}

pub fn mac(key: &[u8; 32], parts: &[&[u8]]) -> Vec<u8> {
    let mut m = <HmacSha256 as Mac>::new_from_slice(key).unwrap();
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().to_vec()
}

pub async fn read_line_bytewise(tcp: &mut tokio::net::TcpStream, cap: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let b = tcp.read_u8().await.ok()?;
        if b == b'\n' {
            return Some(out);
        }
        out.push(b);
        if out.len() > cap {
            return None;
        }
    }
}

/// The program's side of PENSVC/1 (contract "Local delivery"); `sabotage` sends a wrong proof so the node refuses
/// the delivery after the phone's session confirmed.
pub async fn greet(
    mut tcp: tokio::net::TcpStream,
    key: &[u8; 32],
    sabotage: bool,
) -> Option<(tokio::net::TcpStream, serde_json::Value)> {
    let line1 = String::from_utf8(read_line_bytewise(&mut tcp, 128).await?).ok()?;
    let nd = decode_b64url(line1.strip_prefix("PENSVC/1 ")?).ok()?;
    let mut ng = [0u8; 32];
    getrandom::fill(&mut ng).unwrap();
    let mut a = mac(key, &[b"goat2-pen-svc/1 goat2", &nd, &ng]);
    if sabotage {
        a[0] ^= 1;
    }
    tcp.write_all(format!("{} {}\n", encode_b64url(&ng), encode_b64url(&a)).as_bytes())
        .await
        .ok()?;
    let line3 = String::from_utf8(read_line_bytewise(&mut tcp, 4096).await?).ok()?;
    let (j, b) = line3.rsplit_once(' ')?;
    assert_eq!(
        decode_b64url(b).ok()?,
        mac(key, &[b"goat2-pen-svc/1 pen", &nd, &ng, j.as_bytes()]),
        "line 3 MAC"
    );
    Some((tcp, serde_json::from_str(j).ok()?))
}

pub async fn read_http(
    r: &mut tokio::io::BufReader<tokio::net::TcpStream>,
) -> Option<(String, Vec<u8>)> {
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        head.push_str(&line);
    }
    let len = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await.ok()?;
    Some((head, body))
}

pub async fn serve_pairing(
    tcp: tokio::net::TcpStream,
    mode: PairMode,
    phone: String,
    ctl: Arc<Mutex<Option<Ctl>>>,
    bodies: Arc<Mutex<Vec<serde_json::Value>>>,
) {
    let mut r = tokio::io::BufReader::new(tcp);
    let mut polls = 0;
    while let Some((head, body)) = read_http(&mut r).await {
        let reply = if head.starts_with("POST /api/pen/pair HTTP/1.1") {
            bodies
                .lock()
                .unwrap()
                .push(serde_json::from_slice(&body).unwrap());
            "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n".to_owned()
        } else if head.starts_with("GET /api/pen/pair/result HTTP/1.1") {
            polls += 1;
            if mode == PairMode::Approve && polls == 1 {
                "HTTP/1.1 204 No Content\r\n\r\n".to_owned()
            } else {
                // The person approved on the machine: the program lists the phone (as GOAT does), then answers.
                let (ctl, phone) = (Arc::clone(&ctl), phone.clone());
                tokio::task::spawn_blocking(move || {
                    ctl.lock().unwrap().as_mut().unwrap().list(&[phone])
                })
                .await
                .unwrap();
                if mode == PairMode::LoseThe200 {
                    return;
                }
                let b = r#"{"deviceId":"dev-1","environmentId":"env-1","label":"Studio"}"#;
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{b}", b.len())
            }
        } else {
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_owned()
        };
        if r.get_mut().write_all(reply.as_bytes()).await.is_err() {
            return;
        }
    }
}

pub async fn serve_client(
    tcp: tokio::net::TcpStream,
    codes: Arc<Mutex<Vec<u16>>>,
    first: Option<String>,
) {
    let mut r = tokio::io::BufReader::new(tcp);
    let Some((head, _)) = read_http(&mut r).await else {
        return;
    };
    if head.starts_with("GET /api/account/room-key HTTP/1.1") {
        let b = format!(
            r#"{{"accountId":"1001","meshId":"mesh-x","epoch":1,"roomKey":"{ROOM_KEY_B64}","relayUrl":null}}"#
        );
        let _ = r
            .get_mut()
            .write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()).as_bytes())
            .await;
        return;
    }
    if head.starts_with("GET /ws HTTP/1.1") {
        let key = head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("sec-websocket-key")
                    .then(|| v.trim().to_owned())
            })
            .expect("websocket key");
        let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        if r.get_mut().write_all(resp.as_bytes()).await.is_err() {
            return;
        }
        let mut ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
            r.into_inner(),
            tokio_tungstenite::tungstenite::protocol::Role::Server,
            None,
        )
        .await;
        use futures_util::StreamExt;
        if let Some(text) = first {
            use futures_util::SinkExt;
            if ws
                .send(tokio_tungstenite::tungstenite::Message::Text(text.into()))
                .await
                .is_err()
            {
                return;
            }
        }
        let (_, mut rx) = ws.split();
        while let Some(Ok(m)) = rx.next().await {
            if let tokio_tungstenite::tungstenite::Message::Close(f) = m {
                codes
                    .lock()
                    .unwrap()
                    .push(f.map(|f| u16::from(f.code)).unwrap_or(0));
            }
        }
    }
}

pub struct World {
    pub root: Root,
    pub relay: Relay,
    pub node: Node,
}

pub fn world() -> World {
    let root = Root::new();
    let relay = Relay::start(&root);
    let node = Node::start(
        &root,
        "a",
        &NodeOptions {
            relays: vec![relay.url()],
            ..Default::default()
        },
    );
    node.wait_uplinks(&[relay.url()]);
    World { root, relay, node }
}
