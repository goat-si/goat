//! L2-A services against the real Go servers: a `goat2-pen` relay and daemon built from `pen/`, the fake login
//! service `pen/internal/logintest/cmd/logintest`, and a loopback goat2 program on the daemon's control socket.
//!
//! - a service invite pairing end to end (202, long poll, 200) and the room key over the framed listed stream;
//! - a lost 200 recovered by a listed probe, and a probe that needs the delivery and the inner upgrade;
//! - device login, account admission with the SAS check, approval, then the room key;
//! - two phones sharing sealed presence through a relay account room, a late joiner's replay as one snapshot;
//! - push registration and removal through a relay with APNs configured.
//!
//! Every child runs in the test's own root with a scrubbed environment and is reaped on drop; readiness (a listening
//! line, a control socket, an uplink) is proved before any scenario deadline. A TRACE logger captures every `log`
//! record of the test binary, and the credentials used here must never appear in it.

#![cfg(unix)]

#[path = "../../goat2-client-ffi/tests/pen_go_support/mod.rs"]
mod pen_go_support;

use goat2_mobile_transport::pen::client::{CachedHints, PenDialOptions, dial_session};
use goat2_mobile_transport::pen::failback::SystemClock;
use goat2_mobile_transport::pen::identity::{
    PenIdentity, base32_id, decode_b64url, decode_key_32, encode_b64url,
};
use goat2_mobile_transport::pen::noise::{PqMode, service_invite_id, service_psk};
use goat2_mobile_transport::pen::pathrace::RelayWinnerCache;
use goat2_mobile_transport::pen::session::PenSession;
use goat2_mobile_transport::pen::wire::ChannelTag;
use goat2_mobile_transport::svc::login::{
    AccountAdmitRequest, DevicePoll, LoginPolicy, admit_account_phone, poll_device_token,
    start_device_login,
};
use goat2_mobile_transport::svc::pairing::{
    CheckingOutcome, ListedProbe, PairExchange, PairHooks, PairProbe, PairRequestBody, ProbeResult,
    ServicePair, confirm_by_probe, run_pair_exchange,
};
use goat2_mobile_transport::svc::push::{PushError, register_push_device, unregister_push_device};
use goat2_mobile_transport::svc::room::{
    AccountRoomListener, AccountRoomSub, RelayCredentialPolicy, RoomTimings,
    fetch_account_room_key, room_tag,
};
use hmac::{Hmac, Mac};
use pen_go_support::{Node, NodeOptions, READY_TIMEOUT, Relay, Root, goat2_pen};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;
use zeroize::Zeroizing;

type HmacSha256 = Hmac<Sha256>;

const ROOM_KEY_B64: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

// ---- TRACE capture ----

struct Capture;
static LOGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        LOGS.lock()
            .unwrap()
            .push(format!("{} {} {}", r.level(), r.target(), r.args()));
    }
    fn flush(&self) {}
}

fn capture_logs() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        log::set_logger(&Capture).expect("logger");
        log::set_max_level(log::LevelFilter::Trace);
    });
}

fn logs_mention(needle: &str) -> bool {
    LOGS.lock().unwrap().iter().any(|l| l.contains(needle))
}

// ---- Children ----

/// A child killed and reaped on drop, its output drained into `lines`.
struct Child {
    child: std::process::Child,
    lines: mpsc::Receiver<String>,
}

impl Child {
    fn spawn(mut cmd: Command) -> Self {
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
    fn line_after(&self, prefix: &str) -> String {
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

fn repo_pen() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pen")
}

/// Builds the fake login service once per test binary.
fn logintest_bin() -> PathBuf {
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
fn pen_command(root: &Root, node: &str) -> Command {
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
fn relay_with(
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

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// An entitlement JWT (relay `SignEntitlement`): EdDSA over `b64(header).b64(payload)`.
fn mint_entitlement(key: &PenIdentity, kid: &str, account_id: &str) -> String {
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
struct Ctl {
    w: UnixStream,
    r: BufReader<UnixStream>,
    list_gen: u64,
}

impl Ctl {
    fn register(node: &Node, port: u16, key: &[u8; 32]) -> Self {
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

    fn op(&mut self, line: &str) -> serde_json::Value {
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

    fn invite(&mut self, node: &Node, secret: &[u8; 32]) {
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
    fn list(&mut self, keys: &[String]) {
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
fn ctl_call(node: &Node, line: &str) -> serde_json::Value {
    let mut s = UnixStream::connect(node.home.join("control.sock")).expect("control socket");
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(line.as_bytes()).unwrap();
    s.write_all(b"\n").unwrap();
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).unwrap();
    serde_json::from_str(&answer).unwrap()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PairMode {
    /// POST 202, the first poll 204, then list the phone and answer 200.
    Approve,
    /// POST 202, then list the phone and drop the stream on the first poll (the lost 200).
    LoseThe200,
}

/// The loopback goat2 program: PENSVC/1 for each delivery, then the pairing HTTP or a listed client's HTTP
/// (the room key, or the inner WebSocket).
struct Program {
    port: u16,
    key: [u8; 32],
    ctl: Arc<Mutex<Option<Ctl>>>,
    pairing_sas: Arc<Mutex<Vec<String>>>,
    pair_bodies: Arc<Mutex<Vec<serde_json::Value>>>,
    client_keys: Arc<Mutex<Vec<String>>>,
    close_codes: Arc<Mutex<Vec<u16>>>,
    refuse_clients: Arc<AtomicBool>,
    _rt: tokio::runtime::Runtime,
}

impl Program {
    fn start(mode: PairMode) -> Self {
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
                        serve_client(tcp, codes).await;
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
            refuse_clients,
            _rt: rt,
        }
    }

    fn register(&self, node: &Node) {
        let mut ctl = Ctl::register(node, self.port, &self.key);
        ctl.list(&[]);
        *self.ctl.lock().unwrap() = Some(ctl);
    }

    fn with_ctl<T>(&self, f: impl FnOnce(&mut Ctl) -> T) -> T {
        f(self.ctl.lock().unwrap().as_mut().expect("registered"))
    }
}

fn mac(key: &[u8; 32], parts: &[&[u8]]) -> Vec<u8> {
    let mut m = <HmacSha256 as Mac>::new_from_slice(key).unwrap();
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().to_vec()
}

async fn read_line_bytewise(tcp: &mut tokio::net::TcpStream, cap: usize) -> Option<Vec<u8>> {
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
async fn greet(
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

async fn read_http(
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

async fn serve_pairing(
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

async fn serve_client(tcp: tokio::net::TcpStream, codes: Arc<Mutex<Vec<u16>>>) {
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
        let ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
            r.into_inner(),
            tokio_tungstenite::tungstenite::protocol::Role::Server,
            None,
        )
        .await;
        use futures_util::StreamExt;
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

// ---- The phone ----

fn dial_opts(node: &Node, relay: &str) -> PenDialOptions {
    PenDialOptions {
        channel: ChannelTag::Release,
        node_id: node.node_id.clone(),
        remote_noise_pub: decode_key_32(&node.noise_pub_b64).unwrap(),
        relays: vec![relay.to_owned()],
        direct: vec![],
        service: "goat2".into(),
        ws_path: "/ws".into(),
        pq_mode: PqMode::Prefer,
        offer_rekey: true,
        ask_refusal: true,
        timeout: Duration::from_secs(15),
        allow_loopback_direct: false,
        enforce_relay_allowlist: false,
        fallback_relays: vec![],
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// A pairing record that always owns its attempt.
struct Owner {
    code: Option<String>,
}

impl PairHooks for Owner {
    async fn mark_post_202(&mut self) -> bool {
        true
    }
    fn show_code(&mut self, code: &str) {
        self.code = Some(code.to_owned());
    }
    async fn still_owner(&mut self) -> bool {
        true
    }
    fn canceled(&self) -> bool {
        false
    }
}

fn listed_probe(node: &Node, relay: &str, phone: &Arc<PenIdentity>) -> ListedProbe {
    ListedProbe {
        opts: dial_opts(node, relay),
        identity: Arc::clone(phone),
        winners: Arc::new(RelayWinnerCache::new()),
        cached: CachedHints::default(),
        service: "goat2".into(),
        ws_path: "/ws".into(),
    }
}

struct World {
    root: Root,
    relay: Relay,
    node: Node,
}

fn world() -> World {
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

#[test]
fn a_phone_pairs_through_a_real_service_invite_and_fetches_the_room_key_framed() {
    let w = world();
    let program = Program::start(PairMode::Approve);
    program.register(&w.node);
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).unwrap();
    program.with_ctl(|c| c.invite(&w.node, &secret));
    let phone = Arc::new(PenIdentity::generate().unwrap());
    let rt = runtime();
    rt.block_on(async {
        let (cancel, flag, winners) = (
            Notify::new(),
            AtomicBool::new(false),
            RelayWinnerCache::new(),
        );
        let opts = dial_opts(&w.node, &w.relay.url());
        let pair = ServicePair::open(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            "goat2",
            Zeroizing::new(secret),
        )
        .await
        .expect("service pairing session");
        let mut owner = Owner { code: None };
        let out = run_pair_exchange(
            &pair,
            &PairRequestBody::new("Test Phone", "iOS", "9.9.9", None),
            &mut owner,
        )
        .await;
        assert_eq!(
            out,
            PairExchange::Paired {
                device_id: "dev-1".into(),
                environment_id: "env-1".into(),
                label: "Studio".into()
            }
        );
        assert_eq!(owner.code.as_deref(), Some(pair.code()));
        assert_eq!(
            *program.pairing_sas.lock().unwrap(),
            vec![pair.sas_b64()],
            "both ends derived the same SAS"
        );
        assert_eq!(
            program.pair_bodies.lock().unwrap()[0],
            serde_json::json!({ "name": "Test Phone", "platform": "ios", "appVersion": "9.9.9" })
        );
        // Paired: the phone is now a listed client. The room key comes over the framed stream, in memory.
        let rk = fetch_account_room_key(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            "",
            Duration::ZERO,
        )
        .await
        .expect("room key");
        assert_eq!(rk.status, 200);
        assert_eq!(rk.account_id, "1001");
        assert_eq!(rk.relay_url, "");
        assert_eq!(rk.epoch, Some(1));
        assert_eq!(
            *rk.room_key_bytes().unwrap(),
            std::array::from_fn::<u8, 32, _>(|i| i as u8)
        );
        assert_eq!(
            *program.client_keys.lock().unwrap(),
            vec![phone.noise_pub_b64()]
        );
    });
}

#[test]
fn a_lost_pairing_200_is_recovered_by_a_listed_probe() {
    let w = world();
    let program = Program::start(PairMode::LoseThe200);
    program.register(&w.node);
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).unwrap();
    program.with_ctl(|c| c.invite(&w.node, &secret));
    let phone = Arc::new(PenIdentity::generate().unwrap());
    let rt = runtime();
    rt.block_on(async {
        let (cancel, flag, winners) = (
            Notify::new(),
            AtomicBool::new(false),
            RelayWinnerCache::new(),
        );
        let opts = dial_opts(&w.node, &w.relay.url());
        let pair = ServicePair::open(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            "goat2",
            Zeroizing::new(secret),
        )
        .await
        .expect("service pairing session");
        let out = run_pair_exchange(
            &pair,
            &PairRequestBody::new("Test Phone", "ios", "1", None),
            &mut Owner { code: None },
        )
        .await;
        assert_eq!(
            out,
            PairExchange::NeedsChecking,
            "the stream ended after the 202 without an answer"
        );
        let probe = listed_probe(&w.node, &w.relay.url(), &phone);
        let outcome = confirm_by_probe(&probe, &SystemClock::new(), &cancel, &flag).await;
        assert_eq!(
            outcome,
            CheckingOutcome::Issued { device_id: None },
            "the probe proved the pending key"
        );
    });
}

#[test]
fn a_probe_needs_the_delivery_and_the_inner_upgrade_not_only_noise() {
    let w = world();
    let program = Program::start(PairMode::Approve);
    program.register(&w.node);
    let listed = Arc::new(PenIdentity::generate().unwrap());
    let unlisted = Arc::new(PenIdentity::generate().unwrap());
    program.with_ctl(|c| c.list(&[listed.noise_pub_b64()]));
    let rt = runtime();
    rt.block_on(async {
        assert_eq!(
            listed_probe(&w.node, &w.relay.url(), &listed).probe().await,
            ProbeResult::Issued { device_id: None }
        );
        // The probe closed its socket normally (penPairing.ts closes it with 1000).
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        while program.close_codes.lock().unwrap().is_empty() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the probe never closed its socket"
            );
            tokio::task::yield_now().await;
        }
        assert_eq!(*program.close_codes.lock().unwrap(), vec![1000]);
        assert_eq!(
            listed_probe(&w.node, &w.relay.url(), &unlisted)
                .probe()
                .await,
            ProbeResult::NotIssued
        );
        // The program now refuses each delivery: the node confirms the Noise session and then closes it.
        program.refuse_clients.store(true, Ordering::Release);
        let (cancel, flag, winners) = (
            Notify::new(),
            AtomicBool::new(false),
            RelayWinnerCache::new(),
        );
        let session = PenSession::Listed {
            service: "goat2".into(),
            ask_refusal: true,
        };
        let confirmed = dial_session(
            &dial_opts(&w.node, &w.relay.url()),
            &session,
            &listed,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
        )
        .await;
        assert!(
            confirmed.is_ok(),
            "the Noise session alone confirms: {:?}",
            confirmed.err()
        );
        drop(confirmed);
        assert_eq!(
            listed_probe(&w.node, &w.relay.url(), &listed).probe().await,
            ProbeResult::NotIssued,
            "without the delivery and the inner upgrade the key is not proven"
        );
    });
}

#[test]
fn an_account_phone_is_admitted_after_a_device_login_and_then_reads_the_room_key() {
    let w = world();
    let login = Child::spawn({
        let mut c = Command::new(logintest_bin());
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .args([
                "--listen",
                "127.0.0.1:0",
                "--approve",
                "1001,me@example.com",
            ]);
        c
    });
    let login_url = login.line_after("url ");
    let program = Program::start(PairMode::Approve);
    program.register(&w.node);
    // Bind the running node's mesh to the account (pen/scripts/loginnode.sh).
    let out = pen_command(&w.root, "a")
        .args([
            "login",
            "--login-url",
            &login_url,
            "--relay",
            &w.relay.url(),
            "--name",
            "a",
            "--yes",
            "--no-service",
        ])
        .output()
        .expect("goat2-pen login");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("is bound to"),
        "login failed: {stdout} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let phone = Arc::new(PenIdentity::generate().unwrap());
    let rt = runtime();
    rt.block_on(async {
        let policy = LoginPolicy {
            allow_loopback_http: true,
        };
        let start = start_device_login(
            &phone,
            &login_url,
            "",
            "Test Phone",
            Duration::from_secs(10),
            policy,
        )
        .await
        .expect("device start");
        let mut signed = None;
        for _ in 0..20 {
            match poll_device_token(
                &phone,
                &login_url,
                &start.device_code,
                Duration::from_secs(10),
                policy,
                ChannelTag::Release,
            )
            .await
            .expect("device poll")
            {
                DevicePoll::SignedIn(s) => {
                    signed = Some(s);
                    break;
                }
                DevicePoll::Pending { .. } => {
                    // discipline-allow: test-fixed-sleep the device login's own poll interval (logintest answers at once)
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
        let signed = signed.expect("signed in");
        assert_eq!(signed.account_id, "1001");
        assert!(
            signed.members.iter().any(|m| m.node_id == w.node.node_id),
            "the account's mesh offers the node"
        );
        let (cancel, flag, winners) = (
            Notify::new(),
            AtomicBool::new(false),
            RelayWinnerCache::new(),
        );
        let opts = dial_opts(&w.node, &w.relay.url());
        let request = AccountAdmitRequest {
            assertion_json: signed.assertion_json.to_string(),
            device_name: "Test Phone".into(),
            platform: "ios".into(),
        };
        let queued = admit_account_phone(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            &request,
        )
        .await
        .expect("queued with a matching SAS code");
        assert_eq!(queued.node_id, w.node.node_id);
        assert_eq!(queued.code.len(), 6);
        let pending = ctl_call(&w.node, r#"{"op":"phone.account.pending"}"#);
        assert_eq!(
            pending["requests"][0]["code"],
            queued.code.as_str(),
            "the machine shows the same code"
        );
        let answer = ctl_call(
            &w.node,
            &format!(
                r#"{{"op":"phone.account.answer","id":"{}","accept":true}}"#,
                queued.request_id
            ),
        );
        assert_eq!(answer["state"], "approved", "{answer}");
        assert_eq!(answer["noisePub"], phone.noise_pub_b64().as_str());
        // GOAT lists an approved phone as an ordinary client.
        program.with_ctl(|c| c.list(&[phone.noise_pub_b64()]));
        let rk = fetch_account_room_key(
            &opts,
            &phone,
            &winners,
            &CachedHints::default(),
            &cancel,
            &flag,
            "goat2",
            Duration::from_secs(10),
        )
        .await
        .expect("room key");
        assert_eq!(rk.status, 200);
        assert_eq!(rk.mesh_id, "mesh-x");
    });
}

// ---- The account room and push through a relay ----

#[derive(Default)]
struct Rec {
    events: Mutex<Vec<(String, String)>>,
    changed: Notify,
}

impl Rec {
    fn push(&self, kind: &str, v: String) {
        self.events.lock().unwrap().push((kind.to_owned(), v));
        self.changed.notify_waiters();
    }
    fn presences(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k == "presence")
            .map(|(_, v)| v.clone())
            .collect()
    }
    async fn until(&self, what: &str, f: impl Fn(&[(String, String)]) -> bool) {
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if f(&self.events.lock().unwrap()) {
                return;
            }
            if tokio::time::timeout_at(deadline, changed).await.is_err() {
                panic!(
                    "timed out waiting for {what}: {:?}",
                    self.events.lock().unwrap()
                );
            }
        }
    }
}

impl AccountRoomListener for Rec {
    fn on_presence(&self, s: String) {
        self.push("presence", s);
    }
    fn on_state(&self, s: String) {
        self.push("state", s);
    }
    fn on_error(&self, m: String) {
        self.push("error", m);
    }
}

fn connected(e: &[(String, String)]) -> bool {
    e.iter().any(|(k, v)| k == "state" && v == "connected")
}

fn sees(e: &[(String, String)], node: &str) -> bool {
    e.iter()
        .rev()
        .find(|(k, _)| k == "presence")
        .is_some_and(|(_, p)| p.contains(node))
}

const TEST_POLICY: RelayCredentialPolicy = RelayCredentialPolicy {
    channel: ChannelTag::Release,
    allow_loopback_http: true,
};

#[test]
fn phones_share_sealed_presence_through_a_real_relay_room_and_a_late_joiner_gets_one_snapshot() {
    capture_logs();
    let root = Root::new();
    let issuer = PenIdentity::generate().unwrap();
    let (_relay, url) = relay_with(
        &root,
        "room-relay",
        &[
            format!("--entitlement-key=k1={}", encode_b64url(issuer.sign_pub())),
            "--allow-anonymous-uplink".into(),
        ],
        &[],
    );
    let acct = "acct_room-1";
    let ent = mint_entitlement(&issuer, "k1", acct);
    let room_key: Vec<u8> = (0u8..32).collect();
    let rt = runtime();
    rt.block_on(async {
        let sub = |rec: &Arc<Rec>, ent: &str| {
            AccountRoomSub::subscribe(
                &tokio::runtime::Handle::current(),
                &PenIdentity::generate().unwrap(),
                acct,
                &room_key,
                &url,
                ent,
                Arc::clone(rec) as Arc<dyn AccountRoomListener>,
                &TEST_POLICY,
                RoomTimings::default(),
            )
            .expect("subscribe")
        };
        let (ra, rb, rc) = (
            Arc::new(Rec::default()),
            Arc::new(Rec::default()),
            Arc::new(Rec::default()),
        );
        let a = sub(&ra, &ent);
        let b = sub(&rb, &ent);
        ra.until("a connected", connected).await;
        rb.until("b connected", connected).await;
        let (xa, xb, xc) = ("a".repeat(26), "b".repeat(26), "c".repeat(26));
        a.publish_presence(&xa, "machine A", true, "")
            .await
            .expect("a publishes");
        b.publish_presence(&xb, "machine B", true, "")
            .await
            .expect("b publishes");
        // Barrier: each publisher saw the other, so the relay holds both frames before the third joins.
        rb.until("b sees a", |e| sees(e, &xa)).await;
        ra.until("a sees b", |e| sees(e, &xb)).await;
        let c = sub(&rc, &ent);
        rc.until("c's replay", |e| e.iter().any(|(k, _)| k == "presence"))
            .await;
        let first = rc.presences()[0].clone();
        assert!(
            first.contains(&xa) && first.contains(&xb),
            "the replay is one snapshot of both: {first}"
        );
        // A live frame after the replay is the second callback, never a third.
        a.publish_presence(&xc, "machine C", true, "")
            .await
            .expect("a publishes again");
        rc.until("c sees the live frame", |e| sees(e, &xc)).await;
        assert_eq!(rc.presences().len(), 2, "{:?}", rc.presences());
        // No entitlement: the relay refuses the room.
        let rd = Arc::new(Rec::default());
        let d = sub(&rd, "");
        rd.until("refused", |e| e.iter().any(|(k, _)| k == "error"))
            .await;
        assert!(!connected(&rd.events.lock().unwrap()));
        for s in [&a, &b, &c, &d] {
            s.stop();
        }
        c.stopped().await;
    });
    let entitlement_tail = ent.rsplit('.').next().unwrap().to_owned();
    assert!(
        !logs_mention(&ent) && !logs_mention(&entitlement_tail),
        "the entitlement reached a log record"
    );
    // The auth answer (signPub || signature || room tag) is written below tungstenite: its frame logging never sees
    // the room tag, in hex (frame Display) or as escaped bytes (frame Debug).
    let tag = room_tag(acct, &room_key);
    let tag_hex: String = tag.iter().map(|b| format!("{b:02x}")).collect();
    let escaped = format!("{:?}", hyper::body::Bytes::copy_from_slice(&tag[..12]));
    let escaped = escaped
        .trim_start_matches("b\"")
        .trim_end_matches('"')
        .to_owned();
    assert!(
        !logs_mention(&tag_hex[..24]) && !logs_mention(&escaped),
        "the room tag reached a log record"
    );
    assert!(
        logs_mention("tungstenite"),
        "the capture saw the WebSocket's TRACE records (the check is not vacuous)"
    );
}

#[test]
fn push_registration_round_trips_through_a_real_relay() {
    capture_logs();
    let root = Root::new();
    let issuer = PenIdentity::generate().unwrap();
    let apns_dir = root.path().join("apns");
    std::fs::create_dir_all(&apns_dir).unwrap();
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(key.serialize_der());
    let pem_body: Vec<&str> = b64
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        pem_body.join("\n")
    );
    let key_path = apns_dir.join("key.p8");
    std::fs::write(&key_path, pem).unwrap();
    let env = vec![
        (
            "PEN_APNS_KEY_PATH".to_owned(),
            key_path.display().to_string(),
        ),
        ("PEN_APNS_KEY_ID".to_owned(), "KEYID12345".to_owned()),
        ("PEN_APNS_TEAM_ID".to_owned(), "TEAMID1234".to_owned()),
        ("PEN_APNS_TOPIC".to_owned(), "si.goat.test".to_owned()),
        (
            "PEN_PUSH_STORE_PATH".to_owned(),
            apns_dir.join("push-store.json").display().to_string(),
        ),
    ];
    let (_relay, url) = relay_with(
        &root,
        "push-relay",
        &[
            format!("--entitlement-key=k1={}", encode_b64url(issuer.sign_pub())),
            "--allow-anonymous-uplink".into(),
        ],
        &env,
    );
    let acct = "acct_push-1";
    let ent = mint_entitlement(&issuer, "k1", acct);
    let token = "0011223344556677889900aabbccddeeff00112233445566778899aabbccddee";
    let phone = PenIdentity::generate().unwrap();
    let rt = runtime();
    rt.block_on(async {
        let t = Duration::from_secs(10);
        let reg = register_push_device(
            &phone,
            &url,
            acct,
            "phone-1",
            "ios",
            token,
            "",
            &ent,
            t,
            &TEST_POLICY,
        )
        .await
        .expect("register");
        assert!(
            reg.registered && (200..300).contains(&reg.status_code),
            "{reg:?}"
        );
        let forged = mint_entitlement(&PenIdentity::generate().unwrap(), "k1", acct);
        let err = register_push_device(
            &phone,
            &url,
            acct,
            "phone-1",
            "ios",
            token,
            "",
            &forged,
            t,
            &TEST_POLICY,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                err,
                PushError::Answered {
                    op: "register",
                    status: 403
                }
            ),
            "{err:?}"
        );
        let text = format!("{err} {err:?}");
        assert!(!text.contains(token) && !text.contains(&forged));
        let err = register_push_device(
            &phone,
            &url,
            acct,
            "phone-1",
            "ios",
            token,
            "",
            "",
            t,
            &TEST_POLICY,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                err,
                PushError::Answered {
                    op: "register",
                    status: 401
                }
            ),
            "{err:?}"
        );
        unregister_push_device(&phone, &url, acct, "phone-1", &ent, t, &TEST_POLICY)
            .await
            .expect("unregister");
        unregister_push_device(&phone, &url, acct, "phone-1", &ent, t, &TEST_POLICY)
            .await
            .expect("a second removal is idempotent");
    });
    assert!(
        !logs_mention(&ent) && !logs_mention(token),
        "a push credential reached a log record"
    );
}
