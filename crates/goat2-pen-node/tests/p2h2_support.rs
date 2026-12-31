//! Fixtures of the P2-2b clients wiring tests (included with `#[path]`): a daemon in this process with the sessions,
//! services and clients lanes connected as `wiring::clients` connects them (the live registrations of a real
//! `service.register` holder as the clients lane's `Registrations`, the clients lane as the services lane's
//! `ClientEvents`, P2-D's sessions as `MemberSessions`), lane P2-H's fake account (`p2h_support.rs`), a holder that
//! speaks the registration's ops on a verified control connection, and a program that answers PENSVC/1 with the
//! registration's key, records each identity line `J` and echoes the stream.
//!
//! Every home is a fresh temporary folder; the daemon's ready callback is awaited before any deadline starts.
#![allow(dead_code)]
#![cfg(unix)]

#[path = "p2h_support.rs"]
pub mod h;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use goat2_pen_net::conn::pipe;
use goat2_pen_node::clients::{
    AccountPort, Clients, ClientsConfig, ClientsLane, DirectAddrs, MemberSessions,
};
use goat2_pen_node::services::{ClientEvents, Services, ServicesConfig, ServicesLane};
use goat2_pen_node::sessions::SessionsLane;
use goat2_pen_proto::control::holder::HolderClient;
use goat2_pen_proto::identity::{PenIdentity, decode_key_32, encode_b64url};
use goat2_pen_proto::noise::{PqMode, SessionPayload};
use goat2_pen_proto::tokens::service::{decode_key32, service_mac};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

pub use h::p2d::{self, Node, WAIT, until};
pub use h::{FakeAccount, H, Login, Refused, RustPhone, now_ms};

/// The registration key, 32 bytes of 7 as base64url.
pub const KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc";
pub const KEY_BYTES: [u8; 32] = [7; 32];

/// A program holding `goat2`: proves the key on every delivery, records the identity line and echoes the stream.
pub struct Program {
    pub port: u16,
    pub lines: Arc<Mutex<Vec<serde_json::Value>>>,
    /// Deliveries whose connection ended (the node closed it, or the stream ended).
    pub ended: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Program {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn deliver_one(
    c: tokio::net::TcpStream,
    name: &str,
    lines: Arc<Mutex<Vec<serde_json::Value>>>,
) -> Option<()> {
    let mut r = BufReader::new(c);
    let mut line1 = vec![0u8; 53];
    r.read_exact(&mut line1).await.ok()?;
    let nd = decode_key32(std::str::from_utf8(&line1[9..52]).ok()?)?;
    let ng = [5u8; 32];
    let a = service_mac(&KEY_BYTES, &format!("goat2-pen-svc/1 {name}"), &[&nd, &ng]);
    let answer = format!("{} {}\n", encode_b64url(&ng), encode_b64url(&a));
    r.get_mut().write_all(answer.as_bytes()).await.ok()?;
    let mut line3 = String::new();
    r.read_line(&mut line3).await.ok()?;
    let (j, b) = line3.trim_end().rsplit_once(' ')?;
    let want = service_mac(&KEY_BYTES, "goat2-pen-svc/1 pen", &[&nd, &ng, j.as_bytes()]);
    assert_eq!(b, encode_b64url(&want), "line 3 proves the key");
    lines.lock().unwrap().push(serde_json::from_str(j).unwrap());
    let mut buf = vec![0u8; 4096];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => return Some(()),
            Ok(n) => r.get_mut().write_all(&buf[..n]).await.ok()?,
        }
    }
}

impl Program {
    /// The program of service `name` (its proof names the service).
    pub async fn start(name: &'static str) -> Self {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let ended = Arc::new(AtomicUsize::new(0));
        let (rec, done) = (Arc::clone(&lines), Arc::clone(&ended));
        let task = tokio::spawn(async move {
            while let Ok((c, _)) = l.accept().await {
                let (rec, done) = (Arc::clone(&rec), Arc::clone(&done));
                tokio::spawn(async move {
                    let _ = deliver_one(c, name, rec).await;
                    done.fetch_add(1, Ordering::SeqCst);
                });
            }
        });
        Program {
            port,
            lines,
            ended,
            task,
        }
    }

    /// Waits for the `n`th identity line.
    pub async fn line(&self, n: usize) -> serde_json::Value {
        let lines = Arc::clone(&self.lines);
        until("identity line", || lines.lock().unwrap().len() > n).await;
        self.lines.lock().unwrap()[n].clone()
    }
}

/// A `service.register` holder of `goat2` on a verified control connection.
pub struct Holder {
    r: BufReader<OwnedReadHalf>,
    w: OwnedWriteHalf,
}

impl Holder {
    /// Registers `name` on `port`; the holder and its `registered` answer.
    pub async fn register(node: &Node, port: u16, name: &str) -> (Holder, serde_json::Value) {
        let c = tokio::net::UnixStream::connect(node.s.home.path("control.sock"))
            .await
            .unwrap();
        let (r, w) = c.into_split();
        let mut h = Holder {
            r: BufReader::new(r),
            w,
        };
        h.send(&serde_json::json!({"op": "status", "continue": true}))
            .await;
        assert!(h.json().await.get("impl").is_some());
        h.send(
            &serde_json::json!({"op": "service.register", "name": name, "port": port, "key": KEY}),
        )
        .await;
        let j = h.json().await;
        (h, j)
    }

    pub async fn send(&mut self, v: &serde_json::Value) {
        self.w.write_all(format!("{v}\n").as_bytes()).await.unwrap();
    }

    /// The next line, as JSON.
    pub async fn json(&mut self) -> serde_json::Value {
        let mut l = String::new();
        tokio::time::timeout(WAIT, self.r.read_line(&mut l))
            .await
            .expect("a holder line in time")
            .unwrap();
        serde_json::from_str(&l).unwrap_or_else(|_| panic!("not JSON: {l:?}"))
    }

    /// `service.clients` at `gen` with `clients`; the answer.
    pub async fn list(&mut self, generation: i64, clients: &[HolderClient]) -> serde_json::Value {
        let list: Vec<serde_json::Value> = clients
            .iter()
            .map(
                |c| serde_json::json!({"id": c.id, "noisePub": c.noise_pub, "signPub": c.sign_pub}),
            )
            .collect();
        self.send(
            &serde_json::json!({"op": "service.clients", "gen": generation, "clients": list}),
        )
        .await;
        self.json().await
    }

    /// `service.clients.vouch` at `gen`; the answer.
    pub async fn vouch(&mut self, generation: i64) -> serde_json::Value {
        self.send(&serde_json::json!({"op": "service.clients.vouch", "gen": generation}))
            .await;
        self.json().await
    }

    /// `service.invite`; the answer.
    pub async fn invite(&mut self, id: &str, psk: &[u8; 32], expires_ms: i64) -> serde_json::Value {
        self.send(&serde_json::json!({"op": "service.invite", "id": id, "psk": encode_b64url(psk), "expiresAt": expires_ms}))
            .await;
        self.json().await
    }
}

/// A daemon with the sessions, services and clients lanes connected.
pub struct H2 {
    pub node: Node,
    pub clients: Arc<Clients>,
    pub services: Arc<Services>,
    pub account: Arc<FakeAccount>,
    pub login: Login,
    pub program: Program,
    /// The services lane's `ClientEvents` hook (held weakly by the lane), kept alive here.
    pub events: Option<Arc<dyn ClientEvents>>,
}

/// Wraps the clients lane before it becomes the services lane's `ClientEvents` hook.
pub type WrapEvents = Box<dyn FnOnce(Arc<Clients>) -> Arc<dyn ClientEvents>>;

impl H2 {
    pub async fn start(direct_addrs: Option<Arc<dyn DirectAddrs>>) -> H2 {
        Self::start_with(direct_addrs, true).await
    }

    /// With `connect` false the services lane gets no `ClientEvents` hook and the clients lane no member sessions
    /// (the state before the P2-2b wiring).
    pub async fn start_with(direct_addrs: Option<Arc<dyn DirectAddrs>>, connect: bool) -> H2 {
        let wrap: Option<WrapEvents> =
            connect.then(|| Box::new(|c: Arc<Clients>| c as Arc<dyn ClientEvents>) as WrapEvents);
        Self::start_full(direct_addrs, ServicesConfig::default(), wrap).await
    }

    /// The services lane built from `services`; with `wrap`, the lanes connected and the services lane's hook is
    /// `wrap` of the clients lane, else as [`Self::start_with`] with `connect` false.
    pub async fn start_full(
        direct_addrs: Option<Arc<dyn DirectAddrs>>,
        services: ServicesConfig,
        wrap: Option<WrapEvents>,
    ) -> H2 {
        let connect = wrap.is_some();
        let s = p2d::scratch("node-a", &[]);
        s.found("node-a");
        let mesh = goat2_pen_store::mesh_file::MeshFile::load(&s.home)
            .unwrap()
            .unwrap()
            .set
            .compute_view()
            .mesh_id;
        let (o, log) = p2d::options(&s, PqMode::Prefer);
        let program = Program::start("goat2").await;
        let login = Login::new();
        let account = Arc::new(FakeAccount::bound_to(&mesh, &login));
        let sessions = SessionsLane::new();
        let services = ServicesLane::new(services);
        let mut cfg = ClientsConfig {
            registrations: services.services().client_registrations(),
            account: Arc::clone(&account) as Arc<dyn AccountPort>,
            sessions: Some(sessions.sessions()),
            direct_addrs,
            ..ClientsConfig::default()
        };
        if connect {
            cfg.member_sessions = sessions.sessions() as Arc<dyn MemberSessions>;
        }
        let lane = ClientsLane::new(cfg);
        let node = p2d::start(s, o, log, &sessions, &[&services, &lane]).await;
        let clients = lane.clients().unwrap();
        let events = wrap.map(|wrap| wrap(Arc::clone(&clients)));
        if let Some(events) = &events {
            let weak: Weak<dyn ClientEvents> = Arc::downgrade(events);
            services.services().set_client_events(weak).unwrap();
        }
        H2 {
            node,
            clients,
            services: services.services(),
            account,
            login,
            program,
            events,
        }
    }

    /// Registers `goat2` for [`Self::program`].
    pub async fn register(&self) -> Holder {
        let (holder, j) = Holder::register(&self.node, self.program.port, "goat2").await;
        assert_eq!(j["t"], "registered", "{j}");
        holder
    }

    /// Opens a session from `phone` over a fresh in-memory link.
    pub async fn open(
        &self,
        phone: &PenIdentity,
        kind: u8,
        payload: &SessionPayload,
        psk: Option<[u8; 32]>,
    ) -> Result<RustPhone, Refused> {
        let (mine, theirs) = pipe();
        assert!(self.node.sessions.accept_queue().put(theirs).await);
        RustPhone::open(
            mine,
            &self.node.core.keys().node_id,
            decode_key_32(&self.node.core.keys().noise_pub).unwrap(),
            phone,
            kind,
            payload,
            psk,
        )
        .await
    }
}
