//! Shared fixtures of lane P2-H's live tests (included with `#[path]`): a daemon in this process with the sessions and
//! clients lanes on a scratch home, a fake goat2 registration (lane P2-E's port) with a loopback program that records
//! each identity line and echoes the stream, a fake account (lane P2-G's port) bound to a test login key, a Rust phone
//! that runs the phone's Noise initiator (`goat2-pen-proto`'s `InitiatorHandshake`, the code
//! `goat2-mobile-transport` re-exports since X-1) and Pen stream records over an in-memory link, and the Go reference
//! phone: P1-A's Go initiator built with a `go build -overlay` file that adds a mode running
//! `pen/internal/phoneoracle`'s account phone exchange with a known Noise key (no file under `pen/` changes).
//!
//! Every home is a fresh temporary folder; every Go child runs with the host's variables scrubbed, proves it started
//! (its ready line) before any deadline, and is killed and reaped on drop.
#![allow(dead_code)]
#![cfg(unix)]

#[path = "p2d_support.rs"]
pub mod p2d;

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{BoxConn, Conn, Inbox, Link, LinkError, pipe};
use goat2_pen_node::clients::{
    AccountLock, AccountPort, Bound, Clients, ClientsConfig, ClientsLane, CommitFn, Delivered,
    DeniedPhone, Goat2Reg, Holder, Registrations, SignIn,
};
use goat2_pen_node::runtime::Core;
use goat2_pen_node::services::DeliveryError;
use goat2_pen_node::sessions::SessionsLane;
use goat2_pen_proto::control::holder::HolderClient;
use goat2_pen_proto::identity::{PenIdentity, base32_id, encode_b64url};
use goat2_pen_proto::login::{Assertion, LoginBinding, LoginKey, login_kid};
use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::noise::{CipherState, InitiatorHandshake, NoiseError, PqMode, SessionPayload};
use goat2_pen_proto::stream::StreamRecord;
use goat2_pen_proto::wire::ChannelTag;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};
use zeroize::Zeroizing;

pub use p2d::{Node, WAIT, until};

pub const LOGIN_URL: &str = "https://login.example";
pub const ACCOUNT: &str = "acc1";

pub fn now_ms() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// A test login service key.
pub struct Login {
    pub key: PenIdentity,
}

impl Login {
    pub fn new() -> Self {
        Login {
            key: PenIdentity::generate().unwrap(),
        }
    }

    pub fn binding(&self) -> LoginBinding {
        LoginBinding {
            login_url: LOGIN_URL.into(),
            key: LoginKey {
                kid: login_kid(self.key.sign_pub()),
                pub_b64: self.key.sign_pub_b64(),
            },
            sub: "s1".into(),
            account_id: Some(ACCOUNT.into()),
            provider: Some("google".into()),
        }
    }

    /// An assertion for `noise` and `sign` issued now: its `{"body","sig"}` JSON.
    pub fn assertion_json(&self, noise: &[u8; 32], sign: &str) -> String {
        let iat = now_ms() / 1000;
        let body = serde_json::json!({
            "v": 1, "iss": LOGIN_URL, "kid": login_kid(self.key.sign_pub()), "sub": "s1", "email": "a@example.com",
            "signPub": sign, "noisePub": encode_b64url(noise), "iat": iat, "exp": iat + 600,
            "accountId": ACCOUNT, "provider": "google",
        })
        .to_string();
        let mut msg = b"pen-login/1 assertion".to_vec();
        msg.extend_from_slice(&Sha256::digest(body.as_bytes()));
        let sig = self.key.sign_ed25519(&msg).unwrap();
        format!(
            "{{\"body\":\"{}\",\"sig\":\"{}\"}}",
            encode_b64url(body.as_bytes()),
            encode_b64url(&sig)
        )
    }

    pub fn assertion(&self, noise: &[u8; 32], sign: &str) -> Assertion {
        serde_json::from_str(&self.assertion_json(noise, sign)).unwrap()
    }
}

/// Lane P2-G's account as these tests set it.
pub struct FakeAccount {
    pub bound: Mutex<Option<Bound>>,
    pub deleting: AtomicBool,
    pub sign_in: Mutex<SignIn>,
    pub denied: Mutex<HashSet<String>>,
    lock: Mutex<()>,
}

impl FakeAccount {
    pub fn bound_to(mesh_id: &str, login: &Login) -> Self {
        FakeAccount {
            bound: Mutex::new(Some(Bound {
                mesh_id: mesh_id.into(),
                account_id: ACCOUNT.into(),
                bound_account_id: ACCOUNT.into(),
                binding: login.binding(),
            })),
            deleting: AtomicBool::new(false),
            sign_in: Mutex::new(SignIn {
                signed_in: true,
                generation: 1,
                account_id: ACCOUNT.into(),
            }),
            denied: Mutex::new(HashSet::new()),
            lock: Mutex::new(()),
        }
    }
}

impl AccountPort for FakeAccount {
    fn bound(&self, _view: &View) -> Option<Bound> {
        self.bound.lock().unwrap().clone()
    }
    fn deleting(&self) -> bool {
        self.deleting.load(Ordering::SeqCst)
    }
    fn sign_in(&self) -> SignIn {
        self.sign_in.lock().unwrap().clone()
    }
    fn denied(&self, sign_pub: &str, _now_ms: i64) -> bool {
        self.denied.lock().unwrap().contains(sign_pub)
    }
    fn deny(&self, who: &DeniedPhone<'_>, _now_ms: i64) -> Result<(), String> {
        self.denied.lock().unwrap().insert(who.sign_pub.to_owned());
        Ok(())
    }
    fn lock(&self) -> Box<dyn AccountLock + '_> {
        Box::new(self.lock.lock().unwrap())
    }
}

/// The goat2 registration's live invite.
pub struct Invite {
    /// The instance's handle (a new invite with the same id gets a new one).
    pub instance: u64,
    pub id: String,
    pub psk: [u8; 32],
    pub expires_ms: i64,
    pub budget: u32,
    pub burned: bool,
}

#[derive(Default)]
pub struct RegState {
    /// The goat2 registration's id, None while GOAT runs no Pen service.
    pub id: Option<String>,
    pub generation: i64,
    pub vouched: i64,
    pub clients: Vec<HolderClient>,
    pub invite: Option<Invite>,
    /// Lines the program was told (`invite-exhausted`, `invite-burned`).
    pub told: Vec<String>,
    /// When set, the next burn reports it was reached and waits to be released.
    pub burn_gate: Option<Gate>,
}

/// A one-shot pause inside a port call.
pub struct Gate {
    pub reached: std::sync::mpsc::Sender<()>,
    pub release: std::sync::mpsc::Receiver<()>,
}

/// Lane P2-E's registrations as these tests set them, delivering to [`Program`].
pub struct FakeRegs {
    pub st: Mutex<RegState>,
    pub program: std::net::SocketAddr,
    pub slots: AtomicUsize,
}

impl FakeRegs {
    fn live(&self, reg: &str) -> bool {
        self.st.lock().unwrap().id.as_deref() == Some(reg)
    }

    /// Lists `clients` at the next generation, vouched.
    pub fn list(&self, clients: Vec<HolderClient>) {
        let mut st = self.st.lock().unwrap();
        st.generation += 1;
        st.vouched = st.generation;
        st.clients = clients;
    }
}

struct SlotGuard(Arc<FakeRegs>);
impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.0.slots.fetch_add(1, Ordering::SeqCst);
    }
}

pub struct RegsHandle(pub Arc<FakeRegs>);

impl Registrations for RegsHandle {
    fn holder(&self, name: &str, noise_pub: &str) -> Holder {
        let st = self.0.st.lock().unwrap();
        match (&st.id, name) {
            (Some(id), "goat2") => Holder::Goat2(Goat2Reg {
                id: id.clone(),
                generation: st.generation,
                vouched: st.vouched,
                listed: st
                    .clients
                    .iter()
                    .find(|c| c.noise_pub == noise_pub)
                    .cloned(),
            }),
            (_, "other") => Holder::Other,
            _ => Holder::None,
        }
    }
    fn current(&self, reg: &str) -> bool {
        self.0.live(reg)
    }
    fn listed(&self, reg: &str, noise_pub: &str) -> Option<HolderClient> {
        let st = self.0.st.lock().unwrap();
        (st.id.as_deref() == Some(reg)).then_some(())?;
        st.clients
            .iter()
            .find(|c| c.noise_pub == noise_pub)
            .cloned()
    }
    fn listed_anywhere(&self, noise_pub: &str) -> bool {
        self.0
            .st
            .lock()
            .unwrap()
            .clients
            .iter()
            .any(|c| c.noise_pub == noise_pub)
    }
    fn client_by_id(&self, id: &str) -> Option<HolderClient> {
        let st = self.0.st.lock().unwrap();
        st.id.as_ref()?;
        st.clients.iter().find(|c| c.id == id).cloned()
    }
    fn pairing_open(&self, reg: &str, invite: &str, now: &dyn Fn() -> i64) -> bool {
        let st = self.0.st.lock().unwrap();
        st.id.as_deref() == Some(reg)
            && st.invite.as_ref().is_some_and(|i| {
                i.id == invite && !i.burned && now() < i.expires_ms && i.budget > 0
            })
    }
    fn spend_pairing(
        &self,
        reg: &str,
        invite: &str,
        now: &dyn Fn() -> i64,
    ) -> Option<(Zeroizing<[u8; 32]>, u64)> {
        let mut st = self.0.st.lock().unwrap();
        (st.id.as_deref() == Some(reg)).then_some(())?;
        let i = st
            .invite
            .as_mut()
            .filter(|i| i.id == invite && !i.burned && now() < i.expires_ms && i.budget > 0)?;
        i.budget -= 1;
        let (psk, done, id, instance) = (i.psk, i.budget == 0, i.id.clone(), i.instance);
        if done {
            st.told.push(format!("invite-exhausted {id}"));
        }
        Some((Zeroizing::new(psk), instance))
    }
    fn burn_pairing(&self, reg: &str, instance: u64, now: &dyn Fn() -> i64) -> bool {
        let gate = self.0.st.lock().unwrap().burn_gate.take();
        if let Some(g) = gate {
            let _ = g.reached.send(());
            let _ = g.release.recv();
        }
        let mut st = self.0.st.lock().unwrap();
        if st.id.as_deref() != Some(reg) {
            return false;
        }
        let Some(i) = st
            .invite
            .as_mut()
            .filter(|i| i.instance == instance && !i.burned && now() < i.expires_ms)
        else {
            return false;
        };
        i.burned = true;
        let id = i.id.clone();
        st.told.push(format!("invite-burned {id}"));
        true
    }
    fn deliver(
        &self,
        _core: Arc<Core>,
        reg: String,
        _remote: [u8; 32],
        commit: CommitFn,
    ) -> BoxFuture<'static, Result<Delivered, DeliveryError>> {
        let (regs, addr) = (Arc::clone(&self.0), self.0.program);
        Box::pin(async move {
            let fail = |e: String| DeliveryError {
                cause: "dial",
                error: e,
            };
            let mut conn = tokio::net::TcpStream::connect(addr)
                .await
                .map_err(|e| fail(e.to_string()))?;
            if !regs.live(&reg) {
                return Err(DeliveryError {
                    cause: "replaced",
                    error: "ended".into(),
                });
            }
            let j = commit()?;
            conn.write_all(format!("{j}\n").as_bytes())
                .await
                .map_err(|e| fail(e.to_string()))?;
            Ok(Delivered {
                conn,
                commit: Box::new(()),
            })
        })
    }
    fn acquire(&self) -> Option<Box<dyn Send>> {
        self.0
            .slots
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .ok()
            .map(|_| Box::new(SlotGuard(Arc::clone(&self.0))) as Box<dyn Send>)
    }
}

/// Makes [`Program`] wait for `later`, then answer `answer` and close its side while the phone's is open.
pub const ANSWER_LATER: &[u8] = b"answer later";

/// The program: records each identity line and echoes the stream after it.
pub struct Program {
    pub addr: std::net::SocketAddr,
    pub lines: Arc<Mutex<Vec<String>>>,
    /// Lets the program answer [`ANSWER_LATER`].
    pub later: Arc<tokio::sync::Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Program {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Program {
    pub async fn start() -> Self {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let rec = Arc::clone(&lines);
        let later = Arc::new(tokio::sync::Notify::new());
        let answer = Arc::clone(&later);
        let task = tokio::spawn(async move {
            while let Ok((c, _)) = l.accept().await {
                let (rec, later) = (Arc::clone(&rec), Arc::clone(&answer));
                tokio::spawn(async move {
                    let mut r = tokio::io::BufReader::new(c);
                    let mut j = String::new();
                    if r.read_line(&mut j).await.unwrap_or(0) == 0 {
                        return;
                    }
                    rec.lock().unwrap().push(j.trim_end().to_owned());
                    let mut buf = vec![0u8; 4096];
                    while let Ok(n) = r.read(&mut buf).await {
                        if &buf[..n] == ANSWER_LATER {
                            later.notified().await;
                            let _ = r.get_mut().write_all(b"answer").await;
                            break;
                        }
                        if n == 0 || r.get_mut().write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        Program {
            addr,
            lines,
            later,
            task,
        }
    }

    /// Waits for the `n`th identity line.
    pub async fn line(&self, n: usize) -> serde_json::Value {
        let lines = Arc::clone(&self.lines);
        until("identity line", || lines.lock().unwrap().len() > n).await;
        serde_json::from_str(&self.lines.lock().unwrap()[n]).unwrap()
    }
}

/// A daemon with the sessions and clients lanes, a registration and an account.
pub struct H {
    pub node: Node,
    pub clients: Arc<Clients>,
    pub regs: Arc<FakeRegs>,
    pub account: Arc<FakeAccount>,
    pub login: Login,
    pub program: Program,
}

pub const REG: &str = "reg-1";

impl H {
    pub async fn start() -> H {
        Self::start_with(|_| {}).await
    }

    pub async fn start_with(f: impl FnOnce(&mut ClientsConfig)) -> H {
        let s = p2d::scratch("node-a", &[]);
        s.found("node-a");
        let mesh = goat2_pen_store::mesh_file::MeshFile::load(&s.home)
            .unwrap()
            .unwrap()
            .set
            .compute_view()
            .mesh_id;
        let (o, log) = p2d::options(&s, PqMode::Prefer);
        let program = Program::start().await;
        let regs = Arc::new(FakeRegs {
            st: Mutex::new(RegState {
                id: Some(REG.into()),
                ..RegState::default()
            }),
            program: program.addr,
            slots: AtomicUsize::new(512),
        });
        let login = Login::new();
        let account = Arc::new(FakeAccount::bound_to(&mesh, &login));
        let sessions = SessionsLane::new();
        let mut cfg = ClientsConfig {
            registrations: Arc::new(RegsHandle(Arc::clone(&regs))),
            account: Arc::clone(&account) as Arc<dyn AccountPort>,
            sessions: Some(sessions.sessions()),
            ..ClientsConfig::default()
        };
        f(&mut cfg);
        let lane = ClientsLane::new(cfg);
        let node = p2d::start(s, o, log, &sessions, &[&lane]).await;
        let clients = lane.clients().unwrap();
        H {
            node,
            clients,
            regs,
            account,
            login,
            program,
        }
    }

    pub fn node_noise(&self) -> [u8; 32] {
        goat2_pen_proto::identity::decode_key_32(&self.node.core.keys().noise_pub).unwrap()
    }

    /// A listed client entry for `phone`.
    pub fn entry(phone: &PenIdentity) -> HolderClient {
        HolderClient {
            id: base32_id(phone.noise_pub()),
            noise_pub: phone.noise_pub_b64(),
            sign_pub: phone.sign_pub_b64(),
        }
    }

    /// Opens a session from `phone` over a fresh in-memory link.
    pub async fn open(
        &self,
        phone: &PenIdentity,
        kind: u8,
        payload: &SessionPayload,
        psk: Option<[u8; 32]>,
    ) -> Result<RustPhone, Refused> {
        self.open_on(phone, kind, payload, psk, pipe()).await
    }

    pub async fn open_on(
        &self,
        phone: &PenIdentity,
        kind: u8,
        payload: &SessionPayload,
        psk: Option<[u8; 32]>,
        (mine, theirs): (BoxConn, BoxConn),
    ) -> Result<RustPhone, Refused> {
        assert!(self.node.sessions.accept_queue().put(theirs).await);
        RustPhone::open(
            mine,
            &self.node.core.keys().node_id,
            self.node_noise(),
            phone,
            kind,
            payload,
            psk,
        )
        .await
    }

    /// One control request on a verified connection; its answer.
    pub async fn op(&self, line: serde_json::Value) -> serde_json::Value {
        let sock = self.node.s.home.path("control.sock");
        let mut c = tokio::net::UnixStream::connect(&sock).await.unwrap();
        c.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
            .await
            .unwrap();
        let mut r = tokio::io::BufReader::new(c);
        let mut first = String::new();
        r.read_line(&mut first).await.unwrap();
        r.get_mut()
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        let mut ans = String::new();
        tokio::time::timeout(WAIT, r.read_line(&mut ans))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&ans).unwrap()
    }
}

/// A streaming control connection (a watch op).
pub struct Watch(tokio::io::BufReader<tokio::net::UnixStream>);

impl Watch {
    pub async fn json(&mut self) -> serde_json::Value {
        let mut l = String::new();
        tokio::time::timeout(WAIT, self.0.read_line(&mut l))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&l).unwrap()
    }
}

impl H {
    /// Sends `line` on a verified connection and keeps it for the lines that follow.
    pub async fn watch(&self, line: serde_json::Value) -> Watch {
        let mut c = tokio::net::UnixStream::connect(self.node.s.home.path("control.sock"))
            .await
            .unwrap();
        c.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
            .await
            .unwrap();
        let mut r = tokio::io::BufReader::new(c);
        let mut first = String::new();
        r.read_line(&mut first).await.unwrap();
        r.get_mut()
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        Watch(r)
    }
}

/// How the node refused a phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Code(u16),
    Explained(String),
    /// Message 2 did not verify (a wrong PSK).
    BadMessage2,
}

/// The phone's side of one session.
pub struct RustPhone {
    pub conn: BoxConn,
    send: Mutex<CipherState>,
    recv: Mutex<CipherState>,
    pub handshake_hash: [u8; 32],
}

impl RustPhone {
    pub async fn open(
        conn: BoxConn,
        node_id: &str,
        node_noise: [u8; 32],
        phone: &PenIdentity,
        kind: u8,
        payload: &SessionPayload,
        psk: Option<[u8; 32]>,
    ) -> Result<Self, Refused> {
        let (hs, m1) = InitiatorHandshake::start(
            ChannelTag::Release,
            kind,
            node_id,
            node_noise,
            phone,
            psk,
            payload,
            PqMode::Prefer,
            true,
        )
        .unwrap();
        conn.send(&m1).await.map_err(|e| Refused::Code(e.code()))?;
        let m2 = tokio::time::timeout(WAIT, conn.recv())
            .await
            .unwrap()
            .map_err(|e| Refused::Code(e.code()))?;
        let pending = match hs.read_message2(&m2) {
            Ok(p) => p,
            Err(NoiseError::ExplainedRefusal { reason }) => return Err(Refused::Explained(reason)),
            Err(_) => return Err(Refused::BadMessage2),
        };
        let (records, s) = pending.confirm().unwrap();
        for r in records {
            conn.send(&r).await.map_err(|e| Refused::Code(e.code()))?;
        }
        Ok(RustPhone {
            conn,
            send: Mutex::new(s.send),
            recv: Mutex::new(s.recv),
            handshake_hash: s.handshake_hash,
        })
    }

    /// One raw record.
    pub async fn send_raw(&self, p: &[u8]) -> Result<(), LinkError> {
        let ct = self.send.lock().unwrap().encrypt_record(p).unwrap();
        self.conn.send(&ct).await
    }

    pub async fn recv_raw(&self) -> Result<Vec<u8>, LinkError> {
        let ct = tokio::time::timeout(WAIT, self.conn.recv())
            .await
            .expect("recv in time")?;
        Ok(self.recv.lock().unwrap().decrypt_record(&ct).unwrap())
    }

    /// One Pen stream DATA record.
    pub async fn send_data(&self, p: &[u8]) -> Result<(), LinkError> {
        self.send_raw(&StreamRecord::Data(p.to_vec()).encode().unwrap())
            .await
    }

    /// The next stream bytes (CREDIT records skipped).
    pub async fn recv_data(&self) -> Result<Vec<u8>, LinkError> {
        loop {
            match StreamRecord::decode(&self.recv_raw().await?).unwrap() {
                StreamRecord::Data(d) => return Ok(d),
                StreamRecord::Fin => return Ok(Vec::new()),
                _ => {}
            }
        }
    }

    /// The code the node closes the session with.
    pub async fn closed(&self) -> u16 {
        loop {
            match tokio::time::timeout(WAIT, self.conn.recv())
                .await
                .expect("closed in time")
            {
                Ok(_) => {}
                Err(e) => return e.code(),
            }
        }
    }
}

// ---- the Go reference phone ----

const OVERLAY: &str = r#"package main

import (
	"context"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/phoneoracle"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
)

func init() {
	if os.Getenv("P2H_PHONE") == "" {
		return
	}
	os.Exit(p2hPhone())
}

func p2hPhone() int {
	var s spec
	if err := json.Unmarshal([]byte(os.Getenv("P2H_CASE")), &s); err != nil {
		fmt.Fprintln(os.Stderr, "p2h:", err)
		return 1
	}
	priv, _ := hex.DecodeString(os.Getenv("P2H_NOISE_PRIV"))
	id, err := phoneoracle.IdentityFromNoiseKey(priv)
	if err != nil {
		fmt.Fprintln(os.Stderr, "p2h:", err)
		return 1
	}
	noisePub, err := ident.DecodeKey(s.NoisePub)
	if err != nil {
		fmt.Fprintln(os.Stderr, "p2h:", err)
		return 1
	}
	mode, _ := session.ParsePQMode(s.PQ)
	session.SetPQMode(mode)
	fmt.Fprintf(os.Stderr, "initiator-ready %s\n", base64.RawURLEncoding.EncodeToString(id.NoisePub))
	conn := newPipeConn(os.Stdin, os.Stdout)
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	out := map[string]any{}
	if os.Getenv("P2H_PHONE") == "admit" {
		label := phoneoracle.AdmitLabel(os.Getenv("P2H_LABEL"))
		assertion, err := phoneoracle.AdmitAssertion(os.Getenv("P2H_ASSERTION"))
		var sec *session.Secure
		if err == nil {
			var p *session.Pending
			p, err = session.InitiateHandshake(ctx, conn, session.KindAccount, s.NodeID, noisePub, id, nil, phoneoracle.AccountPhonePayload(label))
			if err == nil {
				sec, err = p.Confirm()
			}
		}
		var rep *phoneoracle.AdmitReply
		if err == nil {
			out["handshakeHash"] = hex.EncodeToString(sec.HandshakeHash)
			rep, err = phoneoracle.ExchangeAccountPhoneAdmit(ctx, sec, assertion, label, phoneoracle.AdmitPlatform(os.Getenv("P2H_PLATFORM")))
			sec.Close(1000)
		}
		if err != nil {
			out["error"] = err.Error()
			out["code"] = relay.CodeOf(err)
		} else {
			out["ok"] = true
			out["requestId"] = rep.RequestID
			out["pairCode"] = rep.Code
			out["machineName"] = rep.MachineName
			out["nodeId"] = rep.NodeID
			out["noisePub"] = rep.NoisePub
			out["expiresAt"] = rep.ExpiresAt
		}
	} else {
		var payload any = s.Payload
		if len(s.RawPayload) > 0 {
			payload = s.RawPayload
		}
		var psk []byte
		if s.PSK != "" {
			psk, _ = hex.DecodeString(s.PSK)
		}
		r := handshake(ctx, conn, s, noisePub, id, psk, payload)
		b, _ := json.Marshal(r)
		json.Unmarshal(b, &out)
	}
	b, _ := json.Marshal(out)
	fmt.Fprintf(os.Stderr, "initiator-result %s\n", b)
	return 0
}
"#;

/// The Go initiator with the P2-H overlay, built once per test binary.
pub fn go_phone_bin() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let src = tmp.join("p2h_zz_phone.go");
        std::fs::write(&src, OVERLAY).unwrap();
        let target = p2d::pen_dir()
            .canonicalize()
            .unwrap()
            .join("conformance-vectors/host/cmd/initiator/zz_p2h_phone.go");
        let overlay = tmp.join("p2h_overlay.json");
        std::fs::write(
            &overlay,
            serde_json::json!({"Replace": {target.to_str().unwrap(): src.to_str().unwrap()}})
                .to_string(),
        )
        .unwrap();
        let out = tmp.join("p2h-go-phone");
        let mut build = Command::new("go");
        build.current_dir(p2d::pen_dir()).args([
            "build",
            &format!("-overlay={}", overlay.display()),
            "-o",
            out.to_str().unwrap(),
            "./conformance-vectors/host/cmd/initiator",
        ]);
        goat2_engine_api::process::scrub_host_runtime_env(&mut build);
        assert!(
            build.status().expect("invoke go build").success(),
            "go build of the Go phone failed"
        );
        out
    })
    .clone()
}

const CLOSE_MARK: u32 = 0xFFFF_FFFF;

/// A link to the Go phone over its framed stdio.
pub struct GoLink {
    inbox: Inbox,
    stdin: Mutex<ChildStdin>,
    closed: AtomicBool,
}

impl GoLink {
    fn write(&self, head: u32, body: &[u8]) {
        let mut w = self.stdin.lock().unwrap();
        let _ = w
            .write_all(&head.to_be_bytes())
            .and_then(|()| w.write_all(body))
            .and_then(|()| w.flush());
    }
}

impl Link for GoLink {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            if self.closed.load(Ordering::SeqCst) {
                return Err(LinkError::LocalClosed);
            }
            self.write(u32::try_from(p.len()).unwrap(), p);
            Ok(())
        })
    }
    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(self.inbox.recv())
    }
    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if !self.closed.swap(true, Ordering::SeqCst) {
                self.write(CLOSE_MARK, &code.to_be_bytes());
                self.inbox.fail(LinkError::LocalClosed);
            }
        })
    }
}

impl Conn for GoLink {
    fn set_queue_limit(&self, n: usize) {
        self.inbox.set_limit(n);
    }
}

/// One Go phone child.
pub struct GoPhone {
    _child: p2d::Reaped,
    pub noise_pub: [u8; 32],
    pub conn: BoxConn,
    stderr: std::sync::mpsc::Receiver<String>,
}

impl GoPhone {
    /// Spawns the Go phone in `mode` ("client" or "admit") with Noise key `noise_priv`, for `case` (P1-A's JSON).
    pub fn spawn(
        mode: &str,
        noise_priv: &[u8; 32],
        case: &serde_json::Value,
        env: &[(&str, &str)],
    ) -> Self {
        let mut cmd = p2d::peer_command(&go_phone_bin(), &std::env::temp_dir());
        let hex: String = noise_priv.iter().map(|b| format!("{b:02x}")).collect();
        cmd.env("P2H_PHONE", mode)
            .env("P2H_NOISE_PRIV", hex)
            .env("P2H_CASE", case.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = p2d::Reaped(cmd.spawn().expect("spawn the Go phone"));
        let stdin = child.0.stdin.take().unwrap();
        let mut stdout = child.0.stdout.take().unwrap();
        let stderr = child.0.stderr.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let ready = rx
            .recv_timeout(Duration::from_secs(120))
            .expect("Go phone ready line");
        let noise_pub = goat2_pen_proto::identity::decode_key_32(
            ready.strip_prefix("initiator-ready ").expect("ready line"),
        )
        .unwrap();
        let conn = Arc::new(GoLink {
            inbox: Inbox::new(),
            stdin: Mutex::new(stdin),
            closed: AtomicBool::new(false),
        });
        let reader = Arc::clone(&conn);
        std::thread::spawn(move || {
            loop {
                let mut head = [0u8; 4];
                if stdout.read_exact(&mut head).is_err() {
                    reader.inbox.fail(LinkError::closed(1006));
                    return;
                }
                let n = u32::from_be_bytes(head);
                if n == CLOSE_MARK {
                    let mut code = [0u8; 2];
                    let code = stdout
                        .read_exact(&mut code)
                        .map_or(1006, |()| u16::from_be_bytes(code));
                    reader.inbox.fail(LinkError::closed(code));
                    return;
                }
                let mut body = vec![0u8; n as usize];
                if stdout.read_exact(&mut body).is_err() {
                    reader.inbox.fail(LinkError::closed(1006));
                    return;
                }
                reader.inbox.push(body);
            }
        });
        GoPhone {
            _child: child,
            noise_pub,
            conn,
            stderr: rx,
        }
    }

    /// The phone's result JSON.
    pub async fn result(self) -> serde_json::Value {
        let GoPhone { _child, stderr, .. } = self;
        tokio::task::spawn_blocking(move || {
            loop {
                let line = stderr.recv_timeout(WAIT).expect("Go phone result line");
                if let Some(json) = line.strip_prefix("initiator-result ") {
                    return serde_json::from_str(json).unwrap();
                }
            }
        })
        .await
        .unwrap()
    }
}

/// P1-A's case JSON for this node.
pub fn case(
    h: &H,
    kind: u8,
    payload: serde_json::Value,
    psk: Option<[u8; 32]>,
) -> serde_json::Value {
    let k = h.node.core.keys();
    serde_json::json!({
        "nodeId": k.node_id, "noisePub": k.noise_pub, "kind": kind, "pq": "prefer", "records": 0,
        "psk": psk.map(|p| p2d::hex(&p)).unwrap_or_default(), "payload": payload,
    })
}
